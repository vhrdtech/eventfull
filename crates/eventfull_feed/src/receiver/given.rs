//! What a feed has defined over all its attaches.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use eventfull_feed_api::{DEFINITIONS_MAX, Limits, Part};
use exact_units::{Bytes, Fixed};
use ww_self::signature::{SIGNATURE_LEN, api_hash};
use ww_tape::{ClockNum, DescribeOwned};

use super::assemble::{size, wide};
use crate::error::Wrong;

/// The most bytes of maps that take the place of another one, for each run of a feed: 16 MiB, as much as all definitions
/// of an attach may have by default. A map of a recording of hours has some KiB, so it can change thousands of times.
///
/// Only the last map between two clocks is held, but each change is work for whoever stores it.
const REPLACED_MAPS_MAX: Bytes<u32> = Fixed::new(16 << 20);

type Hash = [u8; SIGNATURE_LEN];

/// The definitions of one run of a feed. It outlives an attach: a side that breaks the link again and again would else
/// define something new each time.
#[derive(Debug, Default)]
pub(super) struct Given {
    /// The records that came, without maps.
    records: BTreeSet<Hash>,
    /// The last map between two clocks, and its length.
    maps: BTreeMap<(ClockNum, ClockNum), (Hash, usize)>,
    /// The bytes of both.
    bytes: usize,
    /// The bytes of the maps that took the place of another.
    replaced: usize,
}

impl Given {
    /// Forgets what was defined, but not how much was replaced. For the inputs of a module: another source of the same
    /// runs may number their clocks anew.
    pub fn forget_definitions(&mut self) {
        *self = Self { replaced: self.replaced, ..Self::default() };
    }

    /// Counts `definition`, read from `record`. One that came before costs nothing, in whichever attach that was. One that
    /// is refused is not kept, so it is refused in the next attach too.
    ///
    /// `runs` is how many runs define here: each may replace [REPLACED_MAPS_MAX].
    pub fn count(&mut self, definition: &DescribeOwned, record: &[u8], runs: usize, limits: &Limits) -> Result<(), Wrong> {
        let (hash, len) = (api_hash(record), record.len());
        let between = match definition {
            DescribeOwned::Map(map) => Some((map.from, map.to)),
            _ => None,
        };
        let before = between.and_then(|clocks| self.maps.get(&clocks));
        if self.records.contains(&hash) || before.is_some_and(|(held, _)| *held == hash) {
            return Ok(());
        }
        let bytes = self.bytes.saturating_sub(before.map_or(0, |(_, len)| *len)).saturating_add(len);
        if bytes > size(limits.definitions) {
            let at_most = limits.definitions.get().into();
            return Err(Wrong::TooMuch { part: Part::Definition, at_most });
        }
        let replaced = self.replaced.saturating_add(if before.is_some() { len } else { 0 });
        let at_most = size(REPLACED_MAPS_MAX).saturating_mul(runs);
        if let Some((from, to)) = between
            && replaced > at_most
        {
            return Err(Wrong::Content(Box::new(MapsReplaced { from, to, at_most })));
        }
        if before.is_none() && self.records.len().saturating_add(self.maps.len()) >= DEFINITIONS_MAX {
            return Err(Wrong::TooMuch { part: Part::Definition, at_most: wide(DEFINITIONS_MAX) });
        }
        (self.bytes, self.replaced) = (bytes, replaced);
        if let Some(clocks) = between {
            self.maps.insert(clocks, (hash, len));
        } else {
            self.records.insert(hash);
        }
        Ok(())
    }
}

/// The maps between clocks changed too often.
#[derive(Debug, PartialEq, Eq)]
struct MapsReplaced {
    from: ClockNum,
    to: ClockNum,
    at_most: usize,
}

impl fmt::Display for MapsReplaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { from, to, at_most } = self;
        write!(
            f,
            "the map from clock {} to clock {} changes again: more than {at_most} bytes of maps took the place of another",
            from.get(),
            to.get()
        )
    }
}

impl Error for MapsReplaced {}
