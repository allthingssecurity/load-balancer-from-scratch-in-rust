//! The way out: whoever inside wants to call somebody outside asks here.
use crate::desk::{Work, serve};
use crate::four::{Went, both};
use crate::http;
use crate::line::{Line, dial};
use crate::poll::{Event, Poller};
use crate::settings::Board;
use crate::settings::Settings;
use crate::slots::Slots;
use std::collections::HashMap;
use std::io::{Read, Result, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

/// How many calls each of those inside has open now.
pub type Calls = Mutex<HashMap<IpAddr, usize>>;

/// Counts one call for as long as it exists.
struct Counted(Arc<Calls>, IpAddr);

impl Drop for Counted {
    fn drop(&mut self) {
        let mut calls = self.0.lock().unwrap();
        if let Some(n) = calls.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                calls.remove(&self.1);
            }
        }
    }
}

struct Call {
    visitor: Line,
    from: IpAddr,
    /// No two calls have the same number, not even one after the other.
    number: u64,
    counted: Option<Counted>,
    outside: Option<Line>,
    /// The other side has answered. From now on we only pass on bytes.
    through: bool,
    /// We have said no, and only wait until that has been heard.
    refused: bool,
    last: Instant,
}

struct Found {
    place: usize,
    number: u64,
    addr: std::result::Result<SocketAddr, &'static str>,
}

struct Out<'a> {
    p: &'a Poller,
    s: Arc<Settings>,
    calls: Slots<Call>,
    count: u64,
    /// Looking up a name takes time. Others do it for us, put the answer
    /// in here, and ring the bell.
    found: (Sender<Found>, Receiver<Found>),
    bell: (UnixStream, UnixStream),
    board: Arc<Board>,
}

const BELL: usize = usize::MAX - 1;

/// Is this out in the world? Not we ourselves, not the machine next door,
/// whatever a name may say.
pub fn is_outside(addr: &SocketAddr) -> bool {
    let IpAddr::V4(ip) = addr.ip() else {
        return false;
    };
    let [a, b, ..] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || a == 0
        || a == 100 && (64..128).contains(&b)
        || a == 198 && (18..20).contains(&b)
        || a >= 224)
}

/// May this one call this name? `*.example.com` stands for all names that
/// end in `.example.com`. Without a port, 443 is meant.
fn may(s: &Settings, from: IpAddr, name: &str, port: &str) -> bool {
    let name = name.to_lowercase();
    s.allow.iter().any(|a| {
        let (rule, p) = a.name.split_once(':').unwrap_or((&a.name, "443"));
        let who = a.who == "*" || a.who == from.to_string();
        let fits = match rule.strip_prefix('*') {
            Some(end) => end.starts_with('.') && name.ends_with(end),
            None => rule == name,
        };
        who && fits && p == port
    })
}

impl Call {
    fn refuse(&mut self, why: &str) {
        let text = format!("HTTP/1.1 {why}\r\nContent-Length: 0\r\n\r\n");
        self.visitor.output.put(text.as_bytes());
        self.refused = true;
    }
}

impl Out<'_> {
    /// Reads "CONNECT name:443" and has the name looked up, if it may be.
    fn open(&mut self, call: &mut Call, place: usize) {
        let head = match http::head(call.visitor.input.rest()) {
            Ok(None) => return,
            Ok(Some(head)) => head,
            Err(why) => return call.refuse(why),
        };
        call.visitor.input.take(head.len);
        let words: Vec<&str> = head.first.split(' ').collect();
        let ["CONNECT", to, _] = words[..] else {
            return call.refuse("405 Method Not Allowed");
        };
        let (name, port) = to.rsplit_once(':').unwrap_or((to, ""));
        if !may(&self.s, call.from, name, port) {
            eprintln!("{} may not call {to:?}", call.from);
            return call.refuse("403 Forbidden");
        }
        let mut calls = self.s.calls.lock().unwrap();
        let mine = calls.entry(call.from).or_default();
        if self.s.each > 0 && *mine >= self.s.each {
            return call.refuse("429 Too Many Requests");
        }
        *mine += 1;
        call.counted = Some(Counted(self.s.calls.clone(), call.from));
        let (to, number, from) = (to.to_string(), call.number, call.from);
        let (found, bell) = (self.found.0.clone(), self.bell.0.try_clone());
        let inside_too = self.s.careless;
        thread::spawn(move || {
            let good =
                |a: &SocketAddr| a.is_ipv4() && (inside_too || is_outside(a));
            let addr = match to.to_socket_addrs() {
                Ok(mut all) => all.find(good).ok_or("403 Forbidden"),
                Err(_) => Err("502 Bad Gateway"), // no such name
            };
            if let Err("403 Forbidden") = addr {
                eprintln!("{from} may not call {to:?}: it isn't outside");
            }
            let _ = found.send(Found {
                place,
                number,
                addr,
            });
            let _ = bell.and_then(|mut b| b.write(&[1]));
        });
    }

    /// The bell rang: some of the names have been found.
    fn answers(&mut self) {
        while let Ok(1..) = self.bell.1.read(&mut [0; 64]) {}
        while let Ok(found) = self.found.1.try_recv() {
            let place = found.place;
            let Some(call) = self.calls.get(place) else {
                continue;
            };
            if call.number != found.number {
                continue; // the one who asked has gone
            }
            let addr = match found.addr {
                Ok(addr) => addr,
                Err(why) => {
                    call.refuse(why);
                    let token = place * 2;
                    self.hear(Event {
                        token,
                        read: false,
                        write: false,
                    });
                    continue;
                }
            };
            let line = dial(addr).and_then(|sock| {
                self.p.watch(&sock, place * 2 + 1)?;
                Ok(Line::new(sock))
            });
            match line {
                Ok(line) => call.outside = Some(line),
                Err(_) => call.refuse("502 Bad Gateway"),
            }
        }
    }

    fn step(&mut self, call: &mut Call, place: usize) -> Result<Went> {
        if call.refused {
            call.visitor.flush()?;
            let over = call.visitor.output.is_empty();
            return Ok(if over { Went::Over } else { Went::Wait });
        }
        if call.counted.is_none() {
            call.visitor.fill()?;
            self.open(call, place);
            if call.refused {
                return self.step(call, place);
            }
            let gone = call.visitor.ended && call.counted.is_none();
            return Ok(if gone { Went::Over } else { Went::Wait });
        }
        let Some(outside) = &mut call.outside else {
            return Ok(Went::Wait);
        };
        if !call.through {
            let sock = outside.sock.as_ref().unwrap();
            if sock.peer_addr().is_err() {
                if let Ok(None) = sock.take_error() {
                    return Ok(Went::Wait); // it is still ringing
                }
                call.refuse("502 Bad Gateway");
                return self.step(call, place);
            }
            let good = b"HTTP/1.1 200 Connection Established\r\n\r\n";
            call.visitor.output.put(good);
            call.visitor.flush()?;
            call.through = true;
        }
        both(&mut call.visitor, outside)
    }
}

impl Work for Out<'_> {
    fn come(&mut self, visitor: TcpStream, from: SocketAddr) -> Result<()> {
        self.count += 1;
        let place = self.calls.put(Call {
            visitor: Line::new(visitor),
            from: from.ip(),
            number: self.count,
            counted: None,
            outside: None,
            through: false,
            refused: false,
            last: Instant::now(),
        });
        let call = self.calls.get(place).unwrap();
        self.p.watch(call.visitor.sock.as_ref().unwrap(), place * 2)
    }

    fn hear(&mut self, e: Event) -> bool {
        if e.token == BELL {
            self.answers();
            return false;
        }
        let place = e.token / 2;
        let Some(mut call) = self.calls.lift(place) else {
            return false;
        };
        let line = match &mut call.outside {
            Some(line) if e.token % 2 == 1 => line,
            _ => &mut call.visitor,
        };
        line.can_read |= e.read;
        line.can_write |= e.write;
        call.last = Instant::now();
        match self.step(&mut call, place) {
            Ok(Went::Over) | Err(_) => {
                self.calls.forget(place);
                false
            }
            Ok(went) => {
                self.calls.put_back(place, call);
                went == Went::More
            }
        }
    }

    fn tick(&mut self) {
        self.s = self.board.now();
        for place in self.calls.numbers() {
            let call = self.calls.get(place).unwrap();
            let most = if call.through {
                self.s.idle
            } else {
                self.s.head
            };
            if call.last.elapsed() > most {
                self.calls.take(place);
            }
        }
    }
}

pub fn run(door: &TcpListener, board: Arc<Board>) -> Result<()> {
    let p = Poller::new()?;
    let bell = UnixStream::pair()?;
    bell.0.set_nonblocking(true)?;
    bell.1.set_nonblocking(true)?;
    p.watch(&bell.1, BELL)?;
    let out = Out {
        p: &p,
        s: board.now(),
        board,
        calls: Slots::new(),
        count: 0,
        found: channel(),
        bell,
    };
    serve(door, &p, out)
}
