//! Facts about a run: [Entry](eventfull_core::Entry) records of the store's [FACT_TRACK], read in the order written.
//!
//! A fact is a record, not a typed item in force: readers take typed items as a set, which loses their order and
//! merges two facts with the same bytes (two sessions' closes in deterministic mode). Each session that ends writes its
//! facts into every chain it closes, just before the close: an [Abort](eventfull_core::Call::Abort) or a
//! [Recovered](eventfull_core::Call::Recovered), then always [Closed](eventfull_core::Call::Closed). The facts of the
//! session a close ends are those after the [Closed](eventfull_core::Call::Closed) fact before it.
//!
//! The record's tick counts [FACT_CLOCK], nanoseconds of the wall clock: the entry's own wall time.

use eventfull_core::{CallOwned, EntryOwned};
use eventfull_time::{Clock, ClockOrigin};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, BlockWriter, ClockNum, ClockTime, DescribeOwned, TrackNum};

use crate::describe::{clock_to_tape, store_key, store_track};
use crate::error::{Refused, StoreError, push_error};

/// The record track of a run's facts; refused as a track's number.
pub const FACT_TRACK: u32 = u32::MAX - 2;
/// The clock of [FACT_TRACK]: wall nanoseconds, a number no clock of a run takes.
pub const FACT_CLOCK: u32 = u32::MAX - 1;
/// Path of an entry in `eventfull_core`'s bundle.
pub const FACT_PATH: &str = "Entry";
/// Bytes of the block a session's last facts go in: a few small records.
const FACT_BLOCK_BYTES: usize = 4 << 10;

/// The definitions of [FACT_CLOCK] and [FACT_TRACK], which every chain holds.
pub(crate) fn definitions() -> Result<[DescribeOwned; 2], StoreError> {
    let clock = Clock::with_tick_resolution(
        eventfull_time::ClockKey(store_key("facts").get()),
        ClockOrigin::Free,
        eventfull_time::Rate::new(ww_tape::Magnitude::pow10(9)),
        "facts".to_owned(),
    )
    .map_err(StoreError::Clock)?;
    Ok([
        DescribeOwned::Clock(clock_to_tape(FACT_CLOCK, &clock)),
        DescribeOwned::Track(store_track(FACT_TRACK, FACT_CLOCK, "facts", FACT_PATH)),
    ])
}

/// Write `facts` into the chain `out` writes, as one record block; the chain holds the [definitions].
pub(crate) fn write(out: &mut crate::sink::Out<'_>, facts: &[EntryOwned]) -> Result<(), StoreError> {
    if facts.is_empty() {
        return Ok(());
    }
    let mut buf = vec![0u8; FACT_BLOCK_BYTES];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, out.next_id(), &[ClockNum::new(FACT_CLOCK)])?;
    for f in facts {
        let item = f.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        match b.push(TrackNum::new(FACT_TRACK), ClockTime::new(ClockNum::new(FACT_CLOCK), f.wall.0), &[&item]) {
            Ok(()) => {}
            // a session ends with at most a reason and two facts
            Err(ww_tape::PushError::Full) => return Err(StoreError::Refused(Refused::TooMany)),
            Err(e) => return Err(push_error(e)),
        }
    }
    let len = b.finish();
    out.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))
}

/// The facts of `records`, the records of [FACT_TRACK] in the order read; those that don't decode are left out.
pub fn decode(records: &[(i64, Vec<u8>)]) -> Vec<EntryOwned> {
    records.iter().filter_map(|(_, bytes)| EntryOwned::from_ww_bytes_owned(bytes).ok()).collect()
}

/// What a chain's facts say of the session its last close ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastClose {
    /// The reason of the session's [Abort](eventfull_core::Call::Abort), when it was aborted.
    pub abort: Option<String>,
    /// True when a recovery closed the session: its writer had stopped, and open chunks may be lost.
    pub recovered: bool,
}

impl LastClose {
    /// The session the last [Closed](eventfull_core::Call::Closed) fact of `facts` (in chain order) ends; the
    /// default when there is none.
    pub fn of(facts: &[EntryOwned]) -> Self {
        let closes: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| matches!(f.call, CallOwned::Closed(_)))
            .map(|(i, _)| i)
            .collect();
        let Some(&last) = closes.last() else { return Self::default() };
        let first = closes.iter().rev().nth(1).map_or(0, |p| p + 1);
        let session = facts.get(first..last).unwrap_or_default();
        Self {
            abort: session.iter().rev().find_map(|f| match &f.call {
                CallOwned::Abort(a) => Some(a.reason.clone()),
                _ => None,
            }),
            recovered: session.iter().any(|f| matches!(f.call, CallOwned::Recovered(_))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: eventfull_core::RunId = eventfull_core::RunId { record: [1; 16], nonce: 0 };

    fn fact(call: CallOwned) -> EntryOwned {
        EntryOwned {
            wall: eventfull_time::Tick(0),
            actor: eventfull_core::Actor { id: eventfull_core::ActorId(0), session: 0 },
            open: eventfull_core::OpenId(0),
            call,
            inverse: Vec::new(),
        }
    }

    #[test]
    fn the_last_close_is_of_the_session_it_ends() {
        let abort = |r: &str| fact(CallOwned::Abort(eventfull_core::AbortOwned { run: RUN, reason: r.to_owned() }));
        let closed = || fact(CallOwned::Closed(eventfull_core::RunOnly { run: RUN }));
        assert_eq!(LastClose::of(&[]), LastClose::default());
        let aborted = [abort("first"), closed()];
        assert_eq!(LastClose::of(&aborted).abort.as_deref(), Some("first"));
        let clean_after = [abort("first"), closed(), closed()];
        assert_eq!(LastClose::of(&clean_after), LastClose::default(), "the same bytes, two sessions");
        let recovered = [
            abort("first"),
            closed(),
            fact(CallOwned::Recovered(eventfull_core::RunOnly { run: RUN })),
            closed(),
        ];
        assert_eq!(LastClose::of(&recovered), LastClose { abort: None, recovered: true });
        let twice = [abort("a"), closed(), abort("a"), closed()];
        assert_eq!(LastClose::of(&twice).abort.as_deref(), Some("a"));
    }
}
