//! HPACK: the short way in which HTTP/2 writes the fields of a head.
use crate::tables::{HUFFMAN, STATIC};
use std::collections::{HashMap, VecDeque};

type Fields = Vec<(String, String)>;

/// Reads what the other side writes. It remembers earlier fields, because
/// later ones may point at them with a number.
pub struct Unpack {
    seen: VecDeque<(String, String)>,
    size: usize,
    codes: HashMap<(u32, u8), u8>,
}

/// So many bytes of earlier fields are remembered.
const SIZE: usize = 4096;

/// A number that begins in the lower bits of a byte. If it doesn't fit
/// there, it goes on in the bytes behind, seven bits in each.
fn number(b: &mut &[u8], bits: u32) -> Result<usize, &'static str> {
    let max = (1 << bits) - 1;
    let mut next = || {
        let (first, rest) = b.split_first().ok_or("too short")?;
        *b = rest;
        Ok::<usize, &str>(*first as usize)
    };
    let mut n = next()? & max;
    if n < max {
        return Ok(n);
    }
    for shift in [0, 7, 14, 21] {
        let x = next()?;
        n += (x & 127) << shift;
        if x < 128 {
            return Ok(n);
        }
    }
    Err("this number is too large")
}

impl Unpack {
    pub fn new() -> Unpack {
        let codes = HUFFMAN.iter().enumerate().map(|(i, c)| (*c, i as u8));
        let codes = codes.collect();
        Unpack {
            seen: VecDeque::new(),
            size: 0,
            codes,
        }
    }

    fn text(&self, b: &mut &[u8]) -> Result<String, &'static str> {
        let packed = b.first().ok_or("too short")? & 128 != 0;
        let n = number(b, 7)?;
        let (raw, rest) = b.split_at_checked(n).ok_or("too short")?;
        *b = rest;
        let bytes = if packed {
            self.letters(raw)?
        } else {
            raw.to_vec()
        };
        String::from_utf8(bytes).map_err(|_| "not a text")
    }

    /// Frequent letters have short codes, rare ones have long codes.
    fn letters(&self, raw: &[u8]) -> Result<Vec<u8>, &'static str> {
        let (mut out, mut code, mut len) = (vec![], 0u32, 0u8);
        for byte in raw {
            for k in (0..8).rev() {
                code = code << 1 | (byte >> k & 1) as u32;
                len += 1;
                if let Some(letter) = self.codes.get(&(code, len)) {
                    out.push(*letter);
                    (code, len) = (0, 0);
                } else if len >= 30 {
                    return Err("there is no such code");
                }
            }
        }
        // The last byte is filled up with ones.
        if len > 7 || code != (1 << len) - 1 {
            return Err("a code breaks off");
        }
        Ok(out)
    }

    /// Numbers 1 to 61 are in the printed table, the others were seen here.
    fn at(&self, i: usize) -> Result<(String, String), &'static str> {
        match i {
            0 => Err("there is no number 0"),
            1..=61 => {
                let (name, value) = STATIC[i - 1];
                Ok((name.into(), value.into()))
            }
            _ => self.seen.get(i - 62).cloned().ok_or("no such number"),
        }
    }

    fn shrink(&mut self, max: usize) {
        while self.size > max {
            let (name, value) = self.seen.pop_back().unwrap();
            self.size -= name.len() + value.len() + 32;
        }
    }

    pub fn fields(&mut self, mut b: &[u8]) -> Result<Fields, &'static str> {
        let mut out = vec![];
        while let Some(x) = b.first().copied() {
            if x >= 128 {
                // Name and value have been seen before.
                let i = number(&mut b, 7)?;
                out.push(self.at(i)?);
                continue;
            }
            if x & 0b1110_0000 == 0b0010_0000 {
                let max = number(&mut b, 5)?;
                if max > SIZE {
                    return Err("we don't remember that much");
                }
                self.shrink(max);
                continue;
            }
            let keep = x & 64 != 0;
            let i = number(&mut b, if keep { 6 } else { 4 })?;
            let name = if i == 0 {
                self.text(&mut b)?
            } else {
                self.at(i)?.0
            };
            let value = self.text(&mut b)?;
            if keep {
                self.size += name.len() + value.len() + 32;
                self.seen.push_front((name.clone(), value.clone()));
                self.shrink(SIZE);
            }
            out.push((name, value));
        }
        Ok(out)
    }
}

/// We ourselves write everything out in full. That is allowed.
pub fn pack(fields: &[(String, String)]) -> Vec<u8> {
    let mut out = vec![];
    for (name, value) in fields {
        out.push(0);
        for text in [name, value] {
            let mut n = text.len();
            if n < 127 {
                out.push(n as u8);
            } else {
                out.push(127);
                n -= 127;
                while n >= 128 {
                    out.push(n as u8 | 128);
                    n >>= 7;
                }
                out.push(n as u8);
            }
            out.extend(text.bytes());
        }
    }
    out
}
