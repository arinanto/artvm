use std::cell::Cell;

pub struct SplitMix64(pub Cell<u64>);

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self(Cell::new(seed))
    }

    pub fn next(&self) -> u64 {
        // &self now: state moves through the Cell
        let n = self.0.get().wrapping_add(0x9e3779b97f4a7c15);
        self.0.set(n);
        let mut z = n;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
}
