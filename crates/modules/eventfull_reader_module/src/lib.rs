//! The author's kit for reader modules of eventfull (DATA-10).
//!
//! An author writes a [Reader]: what it reads, whether it knows a file, and the work as one async function. The work asks the
//! app for bytes through its [Desk], says what the file holds, and gives the rows of the parts the person wants. [Module]
//! serves the contract with such readers, inside an app or in a program of its own. It checks both sides against the contract.
//!
//! A reader of files that hold nothing but 16-bit counts after four letters:
//!
//! ```
//! use eventfull_reader_module::{Desk, Module, Reader, Result, Work, api::*, only, tables::*, unfit};
//!
//! struct Counts;
//!
//! impl Reader for Counts {
//!     fn info(&self) -> ReaderInfoOwned {
//!         ReaderInfoOwned {
//!             id: "counts".into(),
//!             label: "Counts".into(),
//!             about: "Reads files of 16-bit counts.".into(),
//!             extensions: vec!["cnt".into()],
//!             signatures: vec![SignatureOwned { at: 0, bytes: b"CNTS".to_vec() }],
//!             settings: vec![],
//!         }
//!     }
//!     fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)> {
//!         file.head.starts_with(b"CNTS").then(|| (Sure::Sure, "The file starts with CNTS.".into()))
//!     }
//!     fn read(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<RestOwned>> {
//!         Box::pin(async move {
//!             if desk.bytes(0, 4).await? != b"CNTS" {
//!                 return Err(unfit(Place::All, "The file does not start with CNTS."));
//!             }
//!             let counts = ColumnOwned {
//!                 name: "counts".into(),
//!                 unit: String::new(),
//!                 role: Role::Measured,
//!                 kind: KindOwned::Number { stored: Stored::U16 },
//!             };
//!             let rows = (desk.size() - 4) / 2;
//!             let shape = PartShapeOwned::Table { columns: vec![counts], rows: Some(rows) };
//!             desk.choose(only(PartOwned { name: "Counts".into(), conditions: vec![], shape })).await;
//!             for from in (0..rows).step_by(100_000) {
//!                 let bytes = desk.bytes(4 + from * 2, (rows - from).min(100_000) * 2).await?;
//!                 let counts = bytes.chunks_exact(2).map(|two| u16::from_le_bytes([two[0], two[1]])).collect();
//!                 desk.give(0, vec![CellsOwned { missing: vec![], values: ValuesOwned::U16(counts) }]).await;
//!             }
//!             Ok(RestOwned::default())
//!         })
//!     }
//! }
//!
//! let module = Module::new("org.example.counts", "Counts", "1.0.0", "MIT").reader(Counts);
//! assert_eq!(module.readers().readers[0].id, "counts");
//! ```
#![forbid(unsafe_code)]

mod ahead;
mod bank;
mod desk;
mod feed;
mod job;
mod module;
mod reader;
mod recording;

/// Those of what a module says about itself.
pub use eventfull_module_api as module_api;
/// The contract's types.
pub use eventfull_reader_api as api;
/// The level of a digital signal, as [`Recording::change`] takes it, and why one is not known.
pub use eventfull_signal as signal;
/// Those of tables, notes and conditions.
pub use eventfull_table_api as tables;

pub use desk::Desk;
pub use eventfull_feed::{EventItems, FeedSample};
pub use eventfull_feed_api::BundleOwned;
pub use eventfull_module_kit::{
    Group, Item, ItemType, JOBS_MAX, Refused, Result, When, Work, failed, items, read as settings, too_large, unfit, value,
};
pub use module::Module;
pub use reader::{Reader, only};
pub use recording::{Recording, definition};
