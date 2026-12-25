//! What a spectrogram is computed with: FFT size, window, overlap, the time step and the tiles of its bins.

use eventfull_time::TickSpan;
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

/// How a spectrogram's cells hold their power, as a run's settings record it: another precision is another run.
///
/// A level form holds `10·log10` of the power as an i16 in steps of its own, rounded to the nearest step, so a cell
/// is off its power's level by at most half a step. A level below the i16's range, zero power and NaN take its
/// lowest value; one above it its highest.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Precision {
    /// f32 linear power, as the engine computes it: about 3.5 bytes a cell on noise-like sound.
    Power,
    /// Levels in steps of 0.01 dB, -327.68 to 327.67 dB: about 1.7 bytes a cell on noise-like sound.
    CentiDecibels,
    /// Levels in steps of 0.1 dB, -3276.8 to 3276.7 dB: about 1.3 bytes a cell on noise-like sound. The default.
    DeciDecibels,
    /// Levels in steps of 1 dB: about 0.9 bytes a cell on noise-like sound.
    Decibels,
}

impl Precision {
    /// The precision [Settings::stft] and [Settings::averaged] take: levels in steps of 0.1 dB, at most 0.05 dB off,
    /// under a colour step of a heat map spanning 24 dB or more.
    pub const DEFAULT: Self = Self::DeciDecibels;

    /// The decimal exponent of a level form's step in dB: -2 for 0.01 dB; None for [Self::Power] and one of a newer
    /// revision.
    pub fn step_exponent(self) -> Option<i8> {
        match self {
            Self::CentiDecibels => Some(-2),
            Self::DeciDecibels => Some(-1),
            Self::Decibels => Some(0),
            Self::Power | Self::Unknown(_) => None,
        }
    }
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
    /// How the cells hold their power. A record without it is of [Precision::Power].
    #[default = Precision::Power]
    pub precision: Precision,
    /// The grid keeps space overviews along frequency, each level halving the bins: a lane narrower than the bins
    /// reads fewer cells, for three values a cell on each level, about three times the cells' own bytes. A record
    /// without it keeps them.
    #[default = true]
    pub overviews: bool,
    /// Which of several spectrograms of one input this is: 0 the first, any other number a grid track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)). A record without it is of 0.
    #[default = 0]
    pub instance: u32,
    /// The stretch of the input read, on its clock: only samples whose ticks lie in it. None: all of it. A record
    /// without it read all of it.
    #[default = None]
    pub span: Option<TickSpan>,
}

/// Tiles across an FFT's points in [Settings::stft] and [Settings::averaged].
///
/// Tiles hold `fft / 256` bins, at least one: 256 tiles across a complex input's bins, some 128 across a real input's. A zoomed-out heat map draws a
/// tile's summary as one band; a tile costs some 2 bytes a time step in chunk heads, summaries and index entries.
pub const TILES_ACROSS_DEFAULT: u32 = 256;

/// Most points of an FFT: 2^23.
pub const FFT_MAX: u32 = 1 << 23;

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
    /// A precision this build doesn't know.
    Precision,
    /// The span is empty.
    Span,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Fft => "the FFT is a power of two from 2 to 2^23 points",
            Self::Overlap => "frames overlap by less than the FFT",
            Self::Step => "a time step moves on at least one sample",
            Self::TileBins => "a tile holds at least one bin",
            Self::Window => "a window of a newer revision",
            Self::Engine => "an engine of a newer revision",
            Self::Precision => "a precision of a newer revision",
            Self::Span => "the span is empty",
        })
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    /// A short-time Fourier transform: frames of `fft` samples overlapping by `overlap`, one a time step, Hann
    /// windowed, [TILES_ACROSS_DEFAULT] tiles across, channel 0, the exact engine, levels at [Precision::DEFAULT],
    /// no space overviews, all of the input.
    pub fn stft(fft: u32, overlap: u32) -> Self {
        Self {
            fft,
            window: WindowKind::Hann,
            step: fft.saturating_sub(overlap),
            overlap: 0,
            tile_bins: (fft / TILES_ACROSS_DEFAULT).max(1),
            channel: 0,
            engine: EngineKind::Exact,
            precision: Precision::DEFAULT,
            overviews: false,
            instance: 0,
            span: None,
        }
    }

    /// Welch's average: a time step of `step` samples, each the mean power of the frames of `fft` samples in it,
    /// overlapping by `overlap`; Hann windowed, [TILES_ACROSS_DEFAULT] tiles across, channel 0, the exact engine,
    /// levels at [Precision::DEFAULT], no space overviews, all of the input.
    pub fn averaged(fft: u32, step: u32, overlap: u32) -> Self {
        Self {
            fft,
            window: WindowKind::Hann,
            step,
            overlap,
            tile_bins: (fft / TILES_ACROSS_DEFAULT).max(1),
            channel: 0,
            engine: EngineKind::Exact,
            precision: Precision::DEFAULT,
            overviews: false,
            instance: 0,
            span: None,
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
        if matches!(self.precision, Precision::Unknown(_)) {
            return Err(SettingsError::Precision);
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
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
