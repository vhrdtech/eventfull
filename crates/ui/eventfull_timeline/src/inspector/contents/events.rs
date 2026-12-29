//! An events track: its items along time, and a table of how each field spreads.

use egui::{Align2, Id, Painter, Rect, Role, Sense, Shape, Ui, WidgetInfo, pos2, vec2};
use eventfull_view::inspect::contents::{Bars, BarsScale, EventsFigure, FieldRow, FieldShown, Mark};

use super::draw::{self, AXIS_PX, Ink};
use crate::cut::{self, Cut};
use crate::inspector::parts;

/// The items along time.
const ITEMS_PX: f32 = 60.0;
/// Between the items and the bars of items a second.
const RATE_ABOVE_PX: f32 = 6.0;
/// The bars of items a second.
const RATE_PX: f32 = 32.0;
/// How strong the track's colour is in the items and in the bars of a field.
const BARS_STRENGTH: f32 = 0.8;

/// A row of the table.
const ROW_PX: f32 = 34.0;
/// The row of its titles.
const TITLES_PX: f32 = 20.0;
/// The bars of a row.
const SPREAD_PX: f32 = 26.0;
/// The table's columns: a name, a field's bars at their widest and narrowest, each number, and the unit.
const NAME_PX: f32 = 170.0;
const SPREAD_WIDTH_MAX_PX: f32 = 300.0;
const SPREAD_WIDTH_MIN_PX: f32 = 120.0;
const NUMBER_PX: f32 = 84.0;
/// Between a number and the one before it, at least.
const NUMBER_GAP_PX: f32 = 6.0;
const UNIT_PX: f32 = 60.0;
/// Between two of them.
const COLUMN_GAP_PX: f32 = 14.0;
/// The left edge of a field's bars.
const SPREAD_X_PX: f32 = NAME_PX + COLUMN_GAP_PX;
/// The names of the numbers.
const NUMBERS: [&str; 4] = ["least", "middle", "95 %", "most"];
/// A dash of the line under which 95 % lie, and the gap after it.
const DASH_PX: f32 = 3.0;

/// Draws the page of `f`.
pub(super) fn page(ui: &mut Ui, ink: Ink<'_>, f: &EventsFigure) {
    let theme = ink.theme;
    parts::heading(ui, theme, "Along time", "");
    along_time(ui, ink, f);
    let above = match &f.height {
        Some((field, BarsScale::Log)) => format!("Above: every item, as high as its {field}, on a log scale."),
        Some((field, BarsScale::Linear)) => format!("Above: every item, as high as its {field}."),
        None => "Above: every item.".to_owned(),
    };
    let below = match &f.rate.most {
        Some(most) => format!("Below: items a second, most {most}."),
        None => "Below: items a second, not known from one start time.".to_owned(),
    };
    draw::caption(ui, theme, format!("{above} {below}"));

    parts::heading(ui, theme, "Every field", "line: the middle value; dashed: 95 % are below");
    let columns = Columns::of(ui.available_width());
    titles(ui, ink, columns);
    for row in f.times.iter().chain(&f.fields) {
        row_ui(ui, ink, columns, row);
    }
}

fn along_time(ui: &mut Ui, ink: Ink<'_>, f: &EventsFigure) {
    let size = vec2(ui.available_width(), ITEMS_PX + RATE_ABOVE_PX + RATE_PX + AXIS_PX);
    let most = f.rate.most.as_ref().map(|most| format!(", most {most} a second")).unwrap_or_default();
    let says = format!("Items along time, 0 s to {}{most}", f.time.end);
    let Some((painter, r)) = draw::figure(ui, size, &says) else {
        return;
    };
    let items = r.with_max_y(r.min.y + ITEMS_PX);
    let rate = Rect::from_min_size(pos2(r.min.x, items.max.y + RATE_ABOVE_PX), vec2(r.width(), RATE_PX));
    let bars = f.items.iter().map(|i| (i.at.0, i.at.1, i.height));
    draw::bars(&painter, items, ink.faint(BARS_STRENGTH), bars);
    painter.hline(items.x_range(), items.max.y, ink.hairline(ink.theme.colors.line));
    draw::bars(&painter, rate, ink.theme.colors.ink4, f.rate.bars.iter().copied());
    draw::time_axis(&painter, ink.theme, (rate.x_range(), rate.max.y), &f.time);
}

/// Where the table's columns start, from its left edge.
#[derive(Clone, Copy)]
struct Columns {
    /// The width of a field's bars.
    spread: f32,
}

impl Columns {
    /// The columns in `room`; a page narrower than they need scrolls.
    fn of(room: f32) -> Self {
        let rest = NAME_PX + COLUMN_GAP_PX + NUMBER_PX * NUMBERS.len() as f32 + COLUMN_GAP_PX + UNIT_PX;
        Self {
            spread: (room - rest).clamp(SPREAD_WIDTH_MIN_PX, SPREAD_WIDTH_MAX_PX),
        }
    }

    /// The right edge of number `i`.
    fn number_x(self, i: usize) -> f32 {
        SPREAD_X_PX + self.spread + NUMBER_PX * (i + 1) as f32
    }

    fn unit_x(self) -> f32 {
        self.number_x(NUMBERS.len() - 1) + COLUMN_GAP_PX
    }

    fn width(self) -> f32 {
        self.unit_x() + UNIT_PX
    }
}

fn titles(ui: &mut Ui, ink: Ink<'_>, columns: Columns) {
    let (r, _) = ui.allocate_exact_size(vec2(columns.width(), TITLES_PX), Sense::hover());
    let (font, dim, y) = (ink.theme.ui_font(), ink.theme.colors.ink3, r.center().y);
    let title = |x: f32, align: Align2, text: &str| {
        ui.painter().text(pos2(r.min.x + x, y), align, text, font.clone(), dim);
    };
    title(SPREAD_X_PX, Align2::LEFT_CENTER, "how the values spread");
    for (i, name) in NUMBERS.into_iter().enumerate() {
        title(columns.number_x(i), Align2::RIGHT_CENTER, name);
    }
    title(columns.unit_x(), Align2::LEFT_CENTER, "unit");
    ui.painter().hline(r.x_range(), r.max.y, ink.hairline(ink.theme.colors.grid));
}

/// What a row says without its bars.
fn row_says(row: &FieldRow) -> String {
    let what = match &row.shown {
        FieldShown::Said(text) => text.clone(),
        FieldShown::Spread { texts, unit, .. } => {
            let numbers: Vec<String> = NUMBERS.iter().zip(texts).map(|(name, text)| format!("{name} {text}")).collect();
            format!("{} {unit}", numbers.join(", "))
        }
    };
    match &row.held_by {
        Some(held) => format!("{}, {held}: {}", row.name, what.trim_end()),
        None => format!("{}: {}", row.name, what.trim_end()),
    }
}

fn row_ui(ui: &mut Ui, ink: Ink<'_>, columns: Columns, row: &FieldRow) {
    let c = &ink.theme.colors;
    let (r, response) = ui.allocate_exact_size(vec2(columns.width(), ROW_PX), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, row_says(row)));
    if !ui.is_rect_visible(r) {
        return;
    }
    let painter = ui.painter().clone();
    let mut cuts = Vec::new();
    let name = r.with_max_x(r.min.x + NAME_PX);
    match &row.held_by {
        None => fitted(&painter, name, &row.name, (ink.theme.label_font(), c.ink), &mut cuts),
        Some(held) => {
            let (above, below) = name.shrink2(vec2(0.0, 3.0)).split_top_bottom_at_fraction(0.5);
            fitted(&painter, above, &row.name, (ink.theme.label_font(), c.ink), &mut cuts);
            fitted(&painter, below, held, (ink.theme.tick_font(), c.ink3), &mut cuts);
        }
    }
    let spread = r.with_min_x(r.min.x + SPREAD_X_PX);
    match &row.shown {
        FieldShown::Said(text) => fitted(&painter, spread, text, (ink.theme.label_font(), c.ink3), &mut cuts),
        FieldShown::Spread { bars, middle, high, texts, unit } => {
            let bars_at =
                Rect::from_center_size(spread.center(), vec2(spread.width(), SPREAD_PX)).with_max_x(spread.min.x + columns.spread);
            spread_bars(&painter, ink, bars_at, (bars, *middle, *high));
            for (i, text) in texts.iter().enumerate() {
                let right = r.min.x + columns.number_x(i);
                let at = Rect::from_x_y_ranges(right - NUMBER_PX + NUMBER_GAP_PX..=right, r.y_range());
                fitted_at(&painter, (at, Align2::RIGHT_CENTER), text, (ink.theme.label_font(), c.ink), &mut cuts);
            }
            let unit_at = r.with_min_x(r.min.x + columns.unit_x());
            fitted(&painter, unit_at, unit, (ink.theme.label_font(), c.ink3), &mut cuts);
        }
    }
    painter.hline(r.x_range(), r.max.y, ink.hairline(c.grid));
    cut::show(ui, &cuts);
}

/// Draws `bars` in `r`, with a line at the `middle` value and a dashed one at the `high`.
fn spread_bars(painter: &Painter, ink: Ink<'_>, r: Rect, (bars, middle, high): (&Bars, Mark, Mark)) {
    let c = &ink.theme.colors;
    let most = bars.most().max(1) as f64;
    // a root, so that a rare value next to a common one is still seen
    let heights = bars.bars.iter().map(|(from, to, n)| (*from, *to, (*n as f64 / most).sqrt()));
    draw::bars(painter, r, ink.faint(BARS_STRENGTH), heights);
    let x = draw::x_of(r, high.at);
    painter.extend(Shape::dashed_line(&[pos2(x, r.min.y), pos2(x, r.max.y)], ink.hairline(c.ink3), DASH_PX, DASH_PX));
    painter.vline(draw::x_of(r, middle.at), r.y_range(), ink.hairline(c.ink));
}

/// Draws the values of `row` in `r`, a cell of another table: their bars, or the sentence that says it all. All of it
/// in words shows on hover.
pub(crate) fn values_ui(ui: &Ui, ink: Ink<'_>, (r, id): (Rect, Id), row: &FieldRow) {
    let response = ui.interact(r, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, row_says(row)));
    match &row.shown {
        FieldShown::Said(text) => {
            let font = ink.theme.ui_font();
            let (shown, _) = cut::fit(ui.painter(), text, &font, r.width());
            ui.painter().text(r.left_top(), Align2::LEFT_TOP, shown, font, ink.theme.colors.ink3);
        }
        FieldShown::Spread { bars, middle, high, .. } => spread_bars(ui.painter(), ink, r, (bars, *middle, *high)),
    }
    response.on_hover_ui(|ui| {
        crate::theme::compact(ui);
        ui.label(row_says(row));
    });
}

/// `text` in `r`, cut where it does not fit; a cut one shows whole on hover.
fn fitted(painter: &Painter, r: Rect, text: &str, style: (egui::FontId, egui::Color32), cuts: &mut Vec<Cut>) {
    fitted_at(painter, (r, Align2::LEFT_CENTER), text, style, cuts);
}

/// [fitted] at the side of `r` that `align` names.
fn fitted_at(painter: &Painter, (r, align): (Rect, Align2), text: &str, (font, ink): (egui::FontId, egui::Color32), cuts: &mut Vec<Cut>) {
    let (shown, was_cut) = cut::fit(painter, text, &font, r.width());
    painter.text(align.pos_in_rect(&r), align, &shown, font, ink);
    if was_cut {
        cuts.push(Cut { rect: r, shown, full: text.to_owned() });
    }
}
