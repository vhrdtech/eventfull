//! The author's kit for step modules of eventfull (DATA-9).
//!
//! An author writes a [Step]: what it is, which tables would come out, and the work as one async function. The work talks to
//! the app through its [Desk]. [Module] serves the contract with such steps, inside an app or in a program of its own, and
//! checks both sides against the contract. The app stops a work by dropping it, so there is nothing to ask for.
//!
//! A step that takes the least count away from each count:
//!
//! ```
//! use eventfull_step_module::{Desk, Module, Result, Step, Work, api::*, column, need, unfit, tables::*};
//!
//! struct Floor;
//!
//! const COUNTS: ColumnAt = ColumnAt { table: 0, column: 0 };
//!
//! impl Step for Floor {
//!     fn info(&self) -> StepInfoOwned {
//!         StepInfoOwned {
//!             id: "floor".into(),
//!             label: "Take the floor away".into(),
//!             about: "Takes the least count away. A single dip pulls the whole curve up.".into(),
//!             menu: "Baseline".into(),
//!             settings: vec![],
//!             inputs: vec![InputInfoOwned {
//!                 label: "Curve".into(),
//!                 tables_min: 1,
//!                 tables_max: 1,
//!                 needs: vec![need("Counts", RoleNeeded::Measured)],
//!             }],
//!             drawn: vec![],
//!         }
//!     }
//!     fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
//!         let counts = column(request, COUNTS)?.clone();
//!         let result = OutputOwned {
//!             name: "Without floor".into(),
//!             rows: Rows::Of { table: 0 },
//!             columns: vec![OutputColumnOwned { column: counts, relation: Relation::Replaces(COUNTS) }],
//!             conditions: vec![],
//!         };
//!         Ok(PlanOwned { tables: vec![result], notes: vec![] })
//!     }
//!     fn run(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
//!         Box::pin(async move {
//!             let mut counts = desk.numbers(10_000_000).await?.remove(0).remove(0);
//!             let least = counts.iter().copied().fold(f64::INFINITY, f64::min);
//!             if least.is_infinite() {
//!                 return Err(unfit(Place::Column(COUNTS), "The curve has no counts."));
//!             }
//!             counts.iter_mut().for_each(|count| *count -= least);
//!             desk.give(0, vec![CellsOwned::numbers(counts)]).await;
//!             Ok(FindingsOwned::default())
//!         })
//!     }
//! }
//!
//! let module = Module::new("org.example.floor", "Floor", "1.0.0", "MIT").step(Floor);
//! assert_eq!(module.steps().steps[0].id, "floor");
//! ```
#![forbid(unsafe_code)]

mod job;
mod module;
mod pairs;
mod step;

/// Those of what a module says about itself.
pub use eventfull_module_api as module_api;
/// The contract's types.
pub use eventfull_step_api as api;
/// Those of tables, notes and bands.
pub use eventfull_table_api as tables;

pub use eventfull_module_kit::{Group, JOBS_MAX, Refused, Result, Work, failed, read as settings, share, too_large, unfit, value};
pub use module::Module;
pub use pairs::band_pairs;
pub use step::{Step, column, need};

/// The desk of a running step: rows come in, rows go out.
pub type Desk = eventfull_module_kit::Desk<eventfull_table_api::BlockOwned>;
