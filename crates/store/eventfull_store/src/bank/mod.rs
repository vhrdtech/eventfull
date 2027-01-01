//! Banks of digital signals (CORE-284): one track holds the changes of many signals, each of 1 to 65,535 wires of two, four
//! or nine levels, in ww_tape's levels chunks.
//!
//! A chunk holds what every signal is at its start and each change up to its end, with a directory of them by signal. So a
//! read of one signal unpacks no other's. The writer ([BankWriter]) takes the changes of the signals in any order. A tick
//! is known once [BankWriter::advance] passed it. Only then readers in the process see it, and only then a chunk takes it.
//!
//! `eventfull_signal_store` reads a signal of a bank behind `SignalRead`; [BankReader] is what it reads through.

mod force;
mod open;
mod read;
mod writer;

use core::fmt;

use ww_tape::levels::{BankError, LevelsPushError};

pub use open::{BankRun, OpenBank};
pub(crate) use read::Banks;
pub use read::{BankChunk, BankReader, BankReads};
pub use writer::BankWriter;
pub(crate) use writer::{BankTrack, LiveBank, Pieces, Retaken};

/// What a bank keeps of several changes of one signal at one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Instants {
    /// The level the tick ends with. Where that is the level before the tick, the last other level and then that one: a
    /// pulse of no length stays seen.
    #[default]
    Settled,
    /// Each change, in the order given.
    Every,
}

/// Which chain a bank's chunks go to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BankChain {
    /// The project file, with the run's other tracks. It keeps no summaries of a bank: a view of the whole run reads
    /// the directory of each chunk.
    #[default]
    Shared,
    /// A stream file of its own, counted by [RunOptions::own_chains_max](crate::RunOptions::own_chains_max). It has summaries, as
    /// have [Self::Pieces] in files: per signal, what it did over 16, 256 and more chunks. A memory project keeps the bank in its pieces.
    Own,
    /// Pieces that hold nothing else, as [SeriesChain::Pieces](crate::SeriesChain::Pieces): what a keep rule needs
    /// ([Store::set_keep_rule](crate::Store::set_keep_rule)). In a project file they are files in a folder. Once a memory project
    /// moved to a file it is [Self::Shared].
    Pieces,
}

/// How a bank is written ([RunWriter::add_bank_track](crate::RunWriter::add_bank_track)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BankOptions {
    /// Changes after which a chunk is written, 1 to 4 Mi.
    pub chunk_changes: u32,
    /// How old the open changes get before a chunk is written, by the clock of the run's live log
    /// ([RunOptions::live_log](crate::RunOptions::live_log)); a run without one writes chunks by size alone. A chunk in
    /// which nothing changed waits ten times as long. A crash loses the open changes, so this bounds the loss.
    pub chunk_age: core::time::Duration,
    /// What is kept of several changes at one tick.
    pub instants: Instants,
    /// Where the chunks go, and with that whether the bank has summaries.
    pub chain: BankChain,
}

impl Default for BankOptions {
    fn default() -> Self {
        Self {
            chunk_changes: ww_tape::levels::LEVELS_CHANGES_DEFAULT,
            chunk_age: core::time::Duration::from_secs(1),
            instants: Instants::default(),
            chain: BankChain::default(),
        }
    }
}

/// Why a call of a [BankWriter] is refused; nothing of it is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BankRefused {
    /// The definition makes no bank.
    Definition(BankError),
    /// The signal, its ticks or its levels.
    Push(LevelsPushError),
    /// The bank holds so much that no tick was passed for that no chunk could take more.
    OpenFull {
        /// The changes held.
        changes: usize,
    },
    /// One call has more than a chunk holds.
    BatchTooLong {
        /// The changes given.
        changes: usize,
    },
    /// The bank of a run taken again needs [BankWriter::restart] first.
    NeedsStart,
    /// A restart that is not behind what the bank holds.
    RestartBefore {
        /// The tick given.
        at: i64,
        /// The first tick it could be.
        from: i64,
    },
}

impl fmt::Display for BankRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Definition(e) => write!(f, "{e}"),
            Self::Push(e) => write!(f, "{e}"),
            Self::OpenFull { changes } => write!(
                f,
                "the bank holds {changes} changes that no chunk may take yet: call `advance` with the tick before which \
                 every change is in, then push again"
            ),
            Self::BatchTooLong { changes } => write!(f, "{changes} changes in one call are more than a chunk holds: give fewer at once"),
            Self::NeedsStart => {
                f.write_str("a bank of a run taken again takes nothing before `restart` says from which tick on it goes on")
            }
            Self::RestartBefore { at, from } => write!(f, "a restart at tick {at}, where the bank is known up to tick {from}"),
        }
    }
}

#[cfg(test)]
mod tests;
