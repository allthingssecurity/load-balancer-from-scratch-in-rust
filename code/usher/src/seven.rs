//! Layer 7: we read each letter, and choose anew for each one.
use crate::desk::{Work, serve};
use crate::dice::Dice;
use crate::four::Went;
use crate::http::{self, Body, Head};
use crate::line::{Line, dial};
use crate::poll::{Event, Poller};
use crate::settings::Board;
use crate::settings::Settings;
use crate::slots::Slots;
use crate::team::{Seat, Team, hash};
use crate::two::{self, Talk, Todo};
use std::collections::{HashMap, VecDeque};
use std::io::{Error, Result};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Instant;

/// One visitor's line, and the letter we are busy with.
pub struct Visit {
    pub visitor: Line,
    from: SocketAddr,
    doctor: Option<(Seat, Line)>,
    letter: Letter,
    /// After this letter the visitor's line is closed.
    last: bool,
    /// The line is sealed. And: we are still agreeing on the keys.
    sealed: bool,
    greeting: bool,
    /// HTTP/2: many letters at once on this line. Each is a visit of its
    /// own, and knows to whom it belongs.
    talk: Option<Box<Talk>>,
    parent: Option<(usize, u32)>,
    /// Since when we have been waiting for whatever comes next.
    since: Instant,
    /// The time when a letter came for which nobody is free yet.
    queued: Option<Instant>,
}

/// Whose fault is it that we can't go on?
enum Fault {
    Visitor,
    Doctor,
}

/// A letter on its way there, and the answer on its way back.
struct Letter {
    /// The first line, for our book, and when it came.
    first: String,
    came: Instant,
    code: String,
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
    board: Arc<Board>,
    /// Those who are waiting until somebody is free.
    queue: VecDeque<usize>,
    log: Vec<u8>,
    /// What the clock said when we last looked. Once for each event.
    now: Instant,
}

impl Letter {
    fn none() -> Letter {
        Letter {
            first: String::new(),
            came: Instant::now(),
            code: String::new(),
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
            sealed: false,
            greeting: false,
            talk: None,
            parent: None,
            since: Instant::now(),
            queued: None,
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
        v.letter.code = why[..3].to_string();
        self.write_down(v, "-");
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
                self.p.renumber(line.sock.as_ref().unwrap(), n * 2 + 1)?;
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
        v.letter.first = head.first.clone();
        v.letter.came = self.now;
        if !self.within_rate(v) {
            self.refuse(v, "429 Too Many Requests");
            return true;
        }
        if let Err(why) = self.address(v, &head) {
            self.refuse(v, why);
            return true;
        }
        let bytes = std::mem::take(&mut v.letter.head);
        let sent = self.send(v, n, None, &bytes, false);
        v.letter.head = bytes;
        if !sent {
            v.queued = Some(self.now);
            self.queue.push_back(n);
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
        let how = if v.sealed { "https" } else { "http" };
        let extra = [
            ("X-Forwarded-For", ip),
            ("X-Forwarded-Proto", how.to_string()),
        ];
        v.last = version != "HTTP/1.1" || head.says("connection", "close");
        v.letter = Letter {
            first: head.first.clone(),
            came: self.now,
            code: String::new(),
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
        v.letter.code = code.to_string();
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
        v.since = self.now;
        self.write_down(v, &addr.to_string());
    }

    /// Does for one visitor whatever can be done now.
    fn step(&mut self, v: &mut Visit, n: usize) -> Result<Went> {
        if v.queued.is_some() {
            return Ok(Went::Wait);
        }
        for _ in 0..16 {
            let nothing = v.doctor.is_none() && v.visitor.input.is_empty();
            let mut moved = v.visitor.fill()?;
            if moved && nothing {
                v.since = self.now; // a new letter begins
            }
            if v.doctor.is_none() && !v.last {
                if self.open_letter(v, n) {
                    moved = true;
                } else if v.visitor.ended {
                    return Ok(Went::Over);
                }
                if v.queued.is_some() {
                    return Ok(Went::Wait);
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
                if moved {
                    v.since = self.now;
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

    /// Something happened at this visit, or at one of its letters (`only`).
    /// True: there is more to do.
    fn drive(&mut self, n: usize, only: Option<u32>) -> bool {
        // We lift the visit out, so that `self` is free for other things.
        let Some(mut v) = self.visits.lift(n) else {
            return false;
        };
        match self.go_on(&mut v, n, only) {
            Ok(Went::Over) | Err(_) => {
                for stream in v.talk.iter().flat_map(|t| t.streams.values()) {
                    self.visits.take(stream.visit);
                }
                self.visits.forget(n);
                false
            }
            Ok(went) => {
                self.visits.put_back(n, v);
                went == Went::More
            }
        }
    }

    fn go_on(
        &mut self,
        v: &mut Visit,
        n: usize,
        only: Option<u32>,
    ) -> Result<Went> {
        if v.greeting {
            v.visitor.fill()?;
            v.visitor.flush()?;
            let seal = v.visitor.seal.as_ref().unwrap();
            if seal.is_handshaking() {
                let ended = v.visitor.ended;
                return Ok(if ended { Went::Over } else { Went::Wait });
            }
            v.greeting = false;
            if seal.alpn_protocol() == Some(b"h2") {
                v.talk = Some(Box::new(Talk::new()));
            }
        }
        if v.talk.is_none() && v.parent.is_none() && v.doctor.is_none() {
            // Without a seal nobody has told us beforehand that it will be
            // HTTP/2. But it always begins with the same words.
            if v.visitor.input.is_empty() && v.visitor.fill()? {
                v.since = self.now;
            }
            if v.visitor.input.rest().starts_with(b"PRI * HTTP/2.0") {
                v.talk = Some(Box::new(Talk::new()));
            }
        }
        let Some(mut talk) = v.talk.take() else {
            return self.step(v, n);
        };
        let went = self.converse(v, n, &mut talk, only);
        v.talk = Some(talk);
        went
    }

    /// HTTP/2: reads the frames and looks after the streams.
    fn converse(
        &mut self,
        v: &mut Visit,
        n: usize,
        talk: &mut Talk,
        only: Option<u32>,
    ) -> Result<Went> {
        if let Some(id) = only {
            self.stream(v, talk, id)?;
        }
        for _ in 0..16 {
            let mut moved = v.visitor.fill()?;
            while !v.visitor.output.is_full()
                && let Some(todo) =
                    talk.read(&mut v.visitor).map_err(Error::other)?
            {
                moved = true;
                match todo {
                    Todo::Nothing => {}
                    Todo::Open(id, letter) => {
                        let mut child =
                            Visit::new(Line::in_memory(&letter), v.from);
                        child.sealed = true;
                        child.parent = Some((n, id));
                        let place = self.visits.put(Box::new(child));
                        talk.streams.get_mut(&id).unwrap().visit = place;
                        self.stream(v, talk, id)?;
                    }
                    Todo::Look(id) => self.stream(v, talk, id)?,
                    Todo::Drop(id) => {
                        if let Some(stream) = talk.streams.remove(&id) {
                            self.visits.take(stream.visit);
                        }
                    }
                }
            }
            // Something moved: perhaps there is room again for a stream
            // that had to wait. We look at every one of them once more.
            if moved || talk.again {
                let all: Vec<u32> = talk.streams.keys().copied().collect();
                for id in all {
                    self.stream(v, talk, id)?;
                }
            }
            moved |= v.visitor.flush()?;
            talk.again = moved;
            if moved {
                v.since = self.now;
            }
            let done = talk.over && talk.streams.is_empty();
            if v.visitor.ended || done && v.visitor.output.is_empty() {
                return Ok(Went::Over);
            }
            if !moved {
                return Ok(Went::Wait);
            }
        }
        Ok(Went::More)
    }

    /// One stream: the visit in memory takes its steps, and what it wants
    /// to say goes out as frames.
    fn stream(
        &mut self,
        v: &mut Visit,
        talk: &mut Talk,
        id: u32,
    ) -> Result<()> {
        let Some(place) = talk.streams.get(&id).map(|s| s.visit) else {
            return Ok(());
        };
        let Some(mut child) = self.visits.lift(place) else {
            return Ok(());
        };
        loop {
            let went = self.step(&mut child, place).unwrap_or(Went::Over);
            let pumped = talk.pump(id, &mut child.visitor, &mut v.visitor);
            let Ok((moved, end)) = pumped else {
                self.visits.put_back(place, child);
                return Err(Error::other("a letter we can't translate"));
            };
            let over = went == Went::Over && child.visitor.output.is_empty();
            if end || over {
                if end {
                    // One more step, so that the line gets into the drawer.
                    let _ = self.step(&mut child, place);
                } else {
                    two::reset(&mut v.visitor.output, id, 2);
                }
                talk.streams.remove(&id);
                self.visits.forget(place);
                return Ok(());
            }
            if !moved && went != Went::More {
                self.visits.put_back(place, child);
                return Ok(());
            }
        }
    }

    /// Whoever has been waiting longest is next, as soon as somebody is
    /// free. Whoever has waited too long is told so.
    fn next_in_queue(&mut self) {
        while let Some(n) = self.queue.pop_front() {
            let Some(mut v) = self.visits.lift(n) else {
                continue;
            };
            let Some(since) = v.queued else {
                self.visits.put_back(n, v);
                continue; // this is somebody else by now
            };
            let bytes = v.letter.head.clone();
            let sent = self.send(&mut v, n, None, &bytes, false);
            if !sent && since.elapsed() < self.s.queue {
                self.visits.put_back(n, v);
                return self.queue.push_front(n);
            }
            if !sent {
                self.refuse(&mut v, "503 Service Unavailable");
            }
            v.queued = None;
            v.since = self.now;
            let of = v.parent;
            self.visits.put_back(n, v);
            let (n, only) = of.map_or((n, None), |(p, id)| (p, Some(id)));
            self.drive(n, only);
        }
    }

    fn within_rate(&self, v: &Visit) -> bool {
        self.s.rate.is_none_or(|(a_second, burst)| {
            self.board.buckets.pour(v.from.ip(), a_second, burst)
        })
    }

    /// One line in our book for each letter.
    fn write_down(&mut self, v: &Visit, doctor: &str) {
        if self.s.log.is_some() {
            let (from, letter) = (v.from.ip(), &v.letter);
            let (first, code) = (&letter.first, &letter.code);
            let millis = letter.came.elapsed().as_millis();
            let line = format!("{from} {first:?} {code} {doctor} {millis}ms\n");
            self.log.extend(line.into_bytes());
        }
    }

    /// Has this visit been standing still for too long?
    fn look_at_clock(&mut self, n: usize) {
        let Some(mut v) = self.visits.lift(n) else {
            return;
        };
        let quiet = v.since.elapsed();
        let busy = v.talk.as_ref().is_some_and(|t| !t.streams.is_empty());
        let mut over = false;
        if busy || v.queued.is_some() {
            // Each of these has a clock of its own.
        } else if let Some((_, line)) = &v.doctor {
            if !line.sent && quiet > self.s.dial {
                self.trouble(&mut v, n);
            } else if quiet > self.s.idle && v.letter.answer.is_none() {
                v.doctor = None;
                self.refuse(&mut v, "504 Gateway Timeout");
            } else {
                over = quiet > self.s.idle;
            }
        } else if v.greeting || !v.visitor.input.is_empty() {
            over = quiet > self.s.head;
        } else {
            over = quiet > self.s.idle;
        }
        let changed = v.last || v.letter.tries > 0;
        let parent = v.parent;
        if over && parent.is_none() {
            for stream in v.talk.iter().flat_map(|t| t.streams.values()) {
                self.visits.take(stream.visit);
            }
            return self.visits.forget(n);
        }
        if over {
            v.visitor.ended = true;
            v.last = true;
            v.doctor = None;
            v.visitor.output = Default::default();
        }
        self.visits.put_back(n, v);
        if over || changed {
            let (n, only) = parent.map_or((n, None), |(p, id)| (p, Some(id)));
            self.drive(n, only);
        }
    }
}

impl Work for Seven<'_> {
    fn come(&mut self, visitor: TcpStream, from: SocketAddr) -> Result<()> {
        let mut v = Visit::new(Line::new(visitor), from);
        if let Some(seal) = &self.s.seal {
            let seal = rustls::ServerConnection::new(seal.clone());
            v.visitor.seal = Some(Box::new(seal.map_err(Error::other)?));
            (v.sealed, v.greeting) = (true, true);
        }
        let n = self.visits.put(Box::new(v));
        let sock = self.visits.get(n).unwrap().visitor.sock.as_ref();
        self.p.watch(sock.unwrap(), n * 2)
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
        let (n, only) = v.parent.map_or((n, None), |(p, id)| (p, Some(id)));
        self.now = Instant::now();
        let more = self.drive(n, only);
        self.next_in_queue();
        more
    }

    fn tick(&mut self) {
        self.s = self.board.now();
        self.now = Instant::now();
        self.next_in_queue();
        for n in self.visits.numbers() {
            self.look_at_clock(n);
        }
        self.board.buckets.tidy();
        if let Some(file) = &self.s.log
            && !self.log.is_empty()
        {
            use std::io::Write;
            let mut open = std::fs::OpenOptions::new();
            let file = open.create(true).append(true).open(file);
            match file.and_then(|mut f| f.write_all(&self.log)) {
                Ok(()) => self.log.clear(),
                Err(e) => eprintln!("we can't write in the book: {e}"),
            }
        }
    }
}

pub fn run(door: &TcpListener, board: Arc<Board>, n: u64) -> Result<()> {
    let p = Poller::new()?;
    let seven = Seven {
        p: &p,
        s: board.now(),
        visits: Slots::new(),
        drawer: HashMap::new(),
        dice: Dice::new(n),
        board,
        queue: VecDeque::new(),
        log: vec![],
        now: Instant::now(),
    };
    serve(door, &p, seven)
}
