//! Items of several tracks in order of time.

use exact_units::Bytes;

/// Reads the items of the tracks of `R` in order of time, by the marks of the tracks.
///
/// It holds at most a limit of bytes. At the limit it gives the oldest item it has and counts it as out of order, so a
/// track that says nothing never stops the others for ever. Items of equal ticks keep one fixed order.
#[derive(Debug)]
pub struct ByTime<R> {
    reader: R,
    held_max: Bytes<u64>,
    out_of_order: u64,
}

// TODO(FEED-7): `ReadItems` for `ByTime`
impl<R> ByTime<R> {
    /// Orders what `reader` gives, holding at most `held_max` of it.
    pub fn new(reader: R, held_max: Bytes<u64>) -> Self {
        Self { reader, held_max, out_of_order: 0 }
    }

    /// The reader, to go on over another link.
    pub fn reader_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// The most it holds.
    pub fn held_max(&self) -> Bytes<u64> {
        self.held_max
    }

    /// How many items it gave before it knew that none earlier comes.
    pub fn out_of_order(&self) -> u64 {
        self.out_of_order
    }
}
