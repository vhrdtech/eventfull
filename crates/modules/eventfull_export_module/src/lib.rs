//! The author's kit for export modules of eventfull (CORE-230).
//!
//! An author writes a [Format], which says what it is and what it cannot keep, and a [Writer], which turns blocks into
//! bytes. [Module] serves the contract with them, inside an app or in a program of its own. It takes care of:
//!
//! - **Requests and blocks** are checked against the contract first. A writer gets only blocks of the shape its request
//!   named, in order, with lists of matching lengths and valid text.
//! - **Files** are [OutFile]s to write and seek in. The kit hands their bytes out in steps of the size the contract
//!   allows. A format opens no file and knows no path.
//! - **Recorded samples** of a format whose files are as large as the recording come as they were stored, not as columns in
//!   calls: it is a [BlockFormat], one async function over a [BlockJob]. The kit cuts the span, places the runs and says what
//!   is missing. The same format reads the store itself inside an app, and a feed in a program of its own.
//! - **Settings** many formats share are ready in [settings].
//!
//! A format with one line per change of a digital signal:
//!
//! ```
//! use eventfull_export_module::{End, Files, Format, Module, OutFile, Result, Writer, api::*, failed};
//! use std::io::Write;
//!
//! struct Ticks;
//!
//! impl Format for Ticks {
//!     fn info(&self) -> FormatInfoOwned {
//!         FormatInfoOwned {
//!             id: "ticks".into(),
//!             label: "Ticks of changes".into(),
//!             about: "One line per change of a signal, with its tick.".into(),
//!             extensions: vec!["txt".into()],
//!             media_type: "text/plain".into(),
//!             takes: vec![Takes { shape: ShapeKind::Levels, tracks_max: 1 }],
//!             preview: Preview::Text,
//!             settings: vec![],
//!         }
//!     }
//!     fn check(&self, _request: &RequestOwned) -> Result<VerdictOwned> {
//!         let file = FilePlanOwned { suffix: String::new(), extension: "txt".into() };
//!         Ok(VerdictOwned { losses: vec![], files: vec![file], about: vec![] })
//!     }
//!     fn begin(&self, _request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
//!         Ok(Box::new(Lines(files.file(0))))
//!     }
//! }
//!
//! struct Lines(OutFile);
//!
//! impl Writer for Lines {
//!     fn block(&mut self, block: BlockOwned) -> Result<()> {
//!         if let DataOwned::Levels(changes) = block.data {
//!             for tick in changes.ticks {
//!                 writeln!(self.0, "{tick}").map_err(failed)?;
//!             }
//!         }
//!         Ok(())
//!     }
//!     fn end(&mut self) -> Result<End> {
//!         Ok(End::Done { losses: vec![] })
//!     }
//! }
//!
//! let module = Module::new("tech.vhrd.ticks", "Ticks of changes", "1.0.0", "MIT").format(Ticks);
//! assert_eq!(module.formats().formats[0].id, "ticks");
//! ```

mod block;
mod cell;
mod files;
mod format;
pub mod losses;
mod module;
mod recorded;
mod request;
pub mod settings;
pub mod text;
mod times;

/// The contract's types, and those of what a module says about itself.
pub use eventfull_export_api as api;
/// What recorded samples come as.
pub use eventfull_feed as feed;
pub use eventfull_module_api as module_api;

pub use cell::Cell;
pub use eventfull_module_kit::JOBS_MAX;
pub use files::{Files, OutFile, WAITING_MAX};
pub use format::{End, Format, Result, Writer, bad_block, failed, too_large, unfit};
pub use module::Module;
pub use recorded::{BlockFormat, BlockJob, BlockWriting, InputItems, Items, NoFeed, ReadFault, Stretch, items};
pub use times::Times;
