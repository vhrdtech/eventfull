//! A bank of digital signals that an author writes into a recording.

use std::sync::Arc;

use eventfull_feed::{BankMisuse, BankOut, BankPiece, LevelsBatch};
use eventfull_feed_api::GapCause;
use eventfull_module_kit::Result;
use eventfull_time::Tick;
use ww_tape::TrackNum;
use ww_tape::levels::BankShape;

use crate::feed::{Written, faulty};

/// The bytes of changes that go to the kit at once, at least: each time the level of every signal goes with them.
const PIECE_MIN: usize = 256 << 10;
/// That for a bank of very many signals.
const PIECE_MAX: usize = 8 << 20;
/// What a signal adds to it: about what its level takes.
const SIGNAL_SIZE: usize = 16;

/// Whether something new was put into a bank, or why it cannot be.
pub(crate) type Put = core::result::Result<bool, BankMisuse>;

/// What was written for a bank and is not complete.
#[derive(Debug)]
pub(crate) struct Bank {
    track: TrackNum,
    out: BankOut,
    /// The author wrote everything before it
    complete: Option<Tick>,
    piece: usize,
    /// What was left the last time something was taken
    left: usize,
}

impl Bank {
    pub fn new(track: TrackNum, shape: Arc<BankShape>) -> Self {
        let piece = shape.signals().len().saturating_mul(SIGNAL_SIZE).clamp(PIECE_MIN, PIECE_MAX);
        Self {
            track,
            out: BankOut::new(track, shape),
            complete: None,
            piece,
            left: 0,
        }
    }

    /// The bytes that wait in it.
    pub fn size(&self) -> usize {
        self.out.size()
    }

    /// Lets `put` write something of `signal` at `at`, where that is not too late.
    pub fn put(&mut self, signal: u32, at: Tick, put: impl FnOnce(&mut BankOut) -> Put) -> Result<()> {
        let track = self.track.get();
        let earliest = self.complete.max(self.out.last(Some(signal)));
        if let Some(earliest) = earliest.filter(|earliest| at < *earliest) {
            let why = format!(
                "signal {signal} of track {track} changes at tick {}, before tick {}, up to which it was written",
                at.0, earliest.0
            );
            return Err(faulty(&why));
        }
        put(&mut self.out).map(drop).map_err(|misuse| faulty(&format!("track {track}: {misuse}")))
    }

    /// Everything before `until` was written. Whether enough waits to be taken.
    pub fn advance(&mut self, until: Tick) -> bool {
        self.complete = self.complete.max(Some(until));
        // what is not complete is looked at each time: so the more of it there is, the more rarely
        let step = self.left.div_ceil(4).max(self.piece);
        self.size() >= self.left.saturating_add(step)
    }

    /// Takes what is complete, or that nothing changed.
    pub fn take(&mut self) -> Option<Written> {
        let until = self.complete?;
        self.told(|out| out.take(until))
    }

    /// Takes all of it: nothing is written before what there is.
    pub fn take_all(&mut self) -> Option<Written> {
        let complete = self.complete;
        let taken = self.told(|out| out.take_all(complete));
        self.complete = self.complete.max(self.out.known_to());
        taken
    }

    /// No signal is known any more. Whether any was. Only after [`take_all`](Self::take_all).
    pub fn lose(&mut self) -> bool {
        self.out
            .stop(None, GapCause::Damaged)
            .into_iter()
            .flatten()
            .any(|piece| matches!(piece, BankPiece::Gap(_)))
    }

    fn told(&mut self, take: impl FnOnce(&mut BankOut) -> Option<LevelsBatch>) -> Option<Written> {
        let before = self.out.known_to();
        let batch = take(&mut self.out);
        self.left = self.out.size();
        match batch {
            Some(batch) => Some(Written::Levels(Box::new(batch))),
            None => self.out.known_to().filter(|now| Some(*now) != before).map(Written::Mark),
        }
    }
}
