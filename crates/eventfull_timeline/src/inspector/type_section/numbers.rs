//! The Structure tab of a track whose items name no type of their own: the numbers of a series or a grid, bytes, a
//! format of another program.

use egui::Ui;
use eventfull_time::{Clock, FloatSecs, Period};
use eventfull_view::amount::sample_rate;
use eventfull_view::group_digits;
use eventfull_view::series::{DisplayUnit, LaneDigits, worth_text};
use eventfull_view::time_text::{duration, duration_of};
use ww_tape::{AxisCoordsOwned, ElementDesc, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use super::structure::around_rows;
use super::{DASH, last_name};
use crate::inspector::parts::{self, Cell, Look, Row, Table};
use crate::theme::Theme;

/// The significant digits of a coordinate.
const COORDINATE_DIGITS: u8 = 4;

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
                    _ => rows.extend(around_rows(def, None)),
                }
                rows.push(unit_row(unit.as_ref()));
                if let TrackKindOwned::Series(g) = &def.kind {
                    rows.push(row("Stored 1 is", worth(g, unit.as_ref()), String::new()));
                }
                ((element.to_string(), "plain numbers, no type of their own"), rows)
            }
            ItemsOwned::RawBytes => (("raw bytes".to_owned(), "the track names no type"), Vec::new()),
            ItemsOwned::WireWeaver { api, .. } => (
                (api.crate_id.clone(), "a stream of this crate's API: the track does not name the type of an item"),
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
            rows.extend(around_rows(def, None));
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
        Some(u) => row("Unit", last_name(&u.path).to_owned(), format!("{} {}", u.krate.crate_id, u.path)),
        None => row("Unit", DASH.to_owned(), "the track names none".to_owned()),
    }
}

/// What the stored number 1 is worth.
fn worth(g: &GridDefOwned, unit: Option<&TypeRefOwned>) -> String {
    worth_text(g.scale, unit.map_or("", |u| last_name(&u.path)))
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
    let ticks = format!("{} ticks, exactly", g.period);
    rows.push(match clock {
        Some(clock) => row(every, period_text(clock, g), format!("{}, {ticks}", sample_rate(clock, Period::new(g.period)))),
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

/// The time from one sample to the next.
fn period_text(clock: &Clock, g: &GridDefOwned) -> String {
    let ((ticks, per), (num, den)) = (clock.ticks_per_second().parts(), g.period.parts());
    let above = i128::from(num).checked_mul(i128::from(per));
    let below = i128::from(den).checked_mul(i128::from(ticks));
    match (above, below) {
        (Some(above), Some(below)) if below > 0 => duration_of(above, below).to_string(),
        _ => duration(FloatSecs::of(num as f64 / den as f64 * per as f64 / ticks as f64)).to_string(),
    }
}

/// Where the cells of an axis lie: "0 to 96 kHz, every 187.5 Hz".
fn axis_text(axis: &FixedAxisOwned) -> String {
    let symbol = axis.unit.as_ref().map_or("", |u| last_name(&u.path));
    let scale = axis.scale.to_f64();
    let text = |stored: f64| {
        let (v, unit) = (stored * scale, DisplayUnit::new(symbol, None));
        if v == 0.0 {
            "0".to_owned()
        } else {
            LaneDigits::of_value(v, COORDINATE_DIGITS, unit).value_text(v, unit)
        }
    };
    match &axis.coords {
        AxisCoordsOwned::Regular { origin, step } => {
            let (origin, step) = (*origin as f64, *step as f64);
            let last = origin + step * f64::from(axis.extent.0.saturating_sub(1));
            format!("{} to {}, every {}", text(origin), text(last), text(step.abs()))
        }
        AxisCoordsOwned::Listed(v) => match (v.first(), v.last()) {
            (Some(first), Some(last)) => format!("{} to {}, each at its own place", text(*first as f64), text(*last as f64)),
            _ => String::new(),
        },
        AxisCoordsOwned::Unknown(_) => "places of a kind this build does not know".to_owned(),
    }
}
