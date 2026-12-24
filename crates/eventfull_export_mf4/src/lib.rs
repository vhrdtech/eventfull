//! MDF 4 as a format of [eventfull_export_module], to run as a module of its own (CORE-233).
//!
//! The blocks are those of ASAM MDF 4.1, the bus events those of its associated standard for bus logging. How a value
//! stands in the file:
//!
//! - **Not recorded**: the invalidation bit of the channel is set in the record, over a zero. Of a stretch of samples that
//!   is missing, the first and the last frame have such a record; the frames between them have none.
//! - **Zero** is a zero without that bit.
//! - **Empty** is written like one not recorded, and the end of the export tells it.
//!
//! A time is a whole number of ticks from the start of its track, or the number of the frame. Its conversion makes seconds
//! of it. A table's first time column is its time axis where every row has one and none goes back.
//!
//! The frames of a bus stand in up to three groups: data of up to 8 bytes, longer data, and remote frames.

mod blocks;
mod can;
mod clip;
mod group;
mod plan;
mod table;
mod writer;
mod xml;

// the program over this library uses it
use eventfull_export_program as _;

use eventfull_export_module::api::{FilePlanOwned, FormatInfoOwned, Preview, RequestOwned, ShapeKind, TRACKS_MAX, Takes, VerdictOwned};
use eventfull_export_module::settings::{Group as _, OriginSettings};
use eventfull_export_module::{Files, Format, Module, Result, Writer};

use plan::Plan;

/// The version of the module, which its files name.
const VERSION: &str = "1.0.0";

/// The module `tech.vhrd.mf4` with its one format.
pub fn module() -> Module {
    Module::new("tech.vhrd.mf4", "MDF 4", VERSION, "MIT").format(Mf4)
}

/// An ASAM MDF 4 measurement file.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mf4;

impl Format for Mf4 {
    fn info(&self) -> FormatInfoOwned {
        let takes = |shape| Takes { shape, tracks_max: TRACKS_MAX as u16 };
        FormatInfoOwned {
            id: "mf4".to_owned(),
            label: "MDF 4".to_owned(),
            about: "A measurement file for CANape, CANoe and asammdf, with typed channels, units and times.".to_owned(),
            extensions: vec!["mf4".to_owned()],
            media_type: "application/octet-stream".to_owned(),
            takes: vec![takes(ShapeKind::Table), takes(ShapeKind::Samples), takes(ShapeKind::CanFrames)],
            preview: Preview::Rows,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        Ok(VerdictOwned {
            losses: Plan::of(request)?.losses,
            files: vec![FilePlanOwned { suffix: String::new(), extension: "mf4".to_owned() }],
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let plan = Plan::of(&request)?;
        Ok(Box::new(writer::Measurement::begin(plan, files.file(0))?))
    }
}
