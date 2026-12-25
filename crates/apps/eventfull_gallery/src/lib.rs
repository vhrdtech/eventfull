//! A native gallery of eventfull's new UI elements: one page per element variant, live, each under its story, under
//! global switches.
//!
//! The [Gallery] is plain egui: the `eventfull-scenarios` binary runs it in an eframe window, the tests in egui_kittest.
//! A left list holds the pages, a top bar the switches every page honours ([Globals]): light or dark theme,
//! horizontal or vertical time axis, the UI zoom on the display's native scale, the text size, a frame-time readout with a
//! switch to repaint continuously, and the self-performance switch: on, the gallery records its own frames
//! ([eventfull_selfperf]) into a run kept in memory and the Live page shows them as lanes under its data.
//!
//! Pages register themselves with [inventory]: a page is a struct implementing [Page] and one
//! `inventory::submit!` of a [PageEntry] with its [Story] beside it, so adding a page edits no list here. The switches and the
//! chosen page are [Settings], which the binary keeps between runs.
//! The scenarios' page (`eventfull_scenarios_ui`) registers in the same list.

mod frames;
mod gallery;
pub mod pages;
mod registry;

pub use frames::FrameSecs;
pub use gallery::{Gallery, Globals, Orientation, SELF_PERF_BOUND_MIB_MAX, Scale, Settings, TextSize, ThemeChoice};
pub use registry::{FrameReport, Page, PageEntry, PerfRun, Story, entries};
