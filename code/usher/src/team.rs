//! The doctors behind the desk, and the question who gets the next visitor.
use crate::dice::Dice;
use crate::dice::mix;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What we know about one doctor.
pub struct Card {
    pub addr: SocketAddr,
    /// Somebody with weight 2 gets twice as many as somebody with 1.
    pub weight: usize,
    /// How many visitors are there now, and how many there have been.
    pub busy: Arc<AtomicUsize>,
    pub seen: Arc<AtomicUsize>,
    /// Is anybody there? And are new visitors still welcome?
    pub well: AtomicBool,
    pub resting: bool,
    back_since: Mutex<Option<Instant>>,
    /// Not more than this many at once. 0: no limit.
    pub most: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    Turns,
    Least,
    Two,
    Chance,
    Same,
}

pub struct Team {
    pub name: String,
    pub way: Way,
    pub cards: Vec<Arc<Card>>,
    /// So many seconds somebody who comes back is spared.
    pub gentle: f64,
    points: Mutex<Vec<i64>>,
    table: Vec<u16>,
}

/// A place at a doctor's. When it is dropped, that one is less busy.
pub struct Seat {
    team: Arc<Team>,
    pub who: usize,
}

impl Seat {
    pub fn card(&self) -> &Arc<Card> {
        &self.team.cards[self.who]
    }

    /// No answer there. Nobody is sent until somebody is seen there again.
    pub fn no_answer(&self) {
        self.card().set_well(false);
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.card().busy.fetch_sub(1, Relaxed);
    }
}

impl Card {
    pub fn new(addr: SocketAddr, weight: usize) -> Card {
        Card {
            addr,
            weight,
            busy: Arc::default(),
            seen: Arc::default(),
            well: true.into(),
            resting: false,
            back_since: None.into(),
            most: 0,
        }
    }

    /// The same doctor in new settings: what we have learnt stays.
    pub fn go_on(mut self, old: &Card) -> Card {
        self.busy = old.busy.clone();
        self.seen = old.seen.clone();
        self.well = old.well.load(Relaxed).into();
        self
    }

    pub fn set_well(&self, well: bool) {
        if self.well.swap(well, Relaxed) != well {
            let word = if well { "is back" } else { "doesn't answer" };
            eprintln!("{} {word}", self.addr);
            *self.back_since.lock().unwrap() = well.then(Instant::now);
        }
    }
}

impl Team {
    pub fn new(name: &str, way: Way, cards: Vec<Arc<Card>>) -> Team {
        let points = vec![0; cards.len()].into();
        let names: Vec<_> = cards.iter().map(|c| c.addr.to_string()).collect();
        let table = if way == Way::Same {
            table(&names)
        } else {
            vec![]
        };
        let name = name.to_string();
        Team {
            name,
            way,
            cards,
            gentle: 0.0,
            points,
            table,
        }
    }

    /// How large is this one's share of the work? 0: none at all.
    fn share(&self, who: usize) -> usize {
        let card = &self.cards[who];
        if card.resting || !card.well.load(Relaxed) {
            return 0;
        }
        if card.most > 0 && card.busy.load(Relaxed) >= card.most {
            return 0;
        }
        let full = card.weight * 100;
        if self.gentle == 0.0 {
            return full;
        }
        // Whoever has just come back gets a little at first, then more.
        match *card.back_since.lock().unwrap() {
            Some(t) if t.elapsed().as_secs_f64() < self.gentle => {
                let part = t.elapsed().as_secs_f64() / self.gentle;
                ((full as f64 * part) as usize).max(1)
            }
            _ => full,
        }
    }

    /// Chooses one, and counts the visitor.
    pub fn choose(
        self: &Arc<Team>,
        dice: &mut Dice,
        not: Option<usize>,
        key: u64,
    ) -> Option<Seat> {
        let n = self.cards.len();
        let share = |i| if Some(i) == not { 0 } else { self.share(i) };
        let shares: Vec<usize> = (0..n).map(share).collect();
        let who = match self.way {
            Way::Same => self.same(&shares, key)?,
            _ => self.pick(&shares, dice)?,
        };
        self.cards[who].busy.fetch_add(1, Relaxed);
        self.cards[who].seen.fetch_add(1, Relaxed);
        Some(Seat {
            team: self.clone(),
            who,
        })
    }

    fn pick(&self, shares: &[usize], dice: &mut Dice) -> Option<usize> {
        let there: Vec<usize> =
            (0..shares.len()).filter(|i| shares[*i] > 0).collect();
        if there.is_empty() {
            return None;
        }
        let mut any = || there[dice.below(there.len())];
        match self.way {
            Way::Turns => self.turns(shares),
            Way::Least => {
                let mut best = any();
                for i in &there {
                    best = self.less_busy(best, *i, shares);
                }
                Some(best)
            }
            Way::Two => Some(self.less_busy(any(), any(), shares)),
            Way::Chance | Way::Same => Some(any()),
        }
    }

    /// Who of the two has less to do, measured by the share?
    fn less_busy(&self, a: usize, b: usize, shares: &[usize]) -> usize {
        let busy = |i: usize| self.cards[i].busy.load(Relaxed);
        if busy(b) * shares[a] < busy(a) * shares[b] {
            b
        } else {
            a
        }
    }

    /// Everybody gets points for their share. Whoever has the most is next
    /// and gives back as many as were handed out.
    fn turns(&self, shares: &[usize]) -> Option<usize> {
        let mut points = self.points.lock().unwrap();
        for (p, share) in points.iter_mut().zip(shares) {
            *p += *share as i64;
        }
        let there = (0..shares.len()).filter(|i| shares[*i] > 0);
        let next = there.max_by_key(|i| (points[*i], usize::MAX - i))?;
        points[next] -= shares.iter().sum::<usize>() as i64;
        Some(next)
    }

    /// Always the same one for the same key, as long as they are there.
    fn same(&self, shares: &[usize], mut key: u64) -> Option<usize> {
        for _ in 0..64 {
            let who = self.table[key as usize % self.table.len()] as usize;
            if shares[who] > 0 {
                return Some(who);
            }
            key = mix(key); // each visitor has a second choice of their own
        }
        shares.iter().position(|s| *s > 0)
    }
}

/// Makes a large number out of any bytes.
pub fn hash(bytes: &[u8]) -> u64 {
    mix(bytes.iter().fold(0xcbf29ce484222325, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x100000001b3)
    }))
}

/// How many places the table has. It must be a prime number.
pub const PLACES: usize = 65_537;

/// The doctors take turns, and each time each of them takes the next free
/// place on their own list of favourites.
pub fn table(names: &[String]) -> Vec<u16> {
    let mut table = vec![u16::MAX; PLACES];
    let mut lists: Vec<(usize, usize)> = names
        .iter()
        .map(|name| {
            let h = hash(name.as_bytes());
            let first = h as usize % PLACES;
            let step = mix(h) as usize % (PLACES - 1) + 1;
            (first, step)
        })
        .collect();
    for n in 0..if names.is_empty() { 0 } else { PLACES } {
        let who = n % names.len();
        let (at, step) = &mut lists[who];
        while table[*at] != u16::MAX {
            *at = (*at + *step) % PLACES;
        }
        table[*at] = who as u16;
    }
    table
}
