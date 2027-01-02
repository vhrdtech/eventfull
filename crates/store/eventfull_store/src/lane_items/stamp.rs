//! How a lane's stamp is made.

use std::hash::{Hash, Hasher};

use eventfull_time::TickSpan;

use super::ask::{LaneAsk, LaneStamp, Question};
use crate::store::{Inner, Session};
use crate::timeline::TimelineTrack;

/// The first 128 bits of blake3 over what is told.
pub(super) struct Stamping(blake3::Hasher);

impl Stamping {
    /// Starts with the handle and what is asked of lane `asked`: `ranges`, None for every item. Ranges on other clocks of the same
    /// ask are not told, as its items do not depend on them.
    pub(super) fn of(nonce: u64, question: &Question, asked: &LaneAsk, ranges: Option<&[TickSpan]>) -> Self {
        let mut h = Self(blake3::Hasher::new());
        (nonce, asked.lane, ranges).hash(&mut h);
        question.apart.iter().len().hash(&mut h);
        question.apart.iter().for_each(|p| p.hash(&mut h));
        h
    }

    /// The stamp of the items `track` gives, `faults` parts of it found bad before.
    pub(super) fn track(mut self, inner: &Inner, track: &TimelineTrack, faults: u64) -> LaneStamp {
        faults.hash(&mut self);
        track.mark(|run| inner.run_stamp(run), &mut self);
        self.end()
    }

    fn end(self) -> LaneStamp {
        let hash = self.0.finalize();
        LaneStamp(*hash.as_bytes().first_chunk().expect("a hash has 32 bytes"))
    }
}

impl LaneStamp {
    /// A stamp that is never equal to another one: of items whose next read may give others.
    pub(super) fn unlike_any(nonce: u64) -> Self {
        let mut h = Stamping(blake3::Hasher::new());
        ("once", nonce, Session::place()).hash(&mut h);
        h.end()
    }
}

impl Hasher for Stamping {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(&self) -> u64 {
        u64::from_le_bytes(*self.0.finalize().as_bytes().first_chunk().expect("a hash has 32 bytes"))
    }
}
