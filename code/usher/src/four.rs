//! Layer 4: bytes come in, bytes go out, and nobody looks at them.
use crate::desk::{Work, serve};
use crate::dice::Dice;
use crate::line::{Line, dial};
use crate::poll::{Event, Poller};
use crate::settings::Board;
use crate::settings::Settings;
use crate::slots::Slots;
use crate::team::Seat;
use std::io::Result;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Instant;

pub struct Pair {
    pub visitor: Line,
    pub doctor: Line,
    /// Which doctor it is. When this goes, that one is less busy.
    pub seat: Option<Seat>,
    key: u64,
    /// Somebody has answered at the other end.
    pub reached: bool,
    pub last: Instant,
}

#[derive(PartialEq, Debug)]
pub enum Went {
    /// Nothing more can be done until something happens.
    Wait,
    /// There would be more to do, but others are waiting too.
    More,
    Over,
}

/// Moves on what can be moved from one line to the other.
pub fn pour(from: &mut Line, to: &mut Line) -> Result<bool> {
    let mut moved = from.fill()?;
    if to.output.is_empty() && !from.input.is_empty() {
        std::mem::swap(&mut from.input, &mut to.output);
        moved = true;
    }
    moved |= to.flush()?;
    let all_gone = from.input.is_empty() && to.output.is_empty();
    if from.ended && all_gone && to.can_write && !to.closed {
        to.close();
        moved = true;
    }
    Ok(moved)
}

/// Both directions, as far as they go, but not for ever.
pub fn both(a: &mut Line, b: &mut Line) -> Result<Went> {
    for _ in 0..16 {
        let there = pour(a, b)?;
        let back = pour(b, a)?;
        if a.closed && b.closed {
            return Ok(Went::Over);
        }
        if !there && !back {
            return Ok(Went::Wait);
        }
    }
    Ok(Went::More)
}

struct Four<'a> {
    p: &'a Poller,
    pairs: Slots<Pair>,
    s: Arc<Settings>,
    dice: Dice,
    board: Arc<Board>,
}

pub fn run(door: &TcpListener, board: Arc<Board>, n: u64) -> Result<()> {
    let p = Poller::new()?;
    let (s, dice) = (board.now(), Dice::new(n));
    serve(
        door,
        &p,
        Four {
            p: &p,
            pairs: Slots::new(),
            s,
            dice,
            board,
        },
    )
}

impl Four<'_> {
    /// Nobody answered there. Nothing has been sent yet, so we may ask
    /// somebody else. False: there is nobody.
    fn another(&mut self, n: usize) -> bool {
        let Some(pair) = self.pairs.get(n) else {
            return false;
        };
        let Some(seat) = pair.seat.take() else {
            return false;
        };
        if self.s.careless {
            return false;
        }
        seat.no_answer();
        let team = self.s.team();
        let next = team.choose(&mut self.dice, Some(seat.who), pair.key);
        let Some(next) = next else { return false };
        let Ok(sock) = dial(next.card().addr) else {
            return false;
        };
        if self.p.watch(&sock, n * 2 + 1).is_err() {
            return false;
        }
        let output = std::mem::take(&mut pair.doctor.output);
        pair.doctor = Line::new(sock);
        pair.doctor.output = output;
        pair.last = Instant::now();
        pair.seat = Some(next);
        true
    }
}

impl Work for Four<'_> {
    fn come(&mut self, visitor: TcpStream, from: SocketAddr) -> Result<()> {
        let key = crate::team::hash(from.ip().to_string().as_bytes());
        let team = self.s.team();
        let Some(seat) = team.choose(&mut self.dice, None, key) else {
            return Ok(()); // nobody is there, and the visitor has to go
        };
        let to = visitor.local_addr()?;
        let pair = Pair {
            visitor: Line::new(visitor),
            doctor: Line::new(dial(seat.card().addr)?),
            seat: Some(seat),
            key,
            reached: false,
            last: Instant::now(),
        };
        let n = self.pairs.put(pair);
        let pair = self.pairs.get(n).unwrap();
        if self.s.announce {
            // Tells the doctor in one line who is really calling.
            pair.doctor.output.put(
                format!(
                    "PROXY TCP4 {} {} {} {}\r\n",
                    from.ip(),
                    to.ip(),
                    from.port(),
                    to.port()
                )
                .as_bytes(),
            );
        }
        self.p.watch(pair.visitor.sock.as_ref().unwrap(), n * 2)?;
        self.p.watch(pair.doctor.sock.as_ref().unwrap(), n * 2 + 1)
    }

    fn hear(&mut self, e: Event) -> bool {
        let n = e.token / 2;
        let Some(pair) = self.pairs.get(n) else {
            return false;
        };
        let of_doctor = e.token % 2 == 1;
        let line = if of_doctor {
            &mut pair.doctor
        } else {
            &mut pair.visitor
        };
        line.can_read |= e.read;
        line.can_write |= e.write;
        if !pair.reached {
            if !of_doctor {
                return false; // we don't know yet if the doctor is there
            }
            let sock = pair.doctor.sock.as_ref().unwrap();
            pair.reached = sock.peer_addr().is_ok();
            if !pair.reached {
                if let Ok(None) = sock.take_error() {
                    return false; // it is still ringing
                }
                if !self.another(n) {
                    self.pairs.take(n);
                }
                return false;
            }
        }
        pair.last = Instant::now();
        match both(&mut pair.visitor, &mut pair.doctor) {
            Ok(Went::Wait) => false,
            Ok(Went::More) => true,
            Ok(Went::Over) | Err(_) => {
                self.pairs.take(n);
                false
            }
        }
    }

    fn tick(&mut self) {
        self.s = self.board.now();
        for n in self.pairs.numbers() {
            let pair = self.pairs.get(n).unwrap();
            let quiet = pair.last.elapsed();
            let over = if pair.reached {
                quiet > self.s.idle
            } else {
                quiet > self.s.dial && !self.another(n)
            };
            if over {
                self.pairs.take(n);
            }
        }
    }
}
