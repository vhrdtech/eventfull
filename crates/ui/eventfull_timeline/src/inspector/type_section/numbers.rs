//! The Structure tab of a track whose items have no type to show: the numbers of a series or a grid, bytes, a
//! format of another program.

use egui::Ui;
use eventfull_time::{Clock, FloatSecs, Period};
use eventfull_view::amount::sample_rate;
use eventfull_view::group_digits;
use eventfull_view::inspect::words::unit_symbol;
use eventfull_view::series::{DisplayUnit, LaneDigits, worth_text};
use eventfull_view::time_text::{duration, duration_of};
use ww_tape::{AxisCoordsOwned, ElementDesc, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use super::structure::around_rows;
use super::{DASH, last_name};
use crate::inspector::parts::{self, Cell, Look, Row, Table};
use crate::theme::Theme;

/// The most significant digits of a coordinate: it is a figure of the definition, not a reading.
const COORDINATE_DIGITS_MAX: u8 = 9;

/// The page of a track by its definition alone.
#[derive(Debug)]
pub(super) struct NumbersPage {
    heading: (String, &'static str),
    table: Table,
}

impl NumbersPage {
    /// The page of `def`, on `clock` where the run names it.
    pub(super) fn new(def: &TrackDefOwned, clock: Option<&Clock>) -> Self {
        let (heading, mut rows) = match &def.items {
            ItemsOwned::Numbers { element, unit } => {
                let is_grid = matches!(&def.kind, TrackKindOwned::Series(g) if !g.axes.is_empty());
                let one = if is_grid { "Cell" } else { "Sample" };
                let mut rows = vec![row(one, element.to_string(), element_text(element))];
                match &def.kind {
                    TrackKindOwned::Series(g) => rows.extend(series_rows(g, clock)),
                    _ => rows.extend(around_rows(def, None, false)),
                }
                rows.push(unit_row(unit.as_ref()));
                if let TrackKindOwned::Series(g) = &def.kind {
                    rows.push(row("Stored 1 is", worth(g, unit.as_ref()), String::new()));
                }
                ((element.to_string(), "plain numbers, no type of their own"), rows)
            }
            ItemsOwned::RawBytes => (("raw bytes".to_owned(), "the track names no type"), Vec::new()),
            ItemsOwned::WireWeaver { api, .. } => (
                (
                    api.crate_id.clone(),
                    "the track does not name the type of an item, and no definition here tells it by its path",
                ),
                Vec::new(),
            ),
            ItemsOwned::Foreign(f) => {
                let say = |text: &str| if text.is_empty() { DASH.to_owned() } else { text.to_owned() };
                let rows = vec![
                    row("Name", say(&f.name), String::new()),
                    row("Media type", say(&f.media_type), String::new()),
                    row("Version", say(&f.version), String::new()),
                ];
                (("Another program's format".to_owned(), "as the track names it"), rows)
            }
            ItemsOwned::ShrinkWrap(t) => ((last_name(&t.path).to_owned(), ""), Vec::new()),
            ItemsOwned::Unknown(_) => (("Unknown".to_owned(), "items of a kind this build does not know"), Vec::new()),
        };
        if !matches!(def.items, ItemsOwned::Numbers { .. }) {
            rows.extend(around_rows(def, None, false));
        }
        Self { heading, table: Table::new([""; 3], None, rows) }
    }

    /// Draws the page.
    pub(super) fn ui(&mut self, ui: &mut Ui, theme: &Theme) {
        parts::heading(ui, theme, &self.heading.0, self.heading.1);
        self.table.show(ui, theme, "type-numbers");
    }
}

fn row(name: &str, value: String, words: String) -> Row {
    Row::plain([
        Cell::new(name, Look::Words),
        Cell::new(value, Look::Name),
        Cell::new(words, Look::Quiet),
    ])
}

/// A number's form in words: "signed, 16 bit".
fn element_text(e: &ElementDesc) -> String {
    let kind = match (e.exponent_bits, e.signed) {
        (1.., _) => "floating point",
        (0, true) => "signed",
        (0, false) => "unsigned",
    };
    let parts = if e.parts.0 > 1 {
        format!(", {} numbers each", e.parts.0)
    } else {
        String::new()
    };
    format!("{kind}, {} bit{parts}", e.bits)
}

fn unit_row(unit: Option<&TypeRefOwned>) -> Row {
    match unit {
        Some(u) => row("Unit", unit_symbol(u), format!("{} {}", u.krate.crate_id, u.path)),
        None => row("Unit", DASH.to_owned(), "the track names none".to_owned()),
    }
}

/// What the stored number 1 is worth.
fn worth(g: &GridDefOwned, unit: Option<&TypeRefOwned>) -> String {
    worth_text(g.scale, unit.map_or_else(String::new, unit_symbol).as_str())
}

/// The channels, axes and times of a series.
fn series_rows(g: &GridDefOwned, clock: Option<&Clock>) -> Vec<Row> {
    let mut rows = Vec::new();
    let is_grid = !g.axes.is_empty();
    if !is_grid || g.channels.0 > 1 {
        rows.push(row("Channels", group_digits(u64::from(g.channels.0)), String::new()));
    }
    for axis in &g.axes {
        rows.push(row(&axis.name, group_digits(u64::from(axis.extent.0)), axis_text(axis)));
    }
    let every = if is_grid { "Column every" } else { "Sample every" };
    let one = if g.period.parts() == (1, 1) { "tick" } else { "ticks" };
    let ticks = format!("{} {one}, exactly", g.period);
    rows.push(match clock {
        Some(clock) => match (period_text(clock, g), sample_rate(clock, Period::new(g.period))) {
            (Some(period), Some(rate)) => row(every, period, format!("{rate}, {ticks}")),
            _ => row(every, DASH.to_owned(), format!("{ticks}; the clock counts places, not time")),
        },
        None => row(every, DASH.to_owned(), format!("{ticks}; the run does not define the clock")),
    });
    if is_grid {
        let tiles: Vec<String> = g.axes.iter().map(|a| group_digits(u64::from(a.tile_extent.0))).collect();
        rows.push(row("Chunk", tiles.join(" × "), "cells of a column, at most".to_owned()));
    }
    rows.push(match &g.summaries {
        Some(s) => {
            let samples = 1u64.checked_shl(u32::from(s.base_shift)).map_or_else(|| DASH.to_owned(), group_digits);
            row(
                "Summaries",
                "yes".to_owned(),
                format!("one for {samples} samples, and for 16 times more at each level up"),
            )
        }
        None => row("Summaries", "none".to_owned(), String::new()),
    });
    if g.media.is_some() {
        rows.push(row("Samples", "in a media file".to_owned(), "decoded when they are read".to_owned()));
    }
    rows
}

/// The time from one sample to the next; none on a clock that counts places.
fn period_text(clock: &Clock, g: &GridDefOwned) -> Option<String> {
    let ((ticks, per), (num, den)) = (clock.ticks_per_second()?.parts(), g.period.parts());
    let above = i128::from(num).checked_mul(i128::from(per));
    let below = i128::from(den).checked_mul(i128::from(ticks));
    Some(match (above, below) {
        (Some(above), Some(below)) if below > 0 => duration_of(above, below).to_string(),
        _ => duration(FloatSecs::of(num as f64 / den as f64 * per as f64 / ticks as f64)).to_string(),
    })
}

/// The fewest significant digits that write `v` as the most of them do: 2 for 96 000, 4 for 187.5.
fn digits_of(v: f64) -> u8 {
    let rounded = |digits: u8| format!("{v:.*e}", usize::from(digits.saturating_sub(1))).parse::<f64>().map(f64::to_bits).ok();
    let most = rounded(COORDINATE_DIGITS_MAX);
    (1..COORDINATE_DIGITS_MAX).find(|&d| rounded(d) == most).unwrap_or(COORDINATE_DIGITS_MAX)
}

/// Where the cells of an axis lie: "0 to 96 kHz, every 187.5 Hz"; "at 50 Hz" for its only one.
fn axis_text(axis: &FixedAxisOwned) -> String {
    let symbol = axis.unit.as_ref().map_or_else(String::new, unit_symbol);
    let scale = axis.scale.to_f64();
    let text = |stored: f64| {
        let (v, unit) = (stored * scale, DisplayUnit::new(&symbol, None));
        if v == 0.0 {
            "0".to_owned()
        } else {
            LaneDigits::of_value(v, digits_of(v), unit).value_text(v, unit).trim().to_owned()
        }
    };
    match &axis.coords {
        AxisCoordsOwned::Regular { origin, .. } if axis.extent.0 == 1 => format!("at {}", text(*origin as f64)),
        AxisCoordsOwned::Regular { origin, step } => {
            let (origin, step) = (*origin as f64, *step as f64);
            let last = origin + step * f64::from(axis.extent.0.saturating_sub(1));
            format!("{} to {}, every {}", text(origin), text(last), text(step.abs()))
        }
        AxisCoordsOwned::Listed(v) => match (v.first(), v.last()) {
            (Some(only), Some(_)) if v.len() == 1 => format!("at {}", text(*only as f64)),
            (Some(first), Some(last)) => format!("{} to {}, each at its own place", text(*first as f64), text(*last as f64)),
            _ => String::new(),
        },
        AxisCoordsOwned::Unknown(_) => "places of a kind this build does not know".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;

    use super::*;

    fn axis(extent: u32, scale: Magnitude, coords: AxisCoordsOwned) -> FixedAxisOwned {
        FixedAxisOwned {
            name: "row".to_owned(),
            extent: UNib32(extent),
            tile_extent: UNib32(extent),
            unit: None,
            scale,
            coords,
            downsample: false,
        }
    }

    /// The last cell of 4 097 is 40 961, not 40 960: a coordinate keeps the digits it has, and gets no zeros.
    #[test]
    fn a_coordinate_keeps_its_digits() {
        assert_eq!([96_000.0, 187.5, 40_961.0, 1.0 / 3.0].map(digits_of), [2, 4, 5, 9]);
        let text = axis_text(&axis(4097, Magnitude::ONE, AxisCoordsOwned::Regular { origin: 1, step: 10 }));
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        assert_eq!(digits, "14096110", "1 to 40961, every 10: {text:?}");
        let text = axis_text(&axis(3, Magnitude::pow10(-1), AxisCoordsOwned::Regular { origin: 0, step: 5 }));
        assert_eq!(text, "0 to 1, every 0.5");
    }

    /// An axis of one cell has a place and no step.
    #[test]
    fn an_axis_of_one_cell_is_at_one_place() {
        for coords in [AxisCoordsOwned::Regular { origin: 50, step: 10 }, AxisCoordsOwned::Listed(vec![50])] {
            assert_eq!(axis_text(&axis(1, Magnitude::ONE, coords)), "at 50");
        }
    }
}
