//! Signal processing for eventfull's producers: an in-place radix-2 [Fft] of [Complex] values, the [Window]s and the
//! windowed short-time power spectrum of one frame ([ShortTime]).
//!
//! Every result has the same bits on every platform: twiddles and windows come from libm in f64, the transform runs
//! in f32 in one fixed order, no SIMD. Moved from Zyablik's audio DSP with its arithmetic unchanged, so a spectrum
//! computed there and here agrees to the bit. no_std with alloc; builds for `wasm32-unknown-unknown`.

#![no_std]

extern crate alloc;

mod fft;
mod spectrum;
mod window;

pub use fft::{Complex, Fft};
pub use spectrum::ShortTime;
pub use window::Window;
