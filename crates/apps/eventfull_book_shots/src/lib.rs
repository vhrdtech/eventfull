//! The ww_tape book's data figures as eventfull screenshots, rendered headless from the tapes ww_tape's examples write.
//!
//! Each [Shot](shots::Shot) is a stack of panels: a ruler over the drive's lanes in one window of its hour. A shot
//! renders on a CPU rasteriser at a fixed size, in the light and the dark theme, from a recording that is a pure
//! function of its settings, so the same commit renders the same bytes. The committed PNG files sit in `shots/`,
//! with `manifest.toml` naming the ww_tape commit they came from; ww_tape's book copies them.

pub mod board;
pub mod drive;
pub mod manifest;
pub mod render;
pub mod rf;
pub mod shots;
