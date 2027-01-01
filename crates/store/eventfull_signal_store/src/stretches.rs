//! Where a series' samples lie in time: [Stretches].

use ww_tape::{ItemNum, SeriesStretch, SeriesTimeline};

/// A grid of samples, whatever their scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grid {
    index: u64,
    tick: i64,
}

/// The ticks of the samples of one stretch: samples in a row on one grid.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ruler {
    pub(crate) first: u64,
    /// One past its last sample
    pub(crate) end: u64,
    stretch: SeriesStretch,
    period: exact_units::Ratio64,
    first_tick: i64,
    last_tick: i64,
    /// The ticks from one sample to the next where that is a whole number
    step: Option<u64>,
}

impl Ruler {
    /// None for a stretch without a sample, or one whose ticks don't fit.
    fn new(stretch: SeriesStretch, period: exact_units::Ratio64) -> Option<Self> {
        let last = stretch.end_item.get().checked_sub(1).filter(|last| *last >= stretch.first_item.get())?;
        let (num, den) = period.parts();
        Some(Self {
            first: stretch.first_item.get(),
            end: stretch.end_item.get(),
            stretch,
            period,
            first_tick: stretch.grid.tick(period, stretch.first_item)?,
            last_tick: stretch.grid.tick(period, ItemNum::new(last))?,
            step: (den == 1).then_some(num),
        })
    }

    /// The tick of sample `item` of the stretch.
    #[inline]
    pub(crate) fn tick(&self, item: u64) -> i64 {
        debug_assert!((self.first..self.end).contains(&item), "a sample of the stretch");
        if let Some(step) = self.step {
            // the last sample's tick fits, so nothing wraps
            return self.first_tick.wrapping_add_unsigned(item.wrapping_sub(self.first).wrapping_mul(step));
        }
        let tick = self.stretch.grid.tick(self.period, ItemNum::new(item));
        tick.expect("between the first and the last sample, whose ticks fit")
    }

    /// Whether its samples lie one period apart from those on `grid`.
    pub(crate) fn is_on(&self, grid: Grid) -> bool {
        self.grid() == grid
    }

    /// The grid its samples lie on.
    pub(crate) fn grid(&self) -> Grid {
        Grid {
            index: self.stretch.grid.grid_index,
            tick: self.stretch.grid.grid_tick,
        }
    }

    /// The first sample at `tick` or later; the stretch's end where none is.
    pub(crate) fn first_from(&self, tick: i64) -> u64 {
        let (mut low, mut high) = (self.first, self.end);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.tick(middle) >= tick {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }
}

/// The ticks of a series' samples: its stretches in order, none empty.
#[derive(Debug, Clone)]
pub(crate) struct Stretches {
    rulers: Vec<Ruler>,
    period: exact_units::Ratio64,
}

impl Stretches {
    /// None where a sample's tick doesn't fit.
    pub(crate) fn new(timeline: &SeriesTimeline) -> Option<Self> {
        let period = timeline.period();
        timeline
            .stretches()
            .iter()
            .map(|s| Ruler::new(*s, period))
            .collect::<Option<_>>()
            .map(|rulers| Self { rulers, period })
    }

    /// Ticks from one sample to the next.
    pub(crate) fn period(&self) -> exact_units::Ratio64 {
        self.period
    }

    /// The stretches that hold samples from `item` on.
    pub(crate) fn from(&self, item: u64) -> &[Ruler] {
        self.rulers.get(self.rulers.partition_point(|r| r.end <= item)..).unwrap_or_default()
    }

    /// The first sample at `tick` or later; one past the last where none is.
    pub(crate) fn first_from(&self, tick: i64) -> u64 {
        let at = self.rulers.partition_point(|r| r.last_tick < tick);
        self.rulers.get(at).map_or_else(|| self.end(), |r| r.first_from(tick))
    }

    /// The last sample held before sample `item`, with its stretch.
    pub(crate) fn before(&self, item: u64) -> Option<(u64, Ruler)> {
        let at = self.rulers.partition_point(|r| r.first < item).checked_sub(1)?;
        let ruler = *self.rulers.get(at)?;
        Some((item.min(ruler.end) - 1, ruler))
    }

    /// The first sample held.
    pub(crate) fn first(&self) -> Option<u64> {
        self.rulers.first().map(|r| r.first)
    }

    /// One past the last sample held.
    pub(crate) fn end(&self) -> u64 {
        self.rulers.last().map_or(0, |r| r.end)
    }

    /// The tick of the last sample.
    pub(crate) fn last_tick(&self) -> Option<i64> {
        self.rulers.last().map(|r| r.last_tick)
    }
}
