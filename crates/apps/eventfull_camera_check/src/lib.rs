//! Checks of a camera input backend over `eventfull_camera_in`'s contract, with any backend: what it lists and offers
//! as text ([show]), a camera and a control chosen by their names ([choose]), and a stream [measured](measure()): its
//! rate, jitter and delay, and every frame lost, dropped, refused or marked. No picture is kept.

pub mod choose;
mod fit;
mod measure;
pub mod show;

pub use fit::{Fit, FloatNanos};
pub use measure::{Measured, Report, measure};
