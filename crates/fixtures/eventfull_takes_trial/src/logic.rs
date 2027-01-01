//! The digital signals of a take: pieces of a file that the reader writes into a bank.
//!
//! The number of such a piece is that of a signal, and its time follows it as eight bytes. A change has the level behind that:
//! the planes `value` and `other`, eight bytes each.

use std::collections::BTreeMap;

use eventfull_reader_module::api::FoundTrackOwned;
use eventfull_reader_module::signal::{Alphabet, GapCause, Levels};
use eventfull_reader_module::tables::Place;
use eventfull_reader_module::{Recording, Result as ReadResult, unfit};
use eventfull_time::Tick;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, ScopeDefOwned, SignalDefOwned, SignalLevels, SignalNameOwned};
use ww_tape::{ItemsOwned, TrackKindOwned, TrackNum};

use crate::takes::track;

/// The track of the digital signals.
pub const BITS: TrackNum = TrackNum::new(3);

/// The name of each signal, its wires and their levels.
const SIGNALS: [(&str, u32, Alphabet); 4] = [
    ("clock", 1, Alphabet::Two),
    ("data", 8, Alphabet::Two),
    ("address", 64, Alphabet::Two),
    ("bus", 4, Alphabet::Four),
];

/// The track of the digital signals of a take. Nobody knows how many changes it has before all of them are read.
#[must_use]
pub fn bank() -> FoundTrackOwned {
    let signal = |(_, width, alphabet): (&str, u32, Alphabet)| SignalDefOwned {
        width: UNib32(width),
        levels: if alphabet == Alphabet::Two {
            SignalLevels::Two
        } else {
            SignalLevels::Four
        },
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let name = |(signal, (name, ..)): (u32, (&str, u32, Alphabet))| SignalNameOwned {
        signal: UNib32(signal),
        scope: UNib32(1),
        name: name.to_owned(),
        range: None,
    };
    let signals = LevelsDefOwned {
        signals: SIGNALS.into_iter().map(signal).collect(),
        scopes: vec![ScopeDefOwned { parent: UNib32(0), name: "take".to_owned(), kind: String::new() }],
        names: (0..).zip(SIGNALS).map(name).collect(),
        value_names: vec![],
        early: 0,
    };
    let def = track(BITS, "Signals", ItemsOwned::RawBytes, TrackKindOwned::Levels(signals));
    FoundTrackOwned { def, amount: None }
}

/// Writes the signals of a take, and knows what may follow: a damaged file may say anything.
#[derive(Debug, Default)]
pub(crate) struct Logic {
    /// Where the last piece of each signal was
    last: BTreeMap<u32, Tick>,
    /// Nothing may come before it
    complete: Option<Tick>,
}

impl Logic {
    /// The bytes behind the number of a piece of signals.
    pub fn len(letter: u8) -> u64 {
        match letter {
            b'C' => 24,
            b'X' | b'A' => 8,
            _ => 0,
        }
    }

    /// Writes a piece of which `bytes` are behind the number.
    pub async fn write(&mut self, out: &mut Recording<'_>, letter: u8, signal: u32, bytes: &[u8]) -> ReadResult<()> {
        let eight = |at: usize| bytes.get(at..).and_then(|rest| rest.first_chunk().copied()).unwrap_or_default();
        let at = Tick(i64::from_le_bytes(eight(0)));
        match letter {
            b'C' => {
                let (value, other) = ([u64::from_le_bytes(eight(8))], [u64::from_le_bytes(eight(16))]);
                let level = Levels { value: &value, other: Some(&other), strength: None };
                self.check(signal, at, Some(level))?;
                out.change(BITS, signal, at, level).await
            }
            b'X' => {
                self.check(signal, at, None)?;
                out.lose(BITS, signal, at, GapCause::Damaged).await
            }
            b'A' => {
                self.complete = self.complete.max(Some(at));
                out.advance(BITS, at).await
            }
            _ => {
                // the signals are known up to the last thing that any of them did
                let end = self.last.values().max().and_then(|last| last.0.checked_add(1)).map(Tick);
                self.complete = self.complete.max(end);
                out.gap(BITS, signal.into()).await
            }
        }
    }

    /// Whether `signal` may be at `level` from `at` on. The kit takes anything else for a mistake of the author.
    fn check(&mut self, signal: u32, at: Tick, level: Option<Levels<'_>>) -> ReadResult<()> {
        let of = usize::try_from(signal).ok().and_then(|signal| SIGNALS.get(signal));
        let fits = of.is_some_and(|(_, width, alphabet)| level.is_none_or(|level| level.are_valid(*width, *alphabet)));
        let last = self.last.get(&signal).copied();
        if !fits || at.0 == i64::MAX || Some(at) < self.complete || Some(at) < last {
            return Err(unfit(Place::All, format!("The signals are damaged at tick {}.", at.0)));
        }
        self.last.insert(signal, at);
        Ok(())
    }
}
