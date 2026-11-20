//! The egui painters of eventfull's timeline: the ruler, event and series rows, the debug overlay, text cuts and
//! the [theme]. The assembled widget over the store comes with widget-on-store (P2555#14nov-2105d).

pub mod cut;
pub mod events;
mod frame;
pub mod overlay;
pub mod ruler;
pub mod series;
pub mod theme;
