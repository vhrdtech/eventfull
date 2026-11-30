//! The window of eventfull's scenarios: the "Scenarios" page of `eventfull_gallery`'s frame.
//!
//! Linking this crate registers the page and, through `eventfull_scenarios`, every scenario. The page runs the chosen
//! scenario on an `eventfull_scenario::Worker`, step by step or all at once, lists each step's time and checks, and
//! shows the scenario's store in the timeline widget as the steps change it. [start_with] picks the scenario the page
//! opens on, before the gallery makes it.

mod page;

pub use page::{PAGE, Start, start_with};
