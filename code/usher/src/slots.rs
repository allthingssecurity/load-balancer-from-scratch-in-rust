//! Numbered places. The number goes to the system with each line we watch,
//! and comes back when something happens there.
pub struct Slots<T> {
    list: Vec<Option<T>>,
    free: Vec<usize>,
}

impl<T> Slots<T> {
    pub fn new() -> Slots<T> {
        Slots {
            list: vec![],
            free: vec![],
        }
    }

    pub fn put(&mut self, thing: T) -> usize {
        let n = self.free.pop().unwrap_or(self.list.len());
        if n == self.list.len() {
            self.list.push(None);
        }
        self.list[n] = Some(thing);
        n
    }

    pub fn get(&mut self, n: usize) -> Option<&mut T> {
        self.list.get_mut(n)?.as_mut()
    }

    pub fn take(&mut self, n: usize) -> Option<T> {
        let thing = self.list.get_mut(n)?.take();
        if thing.is_some() {
            self.free.push(n);
        }
        thing
    }

    /// Lifts something out for a moment; its place is kept for it.
    pub fn lift(&mut self, n: usize) -> Option<T> {
        self.list.get_mut(n)?.take()
    }

    pub fn put_back(&mut self, n: usize, thing: T) {
        self.list[n] = Some(thing);
    }

    pub fn forget(&mut self, n: usize) {
        self.free.push(n);
    }

    pub fn numbers(&self) -> Vec<usize> {
        (0..self.list.len())
            .filter(|n| self.list[*n].is_some())
            .collect()
    }
}
