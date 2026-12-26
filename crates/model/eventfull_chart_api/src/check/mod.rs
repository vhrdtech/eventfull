//! What a drawing must be, checked in two steps: its structure before any memory is taken for it, its numbers as they are there.

mod axis;
mod layer;
mod structure;

#[cfg(feature = "std")]
mod checked;
#[cfg(feature = "std")]
mod fill;
#[cfg(feature = "std")]
mod values;

#[cfg(feature = "std")]
pub use checked::{Checked, Numbers, Tables};
#[cfg(feature = "std")]
pub use fill::{Filler, blocks};
