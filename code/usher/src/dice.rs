//! Dice that always fall in the same way, so that we can compare numbers.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed)
    }

    /// A number from 0 up to, but not including, `n`.
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        (mix(self.0) % n as u64) as usize
    }

    /// How long until the next one comes, if on average it takes `mean`?
    pub fn wait(&mut self, mean: f64) -> f64 {
        let x = (self.below(1 << 30) + 1) as f64 / (1u64 << 30) as f64;
        -x.ln() * mean
    }
}

/// Stirs a number until it no longer looks like the one that came in.
pub fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}
