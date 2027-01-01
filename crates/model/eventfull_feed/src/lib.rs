//! Both ends of a block feed: the tracks of a run, live or recorded, from one program to another as tape blocks.
//!
//! ```text
//! Source -> Sender -> Carrier ... Carrier -> Receiver -> News -> WriteItems
//! ```
//!
//! - A position is an item's number in its track of one run. Nothing depends on how the items are cut into blocks.
//! - Nothing here does I/O or reads a clock: time is an argument, waiting is a poll that wakes its task. A [Timer] is the caller's.
//! - The other side is not trusted: [Receiver] checks each frame before it takes memory for it, and each block before an
//!   item of it is given. A [Fault] ends the feed.

mod answer;
mod bank_out;
mod bank_place;
mod batch;
mod by_time;
mod carrier;
mod cut;
mod error;
mod flags;
mod form;
mod levels;
#[cfg(feature = "fakes")]
mod memory;
mod pump;
mod queue;
mod read;
mod receiver;
mod runs;
mod sender;
mod source;
mod timer;
mod values;
mod write;
mod writer;

pub use answer::{AnswerError, go_on, wanted};
pub use bank_out::{BankMisuse, BankOut, BankPiece};
pub use bank_place::BankPlace;
pub use batch::{EventBatch, EventItems, News, SampleBatch};
pub use by_time::ByTime;
pub use carrier::{Broken, Carrier};
pub use cut::{Cut, CutError, CutLimits, CutPart, Cutter, Look};
pub use error::{Fault, Place, Wrong};
pub use flags::SampleFlags;
pub use form::{FormError, TrackForm, TrackShape};
pub use levels::{
    BankLevels, LevelsBatch, LevelsRun, WantedError, cause_of, cause_of_gap, levels_of, planes_of, planes_of_changes, tape_cause_of,
};
#[cfg(feature = "fakes")]
pub use memory::{LinkOptions, MemoryEnd, MemoryLink};
pub use pump::{Pump, PumpError, PumpResult};
pub use queue::{QueueEnd, queue};
pub use read::{FeedReader, ReadError, ReadItems};
pub use receiver::{Receiver, Taken};
pub use runs::{RunTrack, Runs, RunsError};
pub use sender::{SendError, Sender};
pub use source::{Begin, Source, Supply, SupplyBlock};
pub use timer::{Alarm, Sleeping, Timer, first_of};
pub use values::{FeedSample, SampleValues};
pub use write::{EventRef, WriteItems};
pub use writer::{CarrierHalf, FeedWriter, Misuse, WriteError, halves};
