//! The in-memory event engine the timeline widget runs on today: `Track`, `Timeline`, segmentation, the
//! `TrackSink` dispatcher, `Ty` and `BinaryFormat`. The store rework (P2555) replaces it: `eventfull_core` holds the
//! contract types, and the store and the widget on the store remove this crate.

mod dispatcher;
pub mod event_generator;
pub mod repeating_sequences;
pub mod segmentation;
pub mod time;
pub mod timeline;
pub mod track;
pub mod ty;
mod util;

pub use dispatcher::TrackSink;
pub use postage;
pub use time::{Duration, Instant};
pub use timeline::Timeline;
pub use track::{Track, TrackId};
pub use ty::Ty;
