//! A bucket for each caller. It has a hole, and each letter pours a cup in.
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Default)]
pub struct Buckets(Mutex<HashMap<IpAddr, (f64, Instant)>>);

impl Buckets {
    /// Is there room for one more cup? `a_second` cups run out in a second,
    /// and `size` cups fit in.
    pub fn pour(&self, who: IpAddr, a_second: f64, size: f64) -> bool {
        let mut all = self.0.lock().unwrap();
        let now = Instant::now();
        let (full, last) = all.entry(who).or_insert((0.0, now));
        *full -= last.elapsed().as_secs_f64() * a_second;
        *full = full.max(0.0);
        *last = now;
        if *full + 1.0 > size {
            return false;
        }
        *full += 1.0;
        true
    }

    /// Forgets those who haven't been here for a minute.
    pub fn tidy(&self) {
        let mut all = self.0.lock().unwrap();
        if all.len() > 10_000 {
            all.retain(|_, (_, last)| last.elapsed().as_secs() < 60);
        }
    }
}
