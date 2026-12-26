//! A small server to stand behind our desk. It answers each line it gets.
//! If the line is the beginning of an HTTP request, it answers in HTTP.
use crate::http::{self, Body};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Condvar;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub struct Doctor {
    pub addr: SocketAddr,
    name: String,
    millis: u64,
    /// How many questions there have been.
    pub seen: AtomicUsize,
    gone: AtomicBool,
    /// How many lines have been opened to here.
    pub lines: AtomicUsize,
    /// How many can be treated at once, and how many are treated now.
    hands: usize,
    busy: (Mutex<usize>, Condvar),
    /// The lines that are open now, so that we can drop them all at once.
    open: Mutex<HashMap<usize, TcpStream>>,
}

impl Doctor {
    /// Port 0 means: any port that is free.
    pub fn start(port: u16, name: &str, millis: u64) -> Result<Arc<Doctor>> {
        Doctor::with_hands(port, name, millis, usize::MAX)
    }

    /// Only so many visitors at once. The others wait inside.
    pub fn with_hands(
        port: u16,
        name: &str,
        millis: u64,
        hands: usize,
    ) -> Result<Arc<Doctor>> {
        let door = TcpListener::bind(("127.0.0.1", port))?;
        let doctor = Arc::new(Doctor {
            addr: door.local_addr()?,
            name: name.to_string(),
            millis,
            seen: 0.into(),
            gone: false.into(),
            lines: 0.into(),
            hands,
            busy: Default::default(),
            open: Mutex::default(),
        });
        let me = doctor.clone();
        thread::spawn(move || {
            for (n, visitor) in door.incoming().flatten().enumerate() {
                if me.gone.load(Relaxed) {
                    return; // and the door closes behind us
                }
                let _ = visitor.set_nodelay(true);
                let Ok(copy) = visitor.try_clone() else {
                    continue;
                };
                me.open.lock().unwrap().insert(n, copy);
                me.lines.fetch_add(1, Relaxed);
                let me = me.clone();
                thread::spawn(move || {
                    let _ = me.serve(visitor);
                    me.open.lock().unwrap().remove(&n);
                });
            }
        });
        Ok(doctor)
    }

    /// Drops everything at once, as if the machine had been switched off.
    pub fn fall_ill(&self) {
        self.gone.store(true, Relaxed);
        // Each knock wakes the thread at the door, until the door is shut.
        while TcpStream::connect(self.addr).is_ok() {
            thread::sleep(Duration::from_millis(1));
        }
        for visitor in self.open.lock().unwrap().values() {
            let _ = visitor.shutdown(Shutdown::Both);
        }
    }

    fn serve(&self, visitor: TcpStream) -> Result<()> {
        let mut from = BufReader::new(visitor.try_clone()?);
        let mut to = visitor;
        let mut line = String::new();
        while from.read_line(&mut line)? > 0 {
            self.seen.fetch_add(1, Relaxed);
            if line.ends_with("HTTP/1.1\r\n") {
                if self.letter(&line, &mut from, &mut to)? {
                    return Ok(()); // "Connection: close"
                }
                line.clear();
                continue;
            }
            thread::sleep(Duration::from_millis(self.millis));
            if let Some(n) = line.trim().strip_prefix("send ") {
                // "send 5000000": that many bytes, for trying large things.
                let part = [b'x'; 64 * 1024];
                let mut left: usize = n.parse().unwrap_or(0);
                while left > 0 {
                    let n = left.min(part.len());
                    to.write_all(&part[..n])?;
                    left -= n;
                }
            } else {
                to.write_all(format!("{}: {line}", self.name).as_bytes())?;
            }
            line.clear();
        }
        Ok(())
    }

    /// Reads one HTTP request to its end and says what it was. True: that
    /// was the last one on this line.
    fn letter(
        &self,
        first: &str,
        from: &mut impl BufRead,
        to: &mut impl Write,
    ) -> Result<bool> {
        let mut bytes = first.as_bytes().to_vec();
        while !bytes.ends_with(b"\r\n\r\n") {
            if from.read_until(b'\n', &mut bytes)? == 0 {
                return Ok(true);
            }
        }
        let bad = |_| std::io::Error::other("not a letter");
        let head = http::head(&bytes).map_err(bad)?.unwrap();
        let mut body = head.body().map_err(bad)?.unwrap_or(Body::None);
        let mut got = 0;
        loop {
            let here = if body == Body::None {
                &[]
            } else {
                from.fill_buf()?
            };
            let (n, end) = body
                .pass(here, &mut |part| got += part.len())
                .map_err(bad)?;
            from.consume(n);
            if end {
                break;
            }
            if n == 0 {
                return Ok(true);
            }
        }
        let (busy, free) = &self.busy;
        let all_busy = |n: &mut usize| *n >= self.hands;
        *free.wait_while(busy.lock().unwrap(), all_busy).unwrap() += 1;
        thread::sleep(Duration::from_millis(self.millis));
        *busy.lock().unwrap() -= 1;
        free.notify_one();
        let path = head.first.split(' ').nth(1).unwrap_or("");
        let text = match path.strip_prefix("/send/") {
            Some(n) => "x".repeat(n.parse().unwrap_or(0)),
            None => {
                let mut t = format!("{}: {}\n", self.name, head.first);
                for (name, value) in &head.fields {
                    t += &format!("{name}: {value}\n");
                }
                if got > 0 {
                    t += &format!("and {got} bytes\n");
                }
                t
            }
        };
        let none = head.first.starts_with("HEAD ");
        let text = if none { "" } else { &text };
        let size = text.len();
        to.write_all(
            format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{text}")
                .as_bytes(),
        )?;
        Ok(head.says("connection", "close"))
    }
}
