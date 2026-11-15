//! The in-memory event engine the timeline widget runs on today: `Track`, segmentation, repeating sequences, the
//! synthetic event generator, `Ty` and `BinaryFormat`. A `Track` is plain data its owner shares as it sees fit;
//! sharing tracks between threads and processes is the store's job (`eventfull_store`). The store rework (P2555)
//! replaces this crate: `eventfull_core` holds the contract types, and the widget on the store removes it.

pub mod event_generator;
pub mod repeating_sequences;
pub mod segmentation;
pub mod time;
pub mod track;
pub mod ty;
mod util;

pub use time::{Duration, Instant};
pub use track::{Track, TrackId};
pub use ty::Ty;
