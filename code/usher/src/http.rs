//! As much HTTP/1.1 as somebody in the middle has to understand.
use crate::line::Tray;

/// How a letter goes on after its head.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Body {
    None,
    /// So many bytes are still to come.
    Length(u64),
    Chunks(Chunk),
    /// Until the line is closed.
    ToTheEnd,
}

/// Where we are in a body that comes in chunks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Chunk {
    /// In the line with the size: the size so far, how many digits, and
    /// whether we are behind a semicolon, where notes may stand.
    Size {
        size: u64,
        digits: u8,
        note: bool,
    },
    Data(u64),
    AfterData,
    /// Behind the last chunk: how long is this line so far?
    Last(usize),
}

pub const CHUNKS: Body = Body::Chunks(Chunk::Size {
    size: 0,
    digits: 0,
    note: false,
});

pub struct Head {
    /// `GET /shop HTTP/1.1` or `HTTP/1.1 200 OK`.
    pub first: String,
    pub fields: Vec<(String, String)>,
    /// How many bytes the head has, with the empty line.
    pub len: usize,
}

const BAD: &str = "400 Bad Request";

/// Letters, digits and a few signs: more may not stand in a name.
fn is_name(s: &str) -> bool {
    let sign = |b| b"!#$%&'*+-.^_`|~".contains(&b);
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || sign(b))
}

fn is(list: &[&str], name: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(name))
}

/// Reads a head. `None`: it isn't all there yet. An error is what we have
/// to tell the visitor.
pub fn head(bytes: &[u8]) -> Result<Option<Head>, &'static str> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n");
    if end.unwrap_or(bytes.len()) > 16 * 1024 {
        return Err("431 Request Header Fields Too Large");
    }
    let Some(end) = end else { return Ok(None) };
    let text = std::str::from_utf8(&bytes[..end]).map_err(|_| BAD)?;
    let odd = |b: u8| b == 127 || b < 32 && !b"\t\r\n".contains(&b);
    if text.bytes().any(odd) {
        return Err(BAD);
    }
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("").to_string();
    let mut fields = vec![];
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        if !is_name(name) || value.contains(['\r', '\n']) {
            return Err(BAD);
        }
        let value = value.trim_matches([' ', '\t']);
        fields.push((name.to_string(), value.to_string()));
    }
    if first.contains(['\r', '\n']) {
        return Err(BAD);
    }
    Ok(Some(Head {
        first,
        fields,
        len: end + 4,
    }))
}

impl Head {
    pub fn all(&self, name: &str) -> Vec<&str> {
        let same = |f: &&(String, String)| f.0.eq_ignore_ascii_case(name);
        self.fields
            .iter()
            .filter(same)
            .map(|f| f.1.as_str())
            .collect()
    }

    /// Is this word in the list, as in `Connection: close, x-mine`?
    pub fn says(&self, name: &str, word: &str) -> bool {
        let words = self.all(name).into_iter().flat_map(|v| v.split(','));
        words
            .into_iter()
            .any(|w| w.trim().eq_ignore_ascii_case(word))
    }

    /// How long is the body? If there are two answers, we don't guess.
    /// `None`: the head says nothing about it.
    pub fn body(&self) -> Result<Option<Body>, &'static str> {
        let chunked = self.all("transfer-encoding");
        let lengths = self.all("content-length");
        match (&chunked[..], &lengths[..]) {
            ([], []) => Ok(None),
            ([how], []) if how.eq_ignore_ascii_case("chunked") => {
                Ok(Some(CHUNKS))
            }
            ([], [n]) => {
                if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(BAD);
                }
                match n.parse().map_err(|_| BAD)? {
                    0 => Ok(Some(Body::None)),
                    n => Ok(Some(Body::Length(n))),
                }
            }
            _ => Err(BAD),
        }
    }

    /// The head as we pass it on: without what was meant only for us, and
    /// with what we have to add.
    pub fn write(&self, extra: &[(&str, String)]) -> Vec<u8> {
        let mut leave = vec![
            "connection",
            "keep-alive",
            "proxy-connection",
            "te",
            "upgrade",
        ];
        // The visitor may name more, but nobody can talk us into leaving
        // these three out.
        let needed = ["host", "content-length", "transfer-encoding"];
        for list in self.all("connection") {
            let words = list.split(',').map(|word| word.trim());
            leave.extend(words.filter(|word| !is(&needed, word)));
        }
        leave.extend(extra.iter().map(|e| e.0));
        let mut out = String::with_capacity(self.len + 128);
        out += &self.first;
        let kept = self.fields.iter().filter(|f| !is(&leave, &f.0));
        let kept = kept.map(|f| (f.0.as_str(), f.1.as_str()));
        for (name, value) in
            kept.chain(extra.iter().map(|e| (e.0, e.1.as_str())))
        {
            out += "\r\n";
            out += name;
            out += ": ";
            out += value;
        }
        out += "\r\n\r\n";
        out.into_bytes()
    }
}

impl Body {
    /// Carries on what is there of the body, and says whether anything
    /// moved and whether that was the end. The marks between the chunks we
    /// write ourselves, so that nobody behind us can read them differently.
    pub fn carry(
        &mut self,
        from: &mut Tray,
        to: &mut Tray,
    ) -> Result<(bool, bool), &'static str> {
        let marks = matches!(self, Body::Chunks(_));
        let (n, end) = self.pass(from.rest(), &mut |part| {
            if marks {
                to.put(format!("{:x}\r\n", part.len()).as_bytes());
            }
            to.put(part);
            if marks {
                to.put(b"\r\n");
            }
        })?;
        if marks && end {
            to.put(b"0\r\n\r\n");
        }
        from.take(n);
        Ok((n > 0, end))
    }

    /// How many of these bytes still belong to the body, and is it over?
    /// `out` gets what is inside, without the marks between the chunks.
    pub fn pass(
        &mut self,
        bytes: &[u8],
        out: &mut dyn FnMut(&[u8]),
    ) -> Result<(usize, bool), &'static str> {
        match self {
            Body::None => Ok((0, true)),
            Body::ToTheEnd => {
                out(bytes);
                Ok((bytes.len(), false))
            }
            Body::Length(left) => {
                let n = (*left).min(bytes.len() as u64);
                *left -= n;
                out(&bytes[..n as usize]);
                Ok((n as usize, *left == 0))
            }
            Body::Chunks(chunk) => chunk.pass(bytes, out),
        }
    }
}

impl Chunk {
    fn pass(
        &mut self,
        bytes: &[u8],
        out: &mut dyn FnMut(&[u8]),
    ) -> Result<(usize, bool), &'static str> {
        let mut at = 0;
        while at < bytes.len() {
            if let Chunk::Data(left) = self {
                let n = (*left).min((bytes.len() - at) as u64) as usize;
                out(&bytes[at..at + n]);
                at += n;
                *left -= n as u64;
                if *left == 0 {
                    *self = Chunk::AfterData;
                }
                continue;
            }
            let b = bytes[at];
            at += 1;
            match self {
                _ if b == b'\r' => {}
                Chunk::Size { size, digits, .. } if b == b'\n' => {
                    if *digits == 0 {
                        return Err(BAD);
                    }
                    *self = match *size {
                        0 => Chunk::Last(0),
                        n => Chunk::Data(n),
                    };
                }
                Chunk::Size { size, digits, note } => {
                    if *note || b == b';' {
                        *note = true;
                        continue;
                    }
                    let digit = (b as char).to_digit(16).ok_or(BAD)?;
                    if *digits == 15 {
                        return Err(BAD);
                    }
                    *size = *size * 16 + digit as u64;
                    *digits += 1;
                }
                Chunk::AfterData if b == b'\n' => {
                    let (size, digits, note) = (0, 0, false);
                    *self = Chunk::Size { size, digits, note };
                }
                Chunk::Last(0) if b == b'\n' => return Ok((at, true)),
                Chunk::Last(len) => {
                    *len = if b == b'\n' { 0 } else { *len + 1 };
                }
                _ => return Err(BAD),
            }
        }
        Ok((at, false))
    }
}
