//! A lane's value axis as a person set it: its scale, what its range follows, whether zero stays in the middle.

use super::range::{AutoRange, RangeRule};
use super::row_ranges::RowRanges;
use super::scale::{Extents, ValueAxis, ValueScale};
use super::{SeriesLane, SeriesTrack};

/// A lane's value axis as a person set it from its head: how values are spaced, and the data its range was fitted to.
///
/// Lanes that share a scale share one state. Fitting keeps the data, not a range, so the toggle between linear and
/// log keeps the fit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueAxisState {
    /// How values are spaced.
    pub scale: ValueScale,
    /// The data in the window the range was last fitted to (autoscale); None follows the whole track, or the window as
    /// [Self::auto] says.
    pub fitted: Option<Extents>,
    /// Whether the range follows the samples the window shows (TL-308); data in [Self::fitted] stands for them.
    pub auto: AutoRange,
    /// Zero stays in the middle, so negative and positive values take the same scale and room (TL-308). Bounds a person
    /// gave ([RangeRule::Bounds]) stay as given.
    pub symmetric: bool,
}

impl ValueAxisState {
    /// The axis a lane of `track` draws on.
    pub fn axis(&self, track: &SeriesTrack) -> ValueAxis {
        match &self.fitted {
            Some(e) if e.whole().is_some() => self.axis_around(e),
            _ if matches!(track.rule(), RangeRule::Bounds(_)) => track.axis(self.scale),
            _ => self.balanced(track.axis(self.scale)),
        }
    }

    /// The axis around `data`: tight or round as [Self::auto] says.
    pub(super) fn axis_around(&self, data: &Extents) -> ValueAxis {
        self.balanced(match self.auto {
            AutoRange::MinMax => data.tight_axis(self.scale),
            _ => data.axis(self.scale),
        })
    }

    /// The ranges of a lane's rows where each is centred on its own channel ([RowRanges::of]): `rows` what each shows,
    /// `shared` the axis over all of them. None where the rows share it: on a log axis, whose bounds are decades, and
    /// with zero in the middle too.
    pub(super) fn row_ranges(&self, rows: &[Option<(f64, f64)>], shared: ValueAxis) -> Option<RowRanges> {
        let own = rows.len() > 1 && self.auto.follows() && !self.symmetric && shared.scale() == ValueScale::Linear;
        own.then(|| RowRanges::of(rows, self.auto, shared.range)).flatten()
    }

    /// `axis`, zero in its middle where [Self::symmetric].
    pub(super) fn balanced(&self, axis: ValueAxis) -> ValueAxis {
        if self.symmetric { axis.mirrored() } else { axis }
    }

    /// Switches between linear and log.
    pub fn toggle(&mut self) {
        self.scale = self.scale.toggled();
    }

    /// Fits the range to the data `lane` drew: its window. A window without data follows the whole track again.
    pub fn autoscale(&mut self, lane: &SeriesLane) {
        self.fitted = lane.seen.whole().is_some().then(|| lane.seen.clone());
    }

    /// Follows the whole track's data again.
    pub fn whole_track(&mut self) {
        self.fitted = None;
    }

    /// The state in words: "linear", "log · fitted".
    pub fn text(&self) -> String {
        let mut text = self.scale.name().to_owned();
        if self.auto.follows() {
            text += " \u{b7} ";
            text += self.auto.name();
        } else if self.fitted.is_some() {
            text += " \u{b7} fitted";
        }
        if self.symmetric {
            text += " \u{b7} symmetric";
        }
        text
    }
}
