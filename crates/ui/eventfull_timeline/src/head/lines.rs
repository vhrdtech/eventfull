//! The lines under a head's first: the chips and the source badge, the state in words with the lane's facts, and a heat
//! map's colours.
//!
//! Chips that do not fit in one line, and facts longer than one, go on in the lines the head still has. The colours
//! keep a line of their own where the head has one for each part. Facts that would take more lines beside a host's
//! widgets, or break inside a word there, start on the line after them.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, Galley, Painter, Rect, Stroke, StrokeKind, pos2, vec2};
use eventfull_view::heatmap::ColourMap;

use super::grid::{LINE_PX, LINE_STEP_PX};
use super::{ExtrasAt, HeadChip, HeadGrid, HeadState, LaneHead, PaintedHead, badge};
use crate::cut::{self, Cut, ELLIPSIS};
use crate::theme::Theme;

/// The legend of a heat map shows in heads higher than this, and with more room along its line than
/// [LEGEND_ROOM_PX].
const LEGEND_FROM_PX: f32 = 84.0;
const LEGEND_ROOM_PX: f32 = 115.0;
/// Colours along a legend.
const LEGEND_STEPS: u16 = 48;
/// Between two parts of one line.
const PART_GAP_PX: f32 = 4.0;
/// The square of a chip's colour, and the room round a chip's parts.
const SWATCH_PX: f32 = 7.0;
const CHIP_PAD_PX: f32 = 4.0;
/// The room of a chip's value in one line: at least enough for a short number, at most two.
const VALUE_ROOM_PX: (f32, f32) = (30.0, 96.0);
/// The room of a chip's value where the chips take several lines.
const VALUE_WRAPPED_PX: f32 = 60.0;
/// Facts after a state's words need this much of the line, or they say nothing.
const FACTS_ROOM_PX: f32 = 36.0;
/// Between two facts.
const SEPARATOR: &str = " · ";
/// A space no line breaks at.
const BOUND_SPACE: &str = "\u{a0}";

/// Line `k` of `grid` under the first, before the host's widgets `extras` where they are on it.
fn line(grid: &HeadGrid, k: u8, extras: Option<ExtrasAt>) -> Option<Rect> {
    let row = grid.line(k)?;
    match extras {
        Some(ExtrasAt::Under(x)) if k == 0 => Some(row.with_max_x((x - PART_GAP_PX).max(row.left()))),
        _ => Some(row),
    }
}

/// Paints `head`'s lines where `out`'s grid has them, and adds what they hold to `out`.
pub(super) fn paint(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, out: &mut PaintedHead) {
    let grid = out.grid;
    let lines = grid.lines();
    let controls = !head.chips.is_empty() || head.badge.is_some();
    // in the controls' line where no other is sure to be left: a badge may take one of its own
    let state_first = controls && (lines < 2 || lines == 2 && head.badge.is_some());
    let words = head.state.filter(|_| !state_first).and_then(|s| s.words_in(grid.head.width(), theme));
    let said = words.is_some() || !head.facts.is_empty();
    let legend = head
        .legend
        .filter(|_| grid.rail.height() > LEGEND_FROM_PX && grid.end - grid.name.x > LEGEND_ROOM_PX);
    // the legend goes first where there is no line for each part
    let for_legend = u8::from(legend.is_some() && lines > u8::from(controls) + u8::from(said));
    let mut next = 0;
    if controls {
        let last = lines.saturating_sub(for_legend + u8::from(said)).max(1);
        let Some(mut row) = line(&grid, 0, head.extras) else { return };
        if state_first {
            row.min.x = paint_state(painter, theme, head, (row, grid.head.width()));
        }
        next = paint_controls(painter, theme, head, (row, last), out);
    }
    let room = lines.saturating_sub(for_legend + next);
    if said && room > 0 {
        next += facts(painter, theme, (next, room), (words.as_deref().zip(head.state), head), out);
    }
    if let Some(l) = legend.filter(|_| for_legend > 0)
        && let Some(row) = line(&grid, next, head.extras)
    {
        paint_legend(painter, theme, row, l);
    }
}

/// Paints the chips and the badge from `row` of the first line to before line `last`. The line after them.
fn paint_controls(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, (row, last): (Rect, u8), out: &mut PaintedHead) -> u8 {
    let grid = out.grid;
    let (mut k, x) = chips(painter, theme, head.chips, (&grid, row, last), out);
    if let Some(b) = &head.badge {
        // beside the chips where one of its texts fits, else on a line of its own, else its icon at the row's end
        let own = badge::form(painter, theme, b.badge, row.width());
        let beside = badge::form(painter, theme, b.badge, row.right() - x);
        let line = grid.line(k).unwrap_or(row);
        let placed = match beside {
            Some((t, w)) if x <= row.left() || !t.is_empty() => Some((pos2(x, line.top()), t, w)),
            _ => match grid.line(k + 1) {
                Some(r) => own.map(|(t, w)| {
                    k += 1;
                    (r.min, t, w)
                }),
                None => beside.map(|(t, w)| (pos2(x, line.top()), t, w)),
            },
        };
        out.badge = placed.map(|(at, t, w)| (badge::paint(painter, theme, b, (at, w), t), t.to_owned()));
    }
    k + 1
}

/// The state's words at the start of `row`, before the chips and the badge: whole or short, as leaves
/// room, in a head `wide` points wide, for the chips' colours and the badge's icon. Where the row's next part starts.
fn paint_state(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, (row, wide): (Rect, f32)) -> f32 {
    // what has no words the badge says
    let Some((state, words)) = head.state.and_then(|s| Some((s, s.words_in(wide, theme)?))) else {
        return row.left();
    };
    let font = theme.tick_font();
    let badge = head.badge.as_ref().map_or(0.0, |_| badge::ICON_ALONE_PX);
    let room = row.width() - bare_width(head.chips) - badge - 2.0 * PART_GAP_PX;
    for text in std::iter::once(words).chain(state.short()) {
        let galley = painter.layout_no_wrap(text, font.clone(), state.ink(theme));
        let size = galley.size();
        if size.x <= room {
            painter.galley(pos2(row.left(), row.center().y - size.y / 2.0), galley, state.ink(theme));
            return row.left() + size.x + 2.0 * PART_GAP_PX;
        }
    }
    row.left()
}

/// The room `chips` take as their colours alone.
fn bare_width(chips: &[HeadChip<'_>]) -> f32 {
    let one = SWATCH_PX + 2.0 * CHIP_PAD_PX + PART_GAP_PX;
    chips.iter().map(|_| one).sum::<f32>()
}

/// `facts` with the spaces no line may break at bound: those within a fact shorter than `room`, and before a separator.
fn bound(painter: &Painter, theme: &Theme, facts: &str, room: f32) -> String {
    let fits = |t: &str| painter.layout_no_wrap(t.to_owned(), theme.tick_font(), theme.colors.ink3).size().x <= room;
    let one = |t: &str| {
        if fits(&format!("{t} ·")) {
            t.replace(' ', BOUND_SPACE)
        } else {
            t.to_owned()
        }
    };
    facts.split(SEPARATOR).map(one).collect::<Vec<_>>().join(&format!("{BOUND_SPACE}· "))
}

/// The state's words and the facts laid out from one line of a head on.
struct Laid {
    /// Its first line.
    row: Rect,
    galley: Arc<Galley>,
    /// What it says uncut.
    full: String,
    /// The facts are in it.
    said: bool,
}

impl Laid {
    /// `words` in their state's ink, then `facts`, over at most `room` lines from `row` on, as wide as it: cut at the end
    /// of the last.
    fn new(painter: &Painter, theme: &Theme, (row, room): (Rect, u8), (words, facts): (Option<(&str, HeadState)>, &str)) -> Self {
        let font = theme.tick_font();
        let mut job = LayoutJob::default();
        let mut left = row.width();
        if let Some((w, state)) = words {
            job.append(w, 0.0, TextFormat::simple(font.clone(), state.ink(theme)));
            left -= painter.layout_no_wrap(w.to_owned(), font.clone(), theme.colors.ink3).size().x;
        }
        let mut full = job.text.clone();
        let mut said = false;
        if !facts.is_empty() {
            let text = if words.is_some() {
                format!("{SEPARATOR}{facts}")
            } else {
                facts.to_owned()
            };
            full.push_str(&text);
            // after the state, a separator with a letter or none after it says nothing
            if words.is_none() || room > 1 || left >= FACTS_ROOM_PX {
                said = true;
                job.append(&bound(painter, theme, &text, row.width()), 0.0, TextFormat::simple(font.clone(), theme.colors.ink3));
            }
        }
        let line = line_height(painter, theme);
        let high = f32::from(room - 1) * LINE_STEP_PX + LINE_PX;
        job.wrap.max_width = row.width();
        job.wrap.max_rows = ((high / line).floor() as usize).max(1);
        job.wrap.break_anywhere = job.wrap.max_rows == 1;
        job.wrap.overflow_character = Some(ELLIPSIS);
        let galley = painter.layout_job(job);
        Self { row, galley, full, said }
    }

    /// Whether a row ends inside a word.
    fn breaks_a_word(&self) -> bool {
        let is_in_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        self.galley.rows.windows(2).any(|pair| {
            let [row, next] = pair else { return false };
            is_in_word(row.text().chars().next_back()) && is_in_word(next.text().chars().next())
        })
    }

    /// Whether it reads better at the head's full width than `beside` the host's widgets: in fewer rows, or without the
    /// break inside a word. Never where it leaves out what `beside` says.
    fn is_better_than(&self, beside: &Self) -> bool {
        let is_shorter = self.galley.rows.len() < beside.galley.rows.len();
        let is_cut = self.galley.elided && !beside.galley.elided || beside.said && !self.said;
        !is_cut && (is_shorter || beside.breaks_a_word() && !self.breaks_a_word())
    }
}

/// The height of a row of the lines' text.
fn line_height(painter: &Painter, theme: &Theme) -> f32 {
    painter.layout_no_wrap("0".to_owned(), theme.tick_font(), theme.colors.ink3).size().y
}

/// The state's words in its ink, then the lane's facts of `head`, over at most `room` lines from line `first`: cut at the end of
/// the last, and then whole in `out`. How many lines they took, one left to the host's widgets among them.
///
/// Beside the host's widgets where they read as well there, else from the next line on at the full width.
fn facts(
    painter: &Painter,
    theme: &Theme,
    (first, room): (u8, u8),
    (words, head): (Option<(&str, HeadState)>, &LaneHead<'_>),
    out: &mut PaintedHead,
) -> u8 {
    let Some(row) = line(&out.grid, first, head.extras) else { return 0 };
    let lay = |row: Rect, room: u8| Laid::new(painter, theme, (row, room), (words, head.facts));
    let beside = lay(row, room);
    let shares = first == 0 && matches!(head.extras, Some(ExtrasAt::Under(_)));
    let next = out.grid.line(first + 1).filter(|_| shares && room > 1 && beside.galley.rows.len() > 1);
    let under = next.map(|row| lay(row, room - 1)).filter(|under| under.is_better_than(&beside));
    let (laid, skipped) = under.map_or((beside, 0), |under| (under, 1));
    let room = room - skipped;
    let Laid { row, galley, full, said } = laid;
    let at = pos2(row.left(), row.top() + ((LINE_PX - line_height(painter, theme)) / 2.0).round());
    let rect = Rect::from_min_size(at, galley.size());
    out.facts = said.then_some(rect);
    if galley.elided {
        // a row keeps the space it broke at, and one broken inside a word has none
        let shown = galley.rows.iter().map(|r| r.text().replace(BOUND_SPACE, " ")).collect::<String>();
        out.cuts.push(Cut { rect, shown, full });
    }
    painter.galley(at, galley, theme.colors.ink3);
    let took = (1..room).find(|n| rect.height() <= f32::from(n - 1) * LINE_STEP_PX + LINE_PX).unwrap_or(room);
    skipped + took
}

/// A heat map's colours from its lowest to its highest level in `row`, between their words.
fn paint_legend(painter: &Painter, theme: &Theme, row: Rect, (lo, hi, map): (&str, &str, ColourMap)) {
    let font = theme.tick_font();
    let y = row.center().y;
    let from = painter.text(pos2(row.left(), y), Align2::LEFT_CENTER, lo, font.clone(), theme.colors.ink3);
    let to = painter.text(pos2(row.right() - PART_GAP_PX, y), Align2::RIGHT_CENTER, hi, font, theme.colors.ink3);
    let strip = Rect::from_min_max(pos2(from.right() + PART_GAP_PX, y - 3.0), pos2(to.left() - PART_GAP_PX, y + 3.0));
    if !strip.is_positive() {
        return;
    }
    let step = strip.width() / f32::from(LEGEND_STEPS);
    for k in 0..LEGEND_STEPS {
        let share = (f64::from(k) + 0.5) / f64::from(LEGEND_STEPS);
        let Some([r, g, b]) = map.colour(share) else { continue };
        let x = strip.left() + f32::from(k) * step;
        // each a little over the next, so no seam shows
        let cell = Rect::from_min_max(pos2(x, strip.top()), pos2((x + step + 0.5).min(strip.right()), strip.bottom()));
        painter.rect_filled(cell, 0.0, Color32::from_rgb(r, g, b));
    }
}

/// How much the chips say.
#[derive(Clone, Copy, PartialEq)]
enum ChipForm {
    /// Names, each with room for its value.
    Values(f32),
    Names,
    Colours,
}

impl ChipForm {
    /// The width of a chip whose name is `name` wide.
    fn width(self, name: f32) -> f32 {
        let bare = SWATCH_PX + 2.0 * CHIP_PAD_PX;
        match self {
            Self::Colours => bare,
            Self::Names => bare + name + CHIP_PAD_PX,
            Self::Values(v) => bare + name + v + 2.0 * CHIP_PAD_PX,
        }
    }
}

/// Where chips `names` wide go in `form`, in lines of `room`: each one's line and its start. As many as fit before line
/// `last`; the first line starts `indent` in.
fn flow(names: &[f32], form: ChipForm, (room, indent): (f32, f32), last: u8) -> Vec<(u8, f32)> {
    let mut out = Vec::with_capacity(names.len());
    let (mut k, mut x) = (0, indent);
    for name in names {
        let wide = form.width(*name);
        if x + wide > room + 0.5 {
            (k, x) = (k + 1, 0.0);
            if k >= last || wide > room + 0.5 {
                break;
            }
        }
        out.push((k, x));
        x += wide + PART_GAP_PX;
    }
    out
}

/// The longest form `chips` fit in before line `last`: in one line where the values have room, else over several.
fn chip_form(names: &[f32], values: bool, (room, indent): (f32, f32), last: u8) -> ChipForm {
    let count = names.iter().fold(0.0_f32, |n, _| n + 1.0);
    let named: f32 = names.iter().map(|n| ChipForm::Names.width(*n) + PART_GAP_PX).sum::<f32>() - PART_GAP_PX;
    let value = ((room - indent - named) / count - CHIP_PAD_PX).min(VALUE_ROOM_PX.1);
    if values && value >= VALUE_ROOM_PX.0 {
        return ChipForm::Values(value);
    }
    let fits = |f: ChipForm| flow(names, f, (room, indent), last).len() == names.len();
    let wrapped = ChipForm::Values(VALUE_WRAPPED_PX);
    if values && fits(wrapped) {
        wrapped
    } else if fits(ChipForm::Names) {
        ChipForm::Names
    } else {
        ChipForm::Colours
    }
}

/// Paints `chips` from `row`, the first line of `grid`, to before line `last`, all in the longest form that fits. The
/// last line they took and where its next part starts.
fn chips(
    painter: &Painter,
    theme: &Theme,
    chips: &[HeadChip<'_>],
    (grid, row, last): (&HeadGrid, Rect, u8),
    out: &mut PaintedHead,
) -> (u8, f32) {
    if chips.is_empty() {
        return (0, row.left());
    }
    let font = theme.tick_font();
    let c = &theme.colors;
    let left = grid.name.x;
    let names: Vec<f32> = chips
        .iter()
        .map(|k| painter.layout_no_wrap(k.name.to_owned(), font.clone(), c.ink).size().x)
        .collect();
    let room = (row.right() - left, row.left() - left);
    let form = chip_form(&names, chips.iter().any(|k| k.keeps_room || !k.value.is_empty()), room, last);
    let mut end = (0, row.left());
    for (n, ((chip, name_w), (k, x))) in chips.iter().zip(&names).zip(flow(&names, form, room, last)).enumerate() {
        let Some(line) = grid.line(k) else { break };
        let ink = if chip.drawn { c.ink } else { c.ink3 };
        let r = Rect::from_min_size(pos2(left + x, line.top()), vec2(form.width(*name_w), line.height()));
        let edge = Stroke::new(theme.sizes.hairline_px, if chip.active { c.accent } else { c.ink4 });
        painter.rect(r, theme.sizes.corner_px, c.bg, edge, StrokeKind::Inside);
        let y = r.center().y;
        let swatch = Rect::from_center_size(pos2(r.left() + CHIP_PAD_PX + SWATCH_PX / 2.0, y), vec2(SWATCH_PX, SWATCH_PX));
        painter.rect_filled(swatch, 1.0, if chip.drawn { chip.colour } else { c.ink4 });
        let text_x = swatch.right() + CHIP_PAD_PX;
        if form != ChipForm::Colours {
            painter.text(pos2(text_x, y), Align2::LEFT_CENTER, chip.name, font.clone(), ink);
        }
        if let ChipForm::Values(v) = form {
            let (t, _) = cut::fit(painter, chip.value, &font, v);
            painter.text(pos2(text_x + name_w + CHIP_PAD_PX, y), Align2::LEFT_CENTER, t, font.clone(), ink);
        }
        out.chips.push((n, r));
        end = (k, r.right() + PART_GAP_PX);
    }
    end
}
