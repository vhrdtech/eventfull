//! The windows a frame is weighed by before its transform.

use alloc::vec::Vec;

/// A window over a frame, periodic: its coefficients repeat with the frame's length, as a short-time spectrum wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Window {
    /// Every coefficient 1: the narrowest main lobe, sidelobes at -13 dB.
    Rectangular,
    /// `0.5 - 0.5 cos(2 pi i / n)`: sidelobes at -31 dB, falling 18 dB an octave.
    #[default]
    Hann,
    /// Four-term Blackman-Harris: sidelobes under -92 dB, for a wide range of levels in one picture.
    BlackmanHarris,
}

impl Window {
    /// The `n` coefficients, each from libm in f64 cast to f32.
    // spirit-level: allow(exact-units-plain-number) slice length in the window math
    pub fn coefficients(self, n: usize) -> Vec<f32> {
        let phase = |i: usize| 2.0 * core::f64::consts::PI * i as f64 / n as f64;
        (0..n)
            .map(|i| match self {
                Self::Rectangular => 1.0,
                Self::Hann => (0.5 - 0.5 * libm::cos(phase(i))) as f32,
                Self::BlackmanHarris => {
                    let a = phase(i);
                    (0.35875 - 0.48829 * libm::cos(a) + 0.14128 * libm::cos(2.0 * a) - 0.01168 * libm::cos(3.0 * a)) as f32
                }
            })
            .collect()
    }
}
