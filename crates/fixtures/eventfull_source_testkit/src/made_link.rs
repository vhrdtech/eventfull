//! A link in memory that is late, gives messages twice and out of order, and loses what is on its way when it breaks.

use std::collections::BTreeMap;

use exact_units::Count;

exact_units::unit! {
    /// One turn of a [MadeLink], the only time it knows.
    pub struct Turn = "turn", base;
}

/// How a [MadeLink] behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkWays {
    /// The turns that a message takes, at most. One sent later may come earlier.
    pub delay_max: Count<Turn, u64>,
    /// Of 1000 messages, how many come twice.
    pub twice_permille: u64,
}

/// Messages on their way in one direction. The same seed and the same calls give the same link.
#[derive(Debug)]
pub struct MadeLink {
    ways: LinkWays,
    random: u64,
    now: u64,
    sent: u64,
    /// By when each comes, and its place among those sent
    on_the_way: BTreeMap<(u64, u64), Vec<u8>>,
}

impl MadeLink {
    /// One that behaves by `seed`.
    pub fn new(ways: LinkWays, seed: u64) -> Self {
        Self {
            ways,
            random: seed.wrapping_mul(2).wrapping_add(1),
            now: 0,
            sent: 0,
            on_the_way: BTreeMap::new(),
        }
    }

    fn random(&mut self, below: u64) -> u64 {
        // xorshift64*
        self.random ^= self.random >> 12;
        self.random ^= self.random << 25;
        self.random ^= self.random >> 27;
        (self.random.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) % below.max(1)
    }

    /// Sends `bytes`.
    pub fn send(&mut self, bytes: &[u8]) {
        let twice = self.random(1000) < self.ways.twice_permille;
        for _ in 0..=u32::from(twice) {
            let at = self.now + 1 + self.random(self.ways.delay_max.get());
            self.sent += 1;
            self.on_the_way.insert((at, self.sent), bytes.to_vec());
        }
    }

    /// The next one that has come.
    pub fn come(&mut self) -> Option<Vec<u8>> {
        let first = self.on_the_way.first_entry().filter(|e| e.key().0 <= self.now)?;
        Some(first.remove())
    }

    /// A turn passes.
    pub fn tick(&mut self) {
        self.now += 1;
    }

    /// Whether nothing is on its way.
    pub fn is_empty(&self) -> bool {
        self.on_the_way.is_empty()
    }

    /// It breaks: what is on its way is lost.
    pub fn lose(&mut self) {
        self.on_the_way.clear();
    }
}
