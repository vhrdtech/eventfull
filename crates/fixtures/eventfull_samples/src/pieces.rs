//! A track of overlapping spans, a piece of a screen each (TL-199): pieces that come and go, dozens at once.
//!
//! Each item is one stretch of a piece, its payload the piece's name ([key_of]). A lane packs the items into rows, or
//! with a keyed decoder gives each piece its own row.

use eventfull_datagen::spans_keyed;
use eventfull_time::Tick;

use crate::{EventsRun, Item, SampleError, events_run, ns_clock};

/// The pieces of the sample: about 17 last at any moment.
pub const PIECES: u32 = 24;
/// The track's label.
pub const LABEL: &str = "layout.piece";

/// The `n` items of the sample from `seed`, in start order.
pub fn items(n: usize, seed: u64) -> Vec<Item> {
    let k = spans_keyed(n, seed, PIECES);
    let ends = k.work.ends.unwrap_or_default();
    k.work
        .starts
        .iter()
        .zip(ends)
        .zip(k.keys)
        .map(|((&s, e), key)| Item {
            start: Tick(s),
            end: Tick(e),
            flags: 0,
            payload: format!("piece {key:02}").into_bytes(),
        })
        .collect()
}

/// A finished run of [LABEL] holding [items] on the 1 ns clock.
///
/// # Errors
///
/// The store refused the run.
pub fn run(n: usize, seed: u64) -> Result<EventsRun, SampleError> {
    events_run(ns_clock()?, LABEL, items(n, seed))
}

/// The piece an item of the sample names: its payload as text; None for bytes that are not.
pub fn key_of(payload: &[u8]) -> Option<&str> {
    core::str::from_utf8(payload).ok()
}
