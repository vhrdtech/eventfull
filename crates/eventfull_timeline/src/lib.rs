//! The egui painters of eventfull's timeline: the ruler, event and series lanes, the debug overlay, text cuts and
//! the [theme], and the [window]'s chrome over an arrangement with time across or down. The assembled widget over the
//! store is not built yet.

pub mod cut;
pub mod events;
mod frame;
pub mod overlay;
pub mod ruler;
pub mod series;
pub mod surface;
pub mod theme;
pub mod widget;
pub mod window;
