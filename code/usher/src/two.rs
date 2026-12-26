//! HTTP/2 with the visitor. Each stream becomes an ordinary letter to a
//! visit that is there only in memory. This file translates both ways.
use crate::hpack::{Unpack, pack};
use crate::http::{self, Body};
use crate::line::{Line, Tray};
use std::collections::BTreeMap;

type Bad = &'static str;

/// So many letters at once on one line.
const MOST: u32 = 100;

/// The kinds of frames.
pub const DATA: u8 = 0;
pub const HEAD: u8 = 1;
pub const RESET: u8 = 3;
const SETTINGS: u8 = 4;
const PING: u8 = 6;
const GOODBYE: u8 = 7;
pub const WINDOW: u8 = 8;
const MORE_HEAD: u8 = 9;

/// The flags we need.
pub const END: u8 = 1; // this was the last frame of the stream
pub const HEAD_DONE: u8 = 4;
const PADDED: u8 = 8;
const PRIORITY: u8 = 32;

pub struct Stream {
    pub visit: usize,
    /// So many bytes we may still send on this stream.
    window: i64,
    /// The letter's body goes on in chunks. It isn't finished yet.
    chunked: bool,
    asking: bool,
    /// What has come and doesn't fit into the visit's tray yet, and for
    /// how many bytes we still have to give the visitor new room.
    wait: Vec<u8>,
    owed: usize,
    answer: Option<Body>,
    /// The visitor asked with HEAD and wants no body.
    bare: bool,
    done: bool,
}

pub struct Talk {
    unpack: Unpack,
    pub streams: BTreeMap<u32, Stream>,
    /// So many bytes we may still send on the whole line, and on a stream
    /// that begins.
    window: i64,
    first_window: i64,
    greeted: bool,
    last: u32,
    /// A head that goes on in the next frame.
    head: Option<(u32, bool, Vec<u8>)>,
    pub over: bool,
    /// Something moved last time. The streams want to be looked at again.
    pub again: bool,
}

/// What a frame means for the visits.
pub enum Todo {
    Nothing,
    Open(u32, Vec<u8>),
    Look(u32),
    Drop(u32),
}

/// Length, kind, flags, number of the stream: nine bytes, then the rest.
pub fn frame(out: &mut Tray, kind: u8, flags: u8, id: u32, body: &[u8]) {
    out.put(&(body.len() as u32).to_be_bytes()[1..]);
    out.put(&[kind, flags]);
    out.put(&id.to_be_bytes());
    out.put(body);
}

pub fn reset(out: &mut Tray, id: u32, why: u32) {
    frame(out, RESET, 0, id, &why.to_be_bytes());
}

fn word(b: &[u8]) -> Result<u32, Bad> {
    let four = b.first_chunk().ok_or("too short")?;
    Ok(u32::from_be_bytes(*four))
}

/// The fields of a request, written as an HTTP/1.1 letter. `end`: it has
/// no body. The second answer: the body will go on in chunks.
fn letter(
    fields: Vec<(String, String)>,
    end: bool,
) -> Result<(Vec<u8>, bool), Bad> {
    let (mut method, mut path, mut host) = (None, None, None);
    let (mut rest, mut cookies) = (String::new(), vec![]);
    let (mut length, mut normal) = (false, false);
    for (name, value) in fields {
        let odd = |b: u8| b < 32 && b != 9 || b == 127;
        if value.bytes().any(odd) || !name.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("this may not stand in a field");
        }
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err("names are written small");
        }
        if let Some(special) = name.strip_prefix(':') {
            let place = match special {
                "method" => &mut method,
                "path" => &mut path,
                "authority" => &mut host,
                "scheme" => continue,
                _ => return Err("an unknown special field"),
            };
            let twice = place.is_some();
            if normal || twice || value.is_empty() || value.contains(' ') {
                return Err("a special field in the wrong place");
            }
            *place = Some(value);
            continue;
        }
        normal = true;
        match name.as_str() {
            "connection" | "transfer-encoding" | "keep-alive" | "upgrade"
            | "proxy-connection" => return Err("not in HTTP/2"),
            "host" => {
                if *host.get_or_insert(value.clone()) != value {
                    return Err("two different hosts");
                }
            }
            "cookie" => cookies.push(value),
            "te" => {}
            _ => {
                length |= name == "content-length";
                rest += &format!("{name}: {value}\r\n");
            }
        }
    }
    let (Some(method), Some(path), Some(host)) = (method, path, host) else {
        return Err("a special field is missing");
    };
    if !cookies.is_empty() {
        rest += &format!("cookie: {}\r\n", cookies.join("; "));
    }
    let chunked = !end && !length;
    if chunked {
        rest += "transfer-encoding: chunked\r\n";
    }
    let all = format!("{method} {path} HTTP/1.1\r\nhost: {host}\r\n{rest}\r\n");
    Ok((all.into_bytes(), chunked))
}

impl Stream {
    /// Part of a body has come.
    fn add(&mut self, part: &[u8], end: bool) {
        if self.chunked && !part.is_empty() {
            self.wait.extend(format!("{:x}\r\n", part.len()).bytes());
        }
        self.wait.extend(part);
        if self.chunked && !part.is_empty() {
            self.wait.extend(b"\r\n");
        }
        if end {
            self.asking = false;
            if self.chunked {
                self.wait.extend(b"0\r\n\r\n");
            }
        }
    }
}

impl Talk {
    pub fn new() -> Talk {
        Talk {
            unpack: Unpack::new(),
            streams: BTreeMap::new(),
            window: 65_535,
            first_window: 65_535,
            greeted: false,
            last: 0,
            head: None,
            over: false,
            again: false,
        }
    }

    /// Reads one frame. `None`: it isn't all there yet.
    pub fn read(&mut self, visitor: &mut Line) -> Result<Option<Todo>, Bad> {
        let b = visitor.input.rest();
        if !self.greeted {
            let hello = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
            if b.len() < hello.len() {
                return Ok(None);
            }
            if !b.starts_with(hello) {
                return Err("this is not HTTP/2");
            }
            visitor.input.take(hello.len());
            self.greeted = true;
            let mut most = vec![0, 3];
            most.extend(MOST.to_be_bytes());
            frame(&mut visitor.output, SETTINGS, 0, 0, &most);
            return Ok(Some(Todo::Nothing));
        }
        if b.len() < 9 {
            return Ok(None);
        }
        let n = word(&[0, b[0], b[1], b[2]])? as usize;
        if n > 16_384 {
            return Err("this frame is too large");
        }
        if b.len() < 9 + n {
            return Ok(None);
        }
        let (kind, flags, id) = (b[3], b[4], word(&b[5..])? & 0x7fff_ffff);
        let body = b[9..9 + n].to_vec();
        visitor.input.take(9 + n);
        self.understand(kind, flags, id, &body, &mut visitor.output)
            .map(Some)
    }

    fn understand(
        &mut self,
        kind: u8,
        flags: u8,
        id: u32,
        mut b: &[u8],
        out: &mut Tray,
    ) -> Result<Todo, Bad> {
        if self.head.is_some() && kind != MORE_HEAD {
            return Err("the head should go on here");
        }
        let whole = b.len();
        if matches!(kind, DATA | HEAD) && flags & PADDED != 0 {
            let (pad, rest) = b.split_first().ok_or("too short")?;
            let left = rest.len().checked_sub(*pad as usize);
            b = &rest[..left.ok_or("too short")?];
        }
        match kind {
            DATA => {
                if whole > 0 {
                    // The line as a whole gets its room back at once.
                    let room = (whole as u32).to_be_bytes();
                    frame(out, WINDOW, 0, 0, &room);
                }
                let Some(s) = self.streams.get_mut(&id) else {
                    return Ok(Todo::Nothing);
                };
                if !s.asking || s.owed > 1 << 17 {
                    return Err("nobody has room for this");
                }
                s.owed += whole;
                s.add(b, flags & END != 0);
                Ok(Todo::Look(id))
            }
            HEAD => {
                if flags & PRIORITY != 0 {
                    b = b.get(5..).ok_or("too short")?;
                }
                let new = id > self.last && id % 2 == 1;
                if !new && !self.streams.contains_key(&id) {
                    return Err("a number that can't be");
                }
                self.head = Some((id, flags & END != 0, b.to_vec()));
                self.head_done(flags, out)
            }
            MORE_HEAD => {
                let head = self.head.as_mut().filter(|h| h.0 == id);
                let head = head.ok_or("there is no head to go on with")?;
                head.2.extend(b);
                if head.2.len() > 65_536 {
                    return Err("this head is too long");
                }
                self.head_done(flags, out)
            }
            RESET => Ok(Todo::Drop(id)),
            SETTINGS if flags & 1 == 0 => {
                for setting in b.chunks(6) {
                    let value = word(setting.get(2..).ok_or("too short")?)?;
                    if setting[..2] == [0, 4] {
                        let more = value as i64 - self.first_window;
                        self.first_window = value as i64;
                        for s in self.streams.values_mut() {
                            s.window += more;
                        }
                    }
                }
                frame(out, SETTINGS, 1, 0, &[]);
                Ok(Todo::Nothing)
            }
            PING if flags & 1 == 0 => {
                frame(out, PING, 1, 0, b);
                Ok(Todo::Nothing)
            }
            GOODBYE => {
                self.over = true;
                Ok(Todo::Nothing)
            }
            WINDOW => {
                let more = (word(b)? & 0x7fff_ffff) as i64;
                if id == 0 {
                    self.window += more;
                } else if let Some(s) = self.streams.get_mut(&id) {
                    s.window += more;
                }
                Ok(Todo::Nothing)
            }
            _ => Ok(Todo::Nothing),
        }
    }

    /// If the head is complete, a new stream begins.
    fn head_done(&mut self, flags: u8, out: &mut Tray) -> Result<Todo, Bad> {
        if flags & HEAD_DONE == 0 {
            return Ok(Todo::Nothing);
        }
        let Some((id, end, raw)) = self.head.take() else {
            return Ok(Todo::Nothing);
        };
        // This has to be read in any case, or the memory gets out of step.
        let fields = self.unpack.fields(&raw)?;
        if id <= self.last {
            // Fields behind the body. We leave them out.
            if let Some(s) = self.streams.get_mut(&id).filter(|s| s.asking) {
                s.add(&[], true);
            }
            return Ok(Todo::Look(id));
        }
        self.last = id;
        if self.streams.len() >= MOST as usize {
            reset(out, id, 7); // refused; the visitor may try again
            return Ok(Todo::Nothing);
        }
        let Ok((letter, chunked)) = letter(fields, end) else {
            reset(out, id, 1);
            return Ok(Todo::Nothing);
        };
        let stream = Stream {
            visit: usize::MAX,
            window: self.first_window,
            chunked,
            asking: !end,
            wait: vec![],
            owed: 0,
            answer: None,
            bare: letter.starts_with(b"HEAD "),
            done: false,
        };
        self.streams.insert(id, stream);
        Ok(Todo::Open(id, letter))
    }

    /// What the visit in memory wants to say goes out as frames, and what
    /// has come for it goes in. The answers: something moved; it is done.
    pub fn pump(
        &mut self,
        id: u32,
        child: &mut Line,
        visitor: &mut Line,
    ) -> Result<(bool, bool), Bad> {
        let Some(s) = self.streams.get_mut(&id) else {
            return Ok((false, true));
        };
        let mut moved = false;
        if !child.input.is_full() && (!s.wait.is_empty() || s.owed > 0) {
            child.input.put(&s.wait);
            s.wait.clear();
            if s.owed > 0 {
                let room = (s.owed as u32).to_be_bytes();
                frame(&mut visitor.output, WINDOW, 0, id, &room);
                s.owed = 0;
            }
            moved = true;
        }
        while !child.output.is_empty() && !s.done {
            let Some(body) = s.answer.as_mut() else {
                let Some(head) = http::head(child.output.rest())? else {
                    break;
                };
                child.output.take(head.len);
                let out = &mut visitor.output;
                s.answer = answer(&head, s.bare, id, out)?;
                s.done = s.answer == Some(Body::None);
                moved = true;
                continue;
            };
            let room = s.window.min(self.window).min(16_384);
            if room <= 0 || visitor.output.is_full() {
                break;
            }
            let rest = child.output.rest();
            let rest = &rest[..rest.len().min(room as usize)];
            let mut inside = vec![];
            let (n, end) =
                body.pass(rest, &mut |part| inside.extend_from_slice(part))?;
            child.output.take(n);
            s.window -= inside.len() as i64;
            self.window -= inside.len() as i64;
            s.done = end;
            moved = true;
            if end || !inside.is_empty() {
                let flags = if end { END } else { 0 };
                frame(&mut visitor.output, DATA, flags, id, &inside);
            }
        }
        Ok((moved, s.done))
    }
}

/// The head of an answer goes out. Back comes how the body is measured, or
/// `None` if this was only "go on" and the answer itself is still to come.
fn answer(
    head: &http::Head,
    bare: bool,
    id: u32,
    out: &mut Tray,
) -> Result<Option<Body>, Bad> {
    let code = head.first.split(' ').nth(1).unwrap_or("502").to_string();
    let early = code.starts_with('1');
    let nothing = bare || code == "204" || code == "304";
    let body = match head.body()? {
        _ if nothing => Body::None,
        body => body.unwrap_or(Body::ToTheEnd),
    };
    let not = ["connection", "transfer-encoding", "keep-alive"];
    let mut fields = vec![(":status".to_string(), code)];
    for (name, value) in &head.fields {
        let name = name.to_ascii_lowercase();
        if !not.contains(&name.as_str()) {
            fields.push((name, value.clone()));
        }
    }
    let end = if body == Body::None && !early { END } else { 0 };
    frame(out, HEAD, HEAD_DONE | end, id, &pack(&fields));
    Ok(if early { None } else { Some(body) })
}
