//! What a spectrogram is computed with: FFT size, window, overlap, the time step and the tiles of its bins.

use shrink_wrap::prelude::*;

/// The window a frame is weighed by, as a run's settings record it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum WindowKind {
    /// Every coefficient 1.
    Rectangular,
    /// Hann: sidelobes at -31 dB.
    Hann,
    /// Four-term Blackman-Harris: sidelobes under -92 dB.
    BlackmanHarris,
}

impl WindowKind {
    /// The window of `eventfull_dsp`; None for one of a newer revision.
    pub fn window(self) -> Option<eventfull_dsp::Window> {
        match self {
            Self::Rectangular => Some(eventfull_dsp::Window::Rectangular),
            Self::Hann => Some(eventfull_dsp::Window::Hann),
            Self::BlackmanHarris => Some(eventfull_dsp::Window::BlackmanHarris),
            Self::Unknown(_) => None,
        }
    }
}

/// The engine computing a spectrogram's time steps, as a run's settings record it: another engine is another run.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum EngineKind {
    /// [crate::ExactEngine]: the same bits on every platform.
    Exact,
    /// [crate::RustFftEngine]: rustfft's transforms, SIMD on x86_64 and aarch64; bits that depend on the CPU.
    RustFft,
}

/// The settings of one spectrogram result: a rerun with other settings is another run.
///
/// Time step `s` of the result reads the input's samples from `s * step` on (counted from the start of their
/// stretch): [Self::frames] frames of `fft` samples, each [Self::hop] after the one before, windowed, transformed and
/// their powers averaged per bin. With `step` under `fft`, one frame a step and the steps overlap by `fft - step`
/// (an STFT, [Self::stft]); with `step` over `fft`, the frames of a step overlap by `overlap` (Welch's average).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Settings {
    /// Points of the FFT, a power of two from 2 to [FFT_MAX]: the bins of a complex input; `fft / 2 + 1` of a real one.
    pub fft: u32,
    /// The window of each frame.
    pub window: WindowKind,
    /// Input samples a time step of the result moves on.
    pub step: u32,
    /// Samples two frames of one time step share, under `fft`; unused with one frame a step.
    pub overlap: u32,
    /// Bins a tile of the grid holds along frequency: the heat map reads a band of tiles.
    pub tile_bins: u32,
    /// The input's channel read, from 0.
    pub channel: u32,
    /// The engine computing the time steps.
    #[default = EngineKind::Exact]
    pub engine: EngineKind,
}

/// Most points of an FFT: 2^20.
pub const FFT_MAX: u32 = 1 << 20;

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// `fft` is not a power of two from 2 to [FFT_MAX].
    Fft,
    /// `overlap` is not under `fft`.
    Overlap,
    /// `step` is 0.
    Step,
    /// `tile_bins` is 0.
    TileBins,
    /// A window this build doesn't know.
    Window,
    /// An engine this build doesn't know.
    Engine,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Fft => "the FFT is a power of two from 2 to 2^20 points",
            Self::Overlap => "frames overlap by less than the FFT",
            Self::Step => "a time step moves on at least one sample",
            Self::TileBins => "a tile holds at least one bin",
            Self::Window => "a window of a newer revision",
            Self::Engine => "an engine of a newer revision",
        })
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    /// A short-time Fourier transform: frames of `fft` samples overlapping by `overlap`, one a time step, Hann
    /// windowed, tiles of 4 bins, channel 0, the exact engine.
    pub fn stft(fft: u32, overlap: u32) -> Self {
        Self {
            fft,
            window: WindowKind::Hann,
            step: fft.saturating_sub(overlap),
            overlap: 0,
            tile_bins: 4,
            channel: 0,
            engine: EngineKind::Exact,
        }
    }

    /// Welch's average: a time step of `step` samples, each the mean power of the frames of `fft` samples in it,
    /// overlapping by `overlap`; Hann windowed, tiles of 4 bins, channel 0, the exact engine.
    pub fn averaged(fft: u32, step: u32, overlap: u32) -> Self {
        Self {
            fft,
            window: WindowKind::Hann,
            step,
            overlap,
            tile_bins: 4,
            channel: 0,
            engine: EngineKind::Exact,
        }
    }

    /// Refused when a field is out of its range.
    pub fn check(&self) -> Result<(), SettingsError> {
        if !(2..=FFT_MAX).contains(&self.fft) || !self.fft.is_power_of_two() {
            return Err(SettingsError::Fft);
        }
        if self.overlap >= self.fft {
            return Err(SettingsError::Overlap);
        }
        if self.step == 0 {
            return Err(SettingsError::Step);
        }
        if self.tile_bins == 0 {
            return Err(SettingsError::TileBins);
        }
        if self.window.window().is_none() {
            return Err(SettingsError::Window);
        }
        if matches!(self.engine, EngineKind::Unknown(_)) {
            return Err(SettingsError::Engine);
        }
        Ok(())
    }

    /// Samples from a frame of a time step to the next: `fft - overlap`.
    pub fn hop(&self) -> u32 {
        self.fft - self.overlap
    }

    /// Frames averaged in one time step: as many as fit in `step` samples, at least one.
    pub fn frames(&self) -> u32 {
        if self.step <= self.fft {
            1
        } else {
            (self.step - self.fft) / self.hop() + 1
        }
    }

    /// Samples one time step reads, from its first frame's first to its last frame's last.
    pub fn span(&self) -> u64 {
        u64::from(self.frames() - 1) * u64::from(self.hop()) + u64::from(self.fft)
    }
}
