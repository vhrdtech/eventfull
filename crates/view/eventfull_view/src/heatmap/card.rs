//! What a heat-map lane's card says of the point under the pointer (TL-350): the level there with its cell's time and
//! coordinates, a histogram's count with its bin and window, and zoomed out how many cells the point stands for.

use std::ops::Range;

use eventfull_time::{Clock, Tick, TickSpan};

use super::{HeatmapLane, grid_nearest, holds_counts};
use crate::lane_card::{LaneCard, LaneNumber, LaneRow, LaneTime};
use crate::lane_map::Place;
use crate::series::{DisplayUnit, LaneDigits};
use crate::time_text::duration_on;
use crate::{Orientation, group_digits};

/// Significant digits of how high a cell is, and of a share in percent.
const SIZE_DIGITS: u8 = 3;

/// What the lane shows under a point of it.
struct Under {
    /// The raster's column there.
    column: usize,
    /// Cells of the fixed axis the raster's row covers.
    cells: Range<usize>,
    /// The level: the highest of the cells.
    level: f64,
    /// The time step there, a period about its tick, on the axis' clock; none where a point covers several.
    step: Option<TickSpan>,
    /// Time steps a point covers.
    steps: f64,
    /// How long a point is, in ticks; none for a grid drawn through a map, whose steps are on another clock.
    point: Option<f64>,
}

impl HeatmapLane {
    /// The card of the point `at` along time and across the lane, `across_px` thick, at tick `tick` of the axis' clock
    /// `clock`; None off the lane or where the grid has no level.
    pub fn card(&self, at: (f64, f64), (across_px, orientation): (f64, Orientation), (tick, clock): (Tick, &Clock)) -> Option<LaneCard> {
        let (column, row) = self.cell_at(at.0, at.1, across_px, orientation)?;
        // a lane of several layers shows one of them at each point
        let shows = |p: &&Self| p.level(column, row).to_bits() == self.level(column, row).to_bits();
        let layer = self.parts.iter().rev().find(shows).unwrap_or(self);
        let under = layer.under((column, row), (tick, clock))?;
        let counts = layer.kept.as_ref().is_some_and(|k| holds_counts(k.index.shape()));
        // time lies along the lane: a cell is wide in it and high across it, the other way round with time down
        let (along, across) = match orientation {
            Orientation::Horizontal => ("wide", "high"),
            Orientation::Vertical => ("high", "wide"),
        };
        let beside = match (under.step, under.point) {
            (Some(s), _) => Some(format!("{} {along}", duration_on(clock, i128::from(s.end().0) - i128::from(s.start().0)))),
            #[expect(clippy::cast_possible_truncation, reason = "ticks of a point of the screen")]
            (None, Some(ticks)) => Some(format!("{} a point", duration_on(clock, ticks.round() as i128))),
            (None, None) => None,
        };
        let key = if counts {
            items(under.level)
        } else {
            self.level_digits().number(Some(under.level), self.level_unit())
        };
        let mut rows = vec![layer.coordinate(&under.cells, counts)];
        let several = under.steps * under.cells.len() as f64;
        if several > 1.0 {
            let most = format!("most of {} cells", count_text(several));
            rows.push(LaneRow::one("shows", LaneNumber { value: most, unit: String::new() }));
        } else if counts {
            rows.extend(layer.window(&under).into_iter().flatten());
        } else {
            rows.push(layer.cell_size(under.cells.start, across));
        }
        let card = LaneCard {
            key: Some(key),
            time: LaneTime::At(under.step.map_or(tick, |s| if counts { s.start() } else { middle(s) })),
            beside,
            ..LaneCard::default()
        };
        Some(card.with_rows(rows, 0))
    }

    /// What the raster shows at its column and row `at`, at `tick` of the axis' clock `clock`. A cell drawn over several
    /// points is read in its middle: a point on its edge shows the higher of two.
    fn under(&self, at: (usize, usize), (tick, clock): (Tick, &Clock)) -> Option<Under> {
        let (step, steps, point) = self.step_at(tick, clock).unwrap_or((None, 1.0, None));
        let column = step.and_then(|s| self.column_of(middle(s), clock)).unwrap_or(at.0);
        let (row, cells) = self.row_cells(at.1);
        let level = f64::from(self.level(column, row));
        (!level.is_nan() && !cells.is_empty()).then_some(Under { column, cells, level, step, steps, point })
    }

    /// The time step at `tick` of `clock` where a point covers less than half of one, how many a point covers, and the
    /// ticks a point is long; None through a map.
    fn step_at(&self, tick: Tick, clock: &Clock) -> Option<(Option<TickSpan>, f64, Option<f64>)> {
        let kept = self.kept.as_ref()?;
        let (axis, ..) = kept.view.as_ref()?;
        let period = kept.index.shape().period;
        let period = period.num as f64 / period.den as f64;
        let (num, den) = clock.ticks_per_second()?.parts();
        let point = self.column_px * axis.s_per_px() * num as f64 / den as f64;
        let steps = point / period.max(f64::MIN_POSITIVE);
        if steps > 0.5 {
            return Some((None, steps.ceil().max(2.0), Some(point)));
        }
        let near = grid_nearest(&kept.index, tick.0)?;
        #[expect(clippy::cast_possible_truncation, reason = "ticks of one step")]
        let (half, whole) = ((period / 2.0).round() as i64, period.round() as i64);
        let start = near.0.checked_sub(half)?;
        let span = TickSpan::new(Tick(start), Tick(start.checked_add(whole)?))?;
        Some((Some(span), 1.0, Some(point)))
    }

    /// The raster's column at `tick` of `clock`, the nearest one for a tick off the window.
    fn column_of(&self, tick: Tick, clock: &Clock) -> Option<usize> {
        let (axis, ..) = self.kept.as_ref()?.view.as_ref()?;
        let along = Place::new(axis, clock, None).ok()?.along(axis, tick);
        let last = self.columns.checked_sub(1)?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a column of the raster, held to it"
        )]
        let column = (((along - self.start_px) / self.column_px).floor().max(0.0) as usize).min(last);
        (!along.is_nan()).then_some(column)
    }

    /// Whether each cell of the fixed axis has a row of its own, which no other cell shares.
    fn apart(&self) -> bool {
        2 * self.coords.cells.len() <= self.rows
    }

    /// The row in the middle of cell `cell`.
    fn row_of(&self, cell: usize) -> usize {
        ((2 * cell + 1) * self.rows / (2 * self.coords.cells.len()).max(1)).min(self.rows.saturating_sub(1))
    }

    /// The cells raster row `row` covers, and the row to read them at.
    fn row_cells(&self, row: usize) -> (usize, Range<usize>) {
        let n = self.coords.cells.len();
        let rows = self.rows.max(1);
        if self.apart() {
            // the cell the row's middle lies in
            let cell = (2 * row + 1) * n / (2 * rows);
            (self.row_of(cell), cell..(cell + 1).min(n))
        } else {
            (row, (row * n / rows)..((row + 1) * n).div_ceil(rows).min(n))
        }
    }

    /// The row of the coordinate of `cells`: one cell's own, or from the low edge to the high one of several and of a
    /// histogram's bin, `edges`.
    fn coordinate(&self, cells: &Range<usize>, edges: bool) -> LaneRow {
        let unit = DisplayUnit::new(&self.unit, None);
        let digits = self.coords.digits(unit);
        if cells.len() == 1 && !edges {
            let at = self.coords.cells.get(cells.start).copied();
            return LaneRow::one(self.name.as_str(), digits.number(at, unit));
        }
        let n = self.coords.cells.len() as f64;
        let [lo, hi] = [cells.start, cells.end].map(|c| digits.number(Some(self.coords.at(c as f64 / n)), unit));
        let both = LaneNumber {
            value: format!("{} \u{2026} {}", lo.value, hi.value),
            unit: hi.unit,
        };
        LaneRow::one(self.name.as_str(), both)
    }

    /// The row of how large cell `cell` is along the fixed axis, `word` naming the side: "46.9 Hz high".
    fn cell_size(&self, cell: usize, word: &str) -> LaneRow {
        let n = self.coords.cells.len() as f64;
        let size = (self.coords.at((cell + 1) as f64 / n) - self.coords.at(cell as f64 / n)).abs();
        let unit = DisplayUnit::new(&self.unit, None);
        let number = LaneDigits::of_value(size, SIZE_DIGITS, unit).number(Some(size), unit);
        let unit = if number.unit.is_empty() {
            word.to_owned()
        } else {
            format!("{} {word}", number.unit)
        };
        LaneRow::one("cell", LaneNumber { value: number.value, unit })
    }

    /// The rows of a histogram's time step: the share of its items in the bin `under` the pointer, and how many it has.
    /// None where the lane's rows do not show each bin apart, or the step has no items.
    fn window(&self, under: &Under) -> Option<[LaneRow; 2]> {
        if !self.apart() {
            return None;
        }
        let count = |bin: usize| f64::from(self.level(under.column, self.row_of(bin)));
        let all: f64 = (0..self.coords.cells.len()).map(count).filter(|v| !v.is_nan()).sum();
        let share = 100.0 * under.level / all;
        (all > 0.0).then(|| {
            let share = LaneDigits::of_value(share, SIZE_DIGITS, "").value_text(share, "");
            [
                LaneRow::one("share", LaneNumber { value: share, unit: "%".to_owned() }),
                LaneRow::one("window", items(all)),
            ]
        })
    }
}

/// The middle of `span`.
fn middle(span: TickSpan) -> Tick {
    let (a, b) = (span.start().0, span.end().0);
    Tick(a + (b - a) / 2)
}

/// How many items `n` a bin or a window has.
fn items(n: f64) -> LaneNumber {
    LaneNumber {
        value: count_text(n),
        unit: if n == 1.0 { "item" } else { "items" }.to_owned(),
    }
}

/// A count as a card writes it: whole, its digits in groups.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a count of cells or items, not below 0"
)]
fn count_text(n: f64) -> String {
    group_digits(n.round() as u64)
}
