//! The card over a lane of values (TL-350): a series, a digital line, a heat map, a histogram over time.
//!
//! Title and value, the time, the distances, then the rows: one per channel in its colour with the numbers' decimal
//! marks under each other, or a column each for the least, the mean and the most.

use egui::{Color32, FontId, RichText, Sense, Shape, Ui, vec2};
use eventfull_time::TickSpan;
use eventfull_view::card::{CardClock, Mark, Row, Tone};
use eventfull_view::lane_card::{LaneCard, LaneRow, LaneTime, LaneValue};

use super::{COLUMN_GAP_PX, GLYPH_CORNER_PX, LINE_GAP_PX, Quick, SWATCH_PX, VALUE_GAP_PX, quick_room, small_font, width, with_unit};
use crate::cut::fit;
use crate::models::ModelProvider;
use crate::series::channel_colour;
use crate::theme::Theme;
use crate::widget::turns::TurnCard;

/// The mark after the name of the row under the pointer: its width and height, in points.
const POINTED_PX: (f32, f32) = (4.0, 7.0);
/// The columns of the values of the samples under a point.
const SPREAD: [&str; 3] = ["least", "mean", "most"];

/// The side of the turned model in the card, in points (TL-390).
pub const TURN_PX: f32 = 160.0;

/// Draws `card`, its ticks on `on`'s clock, as wide as [QUICK_WIDTH_PX_MAX](super::QUICK_WIDTH_PX_MAX) at most.
pub fn lane(ui: &mut Ui, theme: &Theme, card: &LaneCard, on: CardClock<'_>) {
    lane_turned(ui, theme, (card, None), on, None);
}

/// [lane] with a thing as `turn` says it stands at the card's time under the texts (TL-390), drawn by `models`.
pub(crate) fn lane_turned(
    ui: &mut Ui,
    theme: &Theme,
    (card, turn): (&LaneCard, Option<&TurnCard>),
    on: CardClock<'_>,
    models: Option<&mut dyn ModelProvider>,
) {
    Quick::show(ui, theme, |c| {
        let key = card.key.as_ref().map(|k| (with_unit(&k.value, &k.unit), Tone::Plain));
        c.title(&card.title, key, |ui, theme| {
            if let Some(colour) = card.colour {
                swatch(ui, theme.colors.lane(colour));
            }
        });
        time(c, card, on);
        distances(c, card, on);
        rows(c, card);
        if let Some(turn) = turn {
            c.ui.add_space(LINE_GAP_PX);
            let (rect, _) = c.ui.allocate_exact_size(vec2(TURN_PX, TURN_PX), Sense::hover());
            crate::icons::paint_turned(c.ui.painter(), theme, rect, (turn.track, &turn.model, turn.pose), models);
            if let Some(why) = turn.why() {
                c.ui.label(RichText::new(why).font(small_font(theme)).color(theme.colors.ink2));
            }
        }
    });
}

/// The time, at its right what the card says of a point or a cell, else how long it lasts.
fn time(c: &mut Quick<'_>, card: &LaneCard, on: CardClock<'_>) {
    let text = match card.time {
        LaneTime::None => return,
        LaneTime::At(t) => on.stretch(TickSpan::instant(t)),
        LaneTime::From(span) => on.item(span),
    };
    let right = card.beside.clone().or_else(|| text.lasts.map(|l| l.to_string()));
    let (font, ink) = (c.theme.label_font(), c.theme.colors.ink2);
    c.parts(right.map(|r| (r, font.clone(), ink)), |ui, _, _| {
        ui.label(RichText::new(text.when).font(font.clone()).color(ink));
    });
}

/// How far the time and the value are from those at the cursor; nothing without one.
fn distances(c: &mut Quick<'_>, card: &LaneCard, on: CardClock<'_>) {
    let Some(start) = card.time.start().filter(|_| card.cursor.is_some()) else {
        return;
    };
    let [time, _] = on.distances(start, card.cursor, None);
    let time = time.map(|d| (d.length.to_string(), d.from.to_owned()));
    let value = card.since_cursor.clone().map(|far| (far, "since cursor".to_owned()));
    c.measured(time.into_iter().chain(value));
}

/// The rows, and how many of how many where some are left out.
fn rows(c: &mut Quick<'_>, card: &LaneCard) {
    if card.rows.iter().any(|r| r.channel.is_some()) {
        c.ui.add_space(LINE_GAP_PX);
        channels(c.ui, c.theme, &card.rows);
    } else {
        let fields: Vec<Row<'_>> = card.rows.iter().filter_map(field).collect();
        c.fields(&fields);
    }
    if card.rows_all > card.rows.len() {
        let text = format!("{} of {} channels", card.rows.len(), card.rows_all);
        c.ui.label(RichText::new(text).font(small_font(c.theme)).color(c.theme.colors.ink3));
    }
}

/// A row about the whole card as a field: its number and unit in the columns every card has.
fn field(r: &LaneRow) -> Option<Row<'_>> {
    let LaneValue::One(value) = &r.value else { return None };
    Some(Row {
        heading: None,
        name: &r.name,
        value,
        unit: &r.unit,
        mark: Mark::None,
    })
}

/// The texts of a row in the card's columns: its one value in the last.
fn cells(value: &LaneValue) -> [&str; 3] {
    match value {
        LaneValue::One(v) => ["", "", v],
        LaneValue::Spread { least, mean, most } => [least, mean, most],
    }
}

/// `text` split at its decimal mark: what stands before it, then the mark and the decimals.
fn at_mark(text: &str) -> (&str, &str) {
    text.split_at(text.find('.').unwrap_or(text.len()))
}

/// A column of numbers from the card's left edge, in points.
#[derive(Clone, Copy, Default)]
struct Column {
    /// Its decimal marks.
    mark: f32,
    /// Its right edge.
    end: f32,
}

/// Draws a row per channel: its colour, its name in it, its value or the least, mean and most, its unit.
fn channels(ui: &mut Ui, theme: &Theme, rows: &[LaneRow]) {
    let (names, font, small) = (theme.ui_font(), theme.label_font(), small_font(theme));
    let spread = rows.iter().any(|r| matches!(r.value, LaneValue::Spread { .. }));
    // the columns' widths: before and from the decimal mark
    let wide = |i: usize| {
        let texts = || rows.iter().filter_map(move |r| cells(&r.value).get(i).copied()).map(at_mark);
        let whole = texts().map(|(w, _)| width(ui, w, &font)).fold(0.0, f32::max);
        let decimals = texts().map(|(_, d)| width(ui, d, &font)).fold(0.0, f32::max);
        let heading = SPREAD.get(i).filter(|_| spread).map_or(0.0, |h| width(ui, h, &small));
        ((whole + decimals).max(heading), decimals)
    };
    let widths = [wide(0), wide(1), wide(2)];
    let unit = rows.iter().map(|r| width(ui, &r.unit, &font)).fold(0.0, f32::max);
    let gaps = |w: f32| if w > 0.0 { w + COLUMN_GAP_PX } else { 0.0 };
    let table = widths.iter().map(|(w, _)| gaps(*w)).sum::<f32>() + if unit > 0.0 { VALUE_GAP_PX + unit } else { 0.0 };
    let before = SWATCH_PX + VALUE_GAP_PX;
    let after = if rows.iter().any(|r| r.pointed) {
        VALUE_GAP_PX + POINTED_PX.0
    } else {
        0.0
    };
    let room = (quick_room(theme) - table - before - after).max(0.0);
    let cut: Vec<String> = rows.iter().map(|r| fit(ui.painter(), &r.name, &names, room).0).collect();
    let mut x = before + cut.iter().map(|n| width(ui, n, &names)).fold(0.0, f32::max) + after;
    let columns = widths.map(|(w, decimals)| {
        x += gaps(w);
        Column { mark: x - decimals, end: x }
    });
    if spread {
        headings(ui, (theme, &small), &columns);
    }
    for (r, name) in rows.iter().zip(cut) {
        channel(ui, theme, (r, name), &columns);
    }
}

/// The names of the columns of a table of least, mean and most, over their right edges.
fn headings(ui: &mut Ui, (theme, font): (&Theme, &FontId), columns: &[Column; 3]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let left = ui.cursor().min.x;
        for (text, column) in SPREAD.into_iter().zip(columns) {
            let from = column.end - width(ui, text, font);
            go_to(ui, left + from);
            ui.label(RichText::new(text).font(font.clone()).color(theme.colors.ink3));
        }
    });
}

/// One channel's row, its name cut to `name`.
fn channel(ui: &mut Ui, theme: &Theme, (r, name): (&LaneRow, String), columns: &[Column; 3]) {
    let font = theme.label_font();
    let ink = match (r.colour, r.channel) {
        (Some(c), _) => theme.colors.lane(c),
        (None, Some(c)) => channel_colour(theme, c),
        (None, None) => theme.colors.ink3,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let left = ui.cursor().min.x;
        swatch(ui, ink);
        ui.label(RichText::new(name).font(theme.ui_font()).color(ink));
        if r.pointed {
            ui.add_space(VALUE_GAP_PX);
            pointed(ui, theme);
        }
        for (text, column) in cells(&r.value).into_iter().zip(columns).filter(|(t, _)| !t.is_empty()) {
            let from = column.mark - width(ui, at_mark(text).0, &font);
            go_to(ui, left + from);
            ui.label(RichText::new(text).font(font.clone()).color(theme.colors.ink));
        }
        if !r.unit.is_empty() {
            let end = columns.last().map_or(0.0, |c| c.end);
            go_to(ui, left + end + VALUE_GAP_PX);
            ui.label(RichText::new(&r.unit).font(font.clone()).color(theme.colors.ink3));
        }
    });
}

/// Moves the next piece of a line on to `x` on screen.
fn go_to(ui: &mut Ui, x: f32) {
    ui.add_space((x - ui.cursor().min.x).max(0.0));
}

/// A colour's swatch and the gap after it.
fn swatch(ui: &mut Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(SWATCH_PX, SWATCH_PX), Sense::hover());
    ui.painter().rect_filled(rect, GLYPH_CORNER_PX, colour);
    ui.add_space(VALUE_GAP_PX);
}

/// The mark of the row under the pointer: a small arrow back at its name.
fn pointed(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(POINTED_PX.0, POINTED_PX.1), Sense::hover());
    let points = vec![rect.left_center(), rect.right_top(), rect.right_bottom()];
    ui.painter().add(Shape::convex_polygon(points, theme.colors.ink2, egui::Stroke::NONE));
}
