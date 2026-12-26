//! The author's kit for chart modules of eventfull (DATA-13).
//!
//! An author writes a [Chart]: what it is, and the picture as one async function. It takes rows from its [Desk], writes
//! marks on scales on a [Sheet], and gives the [Sent] of it. It says what the marks mean, and the app draws them: with its
//! own axes, fonts and colours. [Module] serves the contract with such charts, inside an app or in a program of its own.
//! It checks every drawing as an app does before it sends one. The app stops a work by dropping it, so there is nothing
//! to ask for.
//!
//! Points whose click selects their row:
//!
//! ```
//! use eventfull_chart_module::api::{ChartInfoOwned, ChartKind, ClickOwned, MarkOwned, RequestOwned, Role};
//! use eventfull_chart_module::tables::{InputInfoOwned, KindNeeded, RoleNeeded};
//! use eventfull_chart_module::{Chart, Desk, Module, Result, Sent, Sheet, Work, axis, is_place, layer, need, or_gap, pane, series, xy};
//!
//! struct Points;
//!
//! impl Chart for Points {
//!     fn info(&self) -> ChartInfoOwned {
//!         ChartInfoOwned {
//!             id: "points".into(),
//!             label: "Points".into(),
//!             about: "Each row as a point.".into(),
//!             menu: "Basic".into(),
//!             settings: vec![],
//!             kind: ChartKind::Tile,
//!             inputs: vec![InputInfoOwned {
//!                 label: "Curve".into(),
//!                 tables_min: 1,
//!                 tables_max: 1,
//!                 needs: vec![
//!                     need("Across", KindNeeded::Number, RoleNeeded::Independent),
//!                     need("Up", KindNeeded::Number, RoleNeeded::Measured),
//!                 ],
//!             }],
//!             tracks_max: 0,
//!             properties_max: 0,
//!         }
//!     }
//!     fn draw(&self, request: RequestOwned, mut desk: Desk) -> Work<Result<Sent>> {
//!         Box::pin(async move {
//!             let rows = desk.numbers(1_000_000).await?.remove(0);
//!             let mut sheet = Sheet::default();
//!             // a point without a place across is no point
//!             let there = || (0_u32..).zip(rows[0].iter().zip(&rows[1])).filter(|(_, (x, _))| is_place(**x));
//!             let x = sheet.numbers(there().map(|(_, (x, _))| *x));
//!             let y = sheet.numbers(there().map(|(_, (_, y))| or_gap(*y)));
//!             let mut points = layer("", MarkOwned::Points(series(x, y)), Role::Series(0));
//!             points.click = Some(ClickOwned::Select { table: 0, rows: sheet.whole(there().map(|(row, _)| row)) });
//!             let of = |at: usize| request.tables[0].columns[at].column.clone();
//!             let plane = xy(axis(&of(0).name, &of(0).unit), axis(&of(1).name, &of(1).unit));
//!             Ok(sheet.chart(vec![pane(plane, vec![points])], &[]))
//!         })
//!     }
//! }
//!
//! let module = Module::new("org.example.points", "Points", "1.0.0", "MIT").chart(Points);
//! assert_eq!(module.charts().charts[0].id, "points");
//! ```
#![forbid(unsafe_code)]

mod chart;
mod job;
mod module;
mod parts;
mod sheet;

/// The contract's types.
pub use eventfull_chart_api as api;
/// Those of what a module says about itself.
pub use eventfull_module_api as module_api;
/// Those of tables, their cells and what a chart needs of them.
pub use eventfull_table_api as tables;

pub use chart::{Chart, need};
pub use eventfull_module_kit::{Group, JOBS_MAX, Refused, Result, Work, failed, read as settings, share, too_large, unfit, value};
pub use module::Module;
pub use parts::{axis, choice, even, is_place, layer, names_axis, number, or_gap, own, pane, series, xy};
pub use sheet::{Sent, Sheet};

/// The desk of a chart being drawn: rows come in.
pub type Desk = eventfull_module_kit::Desk;
