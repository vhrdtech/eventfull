//! What a histogram is counted with: the window, the step between windows, the field and its bins, the span of the
//! input.

use eventfull_rate::Windows;
use eventfull_time::TickSpan;
use exact_units::{Magnitude, Nanos, Ratio64};
use shrink_wrap::prelude::*;

/// Bins a histogram has at most: the cells of one of its grid's time steps.
pub const BINS_MAX: u32 = 1 << 16;

/// Counts the counter holds at most: a window's buckets times the bins.
pub const COUNTS_HELD_MAX: u64 = 1 << 24;

/// Bins a tile of the result's grid holds unless the settings say otherwise.
pub const TILE_BINS_DEFAULT: u32 = 256;

/// The settings of one histogram result: a rerun with other settings is another run.
///
/// Window `k` spans `[k * step, k * step + window)` ticks of the input's clock, from its tick 0, as a rate's. Its time
/// step of the grid holds, per bin, the number of items starting in it whose field falls in the bin. Bin `j` holds the
/// values from `origin + j * width` up to the next bin's, in units of `scale`.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Settings<'i> {
    /// The width of a window.
    pub window: Nanos<u64>,
    /// From a window's start to the next one's: the period of the result's grid.
    pub step: Nanos<u64>,
    /// The field's path from the item's type, its names joined by dots, as a filter's: `frame.id.Standard`, `peak`.
    /// It names the grid's axis: at most [AXIS_NAME_LEN_MAX](ww_tape::grid::AXIS_NAME_LEN_MAX) bytes.
    pub field: &'i str,
    /// The first bin's low edge, in units of `scale`.
    pub origin: i64,
    /// The width of a bin, in units of `scale`: 1 and up.
    pub width: u64,
    /// The bins: 1 to [BINS_MAX].
    pub bins: u32,
    /// What a unit of `origin` and `width` is worth in the field's value: 1 for whole numbers, 10^-2 for bins of
    /// hundredths.
    pub scale: Magnitude,
    /// Bins a tile of the result's grid holds: what a zoomed-out read summarises together. 1 and up; past the bins,
    /// the bins.
    pub tile_bins: u32,
    /// The stretch of the input counted, on its clock: the windows that overlap it, items outside it not counted. None:
    /// from the first window holding the input's first item to the last holding its last.
    pub span: Option<TickSpan>,
    /// Which of several histogram results of one input this is: 0 the first, any other number a grid track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)).
    pub instance: u32,
    /// The result track's label, its lane's title: "Frames per ID". None: the input's label, the field and
    /// "histogram".
    pub label: Option<&'i str>,
    /// Whether the result's heat-map lane draws the lowest bin on top, as a list of identifiers reads, rather than at
    /// the bottom, as a quantity rises: kept with the run for a host that reopens it. The counts are the same either
    /// way. A record without it draws rising.
    #[default = false]
    pub low_end_on_top: bool,
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The window or the step is out of its range on the input's clock.
    Windows(eventfull_rate::SettingsError),
    /// The field's path is empty, has an empty name, more than
    /// [PATH_SEGMENTS_MAX](eventfull_field::PATH_SEGMENTS_MAX) names or more than
    /// [AXIS_NAME_LEN_MAX](ww_tape::grid::AXIS_NAME_LEN_MAX) bytes.
    Path,
    /// The bins are 0 or more than [BINS_MAX], a bin's width is 0, a tile holds no bin, or the last bin's high edge is
    /// past 2^63 units.
    Bins,
    /// The counter would hold more than [COUNTS_HELD_MAX] counts: a window's buckets times the bins.
    Held,
    /// The span is empty.
    Span,
    /// The label is empty or more than [LABEL_LEN_MAX](eventfull_follow::LABEL_LEN_MAX) bytes.
    Label,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Windows(e) => write!(f, "{e}"),
            Self::Path => f.write_str("the field's path: empty, an empty name, more than 16 names or more than 64 bytes"),
            Self::Bins => f.write_str("the bins: none, more than 2^16, of no width, no bin a tile, or past 2^63 units"),
            Self::Held => f.write_str("a window's buckets times the bins are more than 2^24 counts"),
            Self::Span => f.write_str("the span is empty"),
            Self::Label => f.write_str("the label: empty or more than 64 bytes"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl SettingsOwned {
    /// Every item by `field` in `bins` bins of whole numbers from `origin`, `width` wide, in windows of `window` a
    /// `step` apart, over the whole input.
    pub fn of(field: &str, (origin, width, bins): (i64, u64, u32), (window, step): (Nanos<u64>, Nanos<u64>)) -> Self {
        Self {
            window,
            step,
            field: field.to_owned(),
            origin,
            width,
            bins,
            scale: Magnitude::ONE,
            tile_bins: TILE_BINS_DEFAULT,
            span: None,
            instance: 0,
            label: None,
            low_end_on_top: false,
        }
    }

    /// Refused when a field is out of its range; the window and the step are checked against a clock by
    /// [Self::windows].
    pub fn check(&self) -> Result<(), SettingsError> {
        if !eventfull_field::path_in_range(&self.field) || self.field.len() > ww_tape::grid::AXIS_NAME_LEN_MAX {
            return Err(SettingsError::Path);
        }
        let high = i64::try_from(self.width)
            .ok()
            .and_then(|w| w.checked_mul(i64::from(self.bins)))
            .and_then(|span| self.origin.checked_add(span));
        if self.bins == 0 || self.bins > BINS_MAX || self.width == 0 || self.tile_bins == 0 || high.is_none() {
            return Err(SettingsError::Bins);
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        if self.label.as_deref().is_some_and(|l| !eventfull_follow::label_in_range(l)) {
            return Err(SettingsError::Label);
        }
        Ok(())
    }

    /// The window and the step on a clock of `ticks_per_second`; refused as a rate's, or when the counter would hold
    /// more than [COUNTS_HELD_MAX] counts.
    pub fn windows(&self, ticks_per_second: Ratio64) -> Result<Windows, SettingsError> {
        let windows = Windows::new(self.window, self.step, ticks_per_second).map_err(SettingsError::Windows)?;
        if windows.buckets().saturating_mul(u64::from(self.bins)) > COUNTS_HELD_MAX {
            return Err(SettingsError::Held);
        }
        Ok(windows)
    }

    /// The bin value `v` of the field falls in; None for one outside the bins, or NaN.
    pub fn bin_of(&self, v: f64) -> Option<u32> {
        #[expect(clippy::cast_precision_loss, reason = "bin edges as the field's values, a double")]
        let (origin, width) = (self.origin as f64, self.width as f64);
        let at = ((v / self.scale.to_f64() - origin) / width).floor();
        // NaN is not in the range
        if !(0.0..f64::from(self.bins)).contains(&at) {
            return None;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole number under the bins")]
        Some(at as u32)
    }
}
