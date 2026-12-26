//! Layer 7: we read each letter, and choose anew for each one.
use crate::desk::{Work, serve};
use crate::dice::Dice;
use crate::four::Went;
use crate::http::{self, Body, Head};
use crate::line::{Line, dial};
use crate::poll::{Event, Poller};
use crate::settings::Settings;
use crate::slots::Slots;
use crate::team::{Seat, Team, hash};
use std::collections::HashMap;
use std::io::Result;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;

/// One visitor's line, and the letter we are busy with.
pub struct Visit {
    pub visitor: Line,
    from: SocketAddr,
    doctor: Option<(Seat, Line)>,
    letter: Letter,
    /// After this letter the visitor's line is closed.
    last: bool,
}

/// Whose fault is it that we can't go on?
enum Fault {
    Visitor,
    Doctor,
}

/// A letter on its way there, and the answer on its way back.
struct Letter {
    /// The head as we send it, in case we have to send it twice.
    head: Vec<u8>,
    team: Option<Arc<Team>>,
    key: u64,
    /// May it be sent twice? And how often have we tried?
    twice: bool,
    tries: u8,
    no_body_back: bool,
    ask: Body,
    asked: bool,
    answer: Option<Body>,
    answered: bool,
    /// The line came out of the drawer.
    old_line: bool,
    /// Can the doctor's line be used again?
    reuse: bool,
    /// Give the visitor a note with the number.
    cookie: bool,
}

struct Seven<'a> {
    p: &'a Poller,
    s: Arc<Settings>,
    visits: Slots<Box<Visit>>,
    /// The drawer with open lines to doctors that nobody is using.
    drawer: HashMap<SocketAddr, Vec<Line>>,
    dice: Dice,
}

impl Letter {
    fn none() -> Letter {
        Letter {
            head: vec![],
            team: None,
            key: 0,
            twice: false,
            tries: 0,
            no_body_back: false,
            ask: Body::None,
            asked: true,
            answer: None,
            answered: false,
            old_line: false,
            reuse: false,
            cookie: false,
        }
    }
}

impl Visit {
    fn new(visitor: Line, from: SocketAddr) -> Visit {
        Visit {
            visitor,
            from,
            doctor: None,
            letter: Letter::none(),
            last: false,
        }
    }
}

impl Seven<'_> {
    /// What the visitor gets when no doctor can answer.
    fn refuse(&mut self, v: &mut Visit, why: &str) {
        let size = why.len() + 1;
        v.visitor.output.put(
            format!(
                "HTTP/1.1 {why}\r\nContent-Length: {size}\r\n\
                 Connection: close\r\n\r\n{why}\n"
            )
            .as_bytes(),
        );
        v.last = true;
    }

    /// An open line from the drawer, if there is a good one, or a new one.
    fn line_to(
        &mut self,
        addr: SocketAddr,
        n: usize,
        new: bool,
    ) -> Result<(Line, bool)> {
        let used = self.drawer.entry(addr).or_default();
        while let Some(mut line) = used.pop() {
            // It may have been closed while it lay there. We look.
            line.can_read = true;
            let quiet = matches!(line.fill(), Ok(false));
            if !new && quiet && !line.ended {
                self.p.renumber(&line.sock, n * 2 + 1)?;
                return Ok((line, true));
            }
        }
        let sock = dial(addr)?;
        self.p.watch(&sock, n * 2 + 1)?;
        Ok((Line::new(sock), false))
    }

    /// Chooses a doctor and puts `bytes` on the way there.
    fn send(
        &mut self,
        v: &mut Visit,
        n: usize,
        not: Option<usize>,
        bytes: &[u8],
        new: bool,
    ) -> bool {
        let Some(team) = &v.letter.team else {
            return false;
        };
        let seat = team.choose(&mut self.dice, not, v.letter.key);
        let Some(seat) = seat else { return false };
        let addr = seat.card().addr;
        let Ok((mut line, old)) = self.line_to(addr, n, new) else {
            return false;
        };
        line.output.put(bytes);
        line.sent = false;
        v.letter.old_line = old;
        v.doctor = Some((seat, line));
        true
    }

    /// Something went wrong with the doctor. May we ask somebody else?
    fn trouble(&mut self, v: &mut Visit, n: usize) {
        let Some((seat, line)) = v.doctor.take() else {
            return;
        };
        let who = seat.who;
        v.letter.tries += 1;
        if v.letter.answer.is_some() {
            // Half an answer has gone out. All we can do is to break off.
            v.visitor.ended = true;
            v.visitor.output = Default::default();
            v.last = true;
            return;
        }
        // A line from the drawer may have been closed long ago. Only if a
        // new one doesn't work do we take the doctor for ill.
        let ill = !line.sent && !v.letter.old_line;
        if ill {
            seat.no_answer();
        }
        drop(seat);
        if v.letter.tries < 3 && !self.s.careless {
            let bytes = if !line.sent {
                Some(line.output.rest().to_vec()) // nothing has left us
            } else if v.letter.twice {
                Some(v.letter.head.clone())
            } else {
                None
            };
            let not = ill.then_some(who);
            if let Some(bytes) = bytes
                && self.send(v, n, not, &bytes, true)
            {
                return;
            }
        }
        self.refuse(v, "502 Bad Gateway");
    }

    /// Reads the head of the next letter, if it is there, and sends it on.
    /// True: something has moved.
    fn open_letter(&mut self, v: &mut Visit, n: usize) -> bool {
        let head = match http::head(v.visitor.input.rest()) {
            Ok(None) => return false,
            Ok(Some(head)) => head,
            Err(why) => {
                self.refuse(v, why);
                return true;
            }
        };
        v.visitor.input.take(head.len);
        if let Err(why) = self.address(v, &head) {
            self.refuse(v, why);
            return true;
        }
        let bytes = std::mem::take(&mut v.letter.head);
        let sent = self.send(v, n, None, &bytes, false);
        v.letter.head = bytes;
        if !sent {
            self.refuse(v, "503 Service Unavailable");
        }
        true
    }

    /// Understands the head: to whom, how long, and what we write on it.
    fn address(
        &self,
        v: &mut Visit,
        head: &Head,
    ) -> std::result::Result<(), &'static str> {
        let bad = "400 Bad Request";
        let words: Vec<&str> = head.first.split(' ').collect();
        let [method, path, version] = words[..] else {
            return Err(bad);
        };
        let host = match head.all("host")[..] {
            [host] => host,
            [] if version == "HTTP/1.0" => "", // it was optional then
            _ => return Err(bad),
        };
        if !path.starts_with('/') || !version.starts_with("HTTP/1.") {
            return Err(bad);
        }
        let ask = head.body()?.unwrap_or(Body::None);
        let fits = |r: &&crate::settings::Rule| {
            let name = host.split(':').next().unwrap_or("");
            (r.host.is_empty() || r.host.eq_ignore_ascii_case(name))
                && path.starts_with(&r.path)
        };
        let rule = self.s.rules.iter().find(fits);
        let ip = v.from.ip().to_string();
        let mut key = hash(ip.as_bytes());
        let mut cookie = false;
        if let Some(name) = &self.s.cookie {
            // The visitor carries a note with a number. The same number
            // always leads to the same doctor.
            let all = head.all("cookie").join("; ");
            let mine = all
                .split("; ")
                .find_map(|c| c.strip_prefix(name)?.strip_prefix('='));
            match mine.and_then(|m| u64::from_str_radix(m, 16).ok()) {
                Some(k) => key = k,
                None => {
                    key = crate::dice::mix(key ^ v.from.port() as u64);
                    cookie = true;
                }
            }
        }
        let safe = ["GET", "HEAD", "OPTIONS", "PUT", "DELETE"];
        let extra = [("X-Forwarded-For", ip)];
        v.last = version != "HTTP/1.1" || head.says("connection", "close");
        v.letter = Letter {
            head: head.write(&extra),
            team: Some(self.s.teams[rule.map_or(0, |r| r.team)].clone()),
            key,
            twice: ask == Body::None && safe.contains(&method),
            tries: 0,
            no_body_back: method == "HEAD",
            ask,
            asked: ask == Body::None,
            answer: None,
            answered: false,
            old_line: false,
            reuse: false,
            cookie,
        };
        Ok(())
    }

    /// The head of the answer: how long is it, and what do we change?
    fn open_answer(
        &self,
        v: &mut Visit,
        head: &Head,
    ) -> std::result::Result<(), &'static str> {
        let code = head.first.split(' ').nth(1).unwrap_or("");
        if code.starts_with('1') {
            // "Go on, send the rest": the real answer is still to come.
            v.visitor.output.put(&head.write(&[]));
            return Ok(());
        }
        let nothing = v.letter.no_body_back || code == "204" || code == "304";
        let body = match head.body()? {
            _ if nothing => Body::None,
            Some(body) => body,
            None => Body::ToTheEnd,
        };
        let open = body != Body::ToTheEnd;
        let close = head.says("connection", "close");
        v.letter.reuse = open && !close && head.first.starts_with("HTTP/1.1");
        v.last |= !open;
        let mut extra = vec![];
        if v.last {
            extra.push(("Connection", "close".to_string()));
        }
        if v.letter.cookie
            && let Some(name) = &self.s.cookie
        {
            let note = format!("{name}={:x}; Path=/; HttpOnly", v.letter.key);
            extra.push(("Set-Cookie", note));
        }
        v.letter.answered = body == Body::None;
        v.letter.answer = Some(body);
        v.visitor.output.put(&head.write(&extra));
        Ok(())
    }

    /// Carries bytes in both directions, as far as they go now.
    fn carry(
        &self,
        v: &mut Visit,
        doctor: &mut Line,
    ) -> std::result::Result<bool, Fault> {
        let mut moved = false;
        if !v.letter.asked && !doctor.output.is_full() {
            let input = &mut v.visitor.input;
            let went = v.letter.ask.carry(input, &mut doctor.output);
            (moved, v.letter.asked) = went.map_err(|_| Fault::Visitor)?;
            if !moved && v.visitor.ended {
                return Err(Fault::Visitor); // the rest will never come
            }
        }
        moved |= doctor.fill().map_err(|_| Fault::Doctor)?;
        moved |= doctor.flush().map_err(|_| Fault::Doctor)?;
        if v.letter.answer.is_none() {
            let head = http::head(doctor.input.rest());
            if let Some(head) = head.map_err(|_| Fault::Doctor)? {
                self.open_answer(v, &head).map_err(|_| Fault::Doctor)?;
                doctor.input.take(head.len);
                moved = true;
            }
        }
        if let Some(body) = v.letter.answer.as_mut()
            && !v.letter.answered
            && !v.visitor.output.is_full()
        {
            let went = body.carry(&mut doctor.input, &mut v.visitor.output);
            let (some, end) = went.map_err(|_| Fault::Doctor)?;
            let gone = doctor.ended && doctor.input.is_empty();
            v.letter.answered = end || gone && *body == Body::ToTheEnd;
            moved |= some || v.letter.answered;
        }
        if doctor.ended && doctor.input.is_empty() && !v.letter.answered {
            return Err(Fault::Doctor);
        }
        Ok(moved)
    }

    /// The answer is complete. The doctor's line goes into the drawer.
    fn finish(&mut self, v: &mut Visit) {
        let Some((seat, line)) = v.doctor.take() else {
            return;
        };
        let addr = seat.card().addr;
        let clean = line.input.is_empty() && line.output.is_empty();
        let drawer = self.drawer.entry(addr).or_default();
        let good = v.letter.reuse && v.letter.asked && !line.ended;
        if good && clean && drawer.len() < 64 {
            drawer.push(line);
        }
        // Whatever still comes of a letter that is already answered, we
        // couldn't tell from the next one.
        v.last |= !v.letter.asked;
    }

    /// Does for one visitor whatever can be done now.
    fn step(&mut self, v: &mut Visit, n: usize) -> Result<Went> {
        for _ in 0..16 {
            let mut moved = v.visitor.fill()?;
            if v.doctor.is_none() && !v.last {
                if self.open_letter(v, n) {
                    moved = true;
                } else if v.visitor.ended {
                    return Ok(Went::Over);
                }
            }
            if let Some((seat, mut line)) = v.doctor.take() {
                let went = self.carry(v, &mut line);
                v.doctor = Some((seat, line));
                match went {
                    Ok(some) => moved |= some,
                    Err(Fault::Visitor) => return Ok(Went::Over),
                    Err(Fault::Doctor) => {
                        self.trouble(v, n);
                        moved = true;
                    }
                }
            }
            moved |= v.visitor.flush()?;
            let gone = v.visitor.output.is_empty();
            if v.letter.answered && v.doctor.is_some() && gone {
                self.finish(v);
                moved = true;
            }
            if v.last && v.doctor.is_none() && gone {
                return Ok(Went::Over);
            }
            if !moved {
                return Ok(Went::Wait);
            }
        }
        Ok(Went::More)
    }

    /// Something happened at this visit. True: there is more to do.
    fn drive(&mut self, n: usize) -> bool {
        // We lift the visit out, so that `self` is free for other things.
        let Some(mut v) = self.visits.lift(n) else {
            return false;
        };
        match self.step(&mut v, n) {
            Ok(Went::Over) | Err(_) => {
                self.visits.forget(n);
                false
            }
            Ok(went) => {
                self.visits.put_back(n, v);
                went == Went::More
            }
        }
    }
}

impl Work for Seven<'_> {
    fn come(&mut self, visitor: TcpStream, from: SocketAddr) -> Result<()> {
        let n = self
            .visits
            .put(Box::new(Visit::new(Line::new(visitor), from)));
        self.p
            .watch(&self.visits.get(n).unwrap().visitor.sock, n * 2)
    }

    fn hear(&mut self, e: Event) -> bool {
        let n = e.token / 2;
        let Some(v) = self.visits.get(n) else {
            return false;
        };
        if e.token.is_multiple_of(2) {
            v.visitor.can_read |= e.read;
            v.visitor.can_write |= e.write;
        } else if let Some((_, line)) = &mut v.doctor {
            line.can_read |= e.read;
            line.can_write |= e.write;
        }
        self.drive(n)
    }
}

pub fn run(door: &TcpListener, s: Arc<Settings>, n: u64) -> Result<()> {
    let p = Poller::new()?;
    let (visits, drawer) = (Slots::new(), HashMap::new());
    serve(
        door,
        &p,
        Seven {
            p: &p,
            s,
            visits,
            drawer,
            dice: Dice::new(n),
        },
    )
}
