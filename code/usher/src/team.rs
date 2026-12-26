//! The doctors behind the desk, and the question who gets the next visitor.
use crate::dice::Dice;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// What we know about one doctor.
pub struct Card {
    pub addr: SocketAddr,
    /// Somebody with weight 2 gets twice as many as somebody with 1.
    pub weight: usize,
    /// How many visitors are there now, and how many there have been.
    pub busy: Arc<AtomicUsize>,
    pub seen: Arc<AtomicUsize>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    Turns,
    Least,
    Two,
    Chance,
}

pub struct Team {
    pub name: String,
    pub way: Way,
    pub cards: Vec<Arc<Card>>,
    points: Mutex<Vec<i64>>,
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
        }
    }
}

impl Team {
    pub fn new(name: &str, way: Way, cards: Vec<Arc<Card>>) -> Team {
        let points = vec![0; cards.len()].into();
        Team {
            name: name.to_string(),
            way,
            cards,
            points,
        }
    }

    /// How large is this one's share of the work? 0: none at all.
    fn share(&self, who: usize) -> usize {
        self.cards[who].weight * 100
    }

    /// Chooses one, and counts the visitor.
    pub fn choose(self: &Arc<Team>, dice: &mut Dice) -> Option<Seat> {
        let n = self.cards.len();
        let shares: Vec<usize> = (0..n).map(|i| self.share(i)).collect();
        let who = self.pick(&shares, dice)?;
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
            Way::Chance => Some(any()),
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
}
