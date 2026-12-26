//! Arrow IPC files as a format of [eventfull_export_module] (CORE-244).
//!
//! An export is one file in the [Arrow IPC file format]. Its buffers are not compressed and start at multiples of 64 bytes,
//! so a program can map them. Each track of the request is a run; all of them have the same columns, and no record batch
//! holds rows of two runs.
//!
//! | Samples | Events |
//! |---|---|
//! | `run`: the number of the run | `run`: the number of the run |
//! | `frame`: counts from the run's first frame in the file, those not recorded too | `start`, `duration`: from the start of the run |
//! | a column per channel in the stored type | a column per field |
//!
//! Stored numbers stay as they are: the field's metadata has the scale. A frame not recorded has no row, so a gap is a jump
//! of `frame`, and the footer's metadata lists the gaps. The README of the crate lists the metadata.
//!
//! [Arrow IPC file format]: https://arrow.apache.org/docs/format/Columnar.html#ipc-file-format

mod plan;
mod samples;
mod table;
mod times;
mod told;
mod write;

use eventfull_export_module::api::{
    FilePlanOwned, FormatInfoOwned, Place, Preview, RequestOwned, ShapeKind, TRACKS_MAX, Takes, VerdictOwned,
};
use eventfull_export_module::settings::{Group as _, OriginSettings};
use eventfull_export_module::{Files, Format, Result, Writer, unfit};

use plan::Plan;
use write::Open;

/// The most gaps the footer's metadata lists. The rows show every gap.
pub const GAPS_MAX: usize = 1 << 16;
/// The most rows of a record batch.
pub const BATCH_ROWS_MAX: usize = 1 << 16;
/// The bytes a record batch may hold before it is written; the row that passes it is the last one.
pub const BATCH_BYTES_MAX: usize = 8 << 20;
/// The fact whose text names the run a track is of. A host that writes several runs gives each track one.
pub const RUN_FACT: &str = "Run";

const _: () = assert!(TRACKS_MAX <= u16::MAX as usize, "a run's number is a u16");

/// The extension of the files.
const EXTENSION: &str = "arrow";

/// An Arrow IPC file.
#[derive(Debug, Clone, Copy, Default)]
pub struct Arrow;

impl Format for Arrow {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "arrow".to_owned(),
            label: "Arrow".to_owned(),
            about: "Samples as recorded, or events with typed columns, for Polars, pandas and DuckDB; runs and gaps are told.".to_owned(),
            extensions: vec![EXTENSION.to_owned(), "feather".to_owned()],
            media_type: "application/vnd.apache.arrow.file".to_owned(),
            takes: [ShapeKind::Samples, ShapeKind::Table]
                .map(|shape| Takes { shape, tracks_max: TRACKS_MAX as u16 })
                .to_vec(),
            preview: Preview::Arrays,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let plan = Plan::of(request)?;
        Ok(VerdictOwned {
            losses: plan.losses(),
            files: vec![FilePlanOwned { suffix: String::new(), extension: EXTENSION.to_owned() }],
            about: plan.about(),
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        Ok(Box::new(Open::new(Plan::of(&request)?, files.file(0))?))
    }
}

/// Why track `n` cannot stand in one file with the first one.
fn unlike(n: u16, what: &str) -> eventfull_export_module::api::ExportErrorOwned {
    let reason = format!("This run has {what} than the first one, and a file has one set of columns. Export the runs one by one.");
    unfit(Place::Track(n), reason)
}
