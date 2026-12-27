//! The strip at a small lane's end with the lowest and highest value it shows: beside the line, never over it, and as wide
//! as the widest number of the span, so nothing moves while the values change.

use egui::{Align2, Color32, FontId, Painter, Rect, pos2};
use eventfull_time::Tick;
use eventfull_view::series::{Digits, DigitsFrom, DisplayUnit, LaneDigits, ValueRange};

use super::Extremes;
use super::names::Names;
use crate::theme::Theme;

/// Between the body and the strip, in points.
const GAP_PX: f32 = 4.0;
/// The least width of a body that shows a line, in points: with less room the numbers stand alone.
const BODY_MIN_PX: f32 = 16.0;
/// Between the two values where they stand in one row.
const TO: &str = " to ";

/// What the strip says and how wide it is.
#[derive(Debug, Default)]
pub(super) struct Strip {
    width_px: f32,
    /// When a number last needed that width.
    wide_at: Option<Tick>,
    lowest: String,
    highest: String,
    /// Both in one row; one of them where they read the same.
    both: String,
}

/// Where the parts of a lane lie.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Room {
    /// The line's; the whole lane where it gives way to the numbers.
    pub body: Rect,
    /// The two values'.
    pub strip: Rect,
    /// Whether the line has room beside them.
    pub has_line: bool,
    /// Whether the numbers have room.
    pub has_numbers: bool,
}

impl Default for Room {
    /// No room yet.
    fn default() -> Self {
        Self {
            body: Rect::ZERO,
            strip: Rect::ZERO,
            has_line: false,
            has_numbers: false,
        }
    }
}

/// How the two values stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rows {
    /// The highest at the top, the lowest at the bottom.
    Two,
    /// Beside each other.
    One,
}

fn rows(height: f32, line_px: f32) -> Rows {
    if height >= 2.0 * line_px { Rows::Two } else { Rows::One }
}

/// The height of a line of numbers, in points.
pub(super) fn line_px(painter: &Painter, theme: &Theme) -> f32 {
    painter.ctx().fonts_mut(|f| f.row_height(&theme.tick_font()))
}

fn width(painter: &Painter, text: String, font: FontId) -> f32 {
    painter.layout_no_wrap(text, font, Color32::PLACEHOLDER).size().x
}

impl Strip {
    /// The room of the parts of the lane `rect`, on whole pixels, its numbers `line_px` high.
    pub(super) fn room(&self, rect: Rect, (line_px, ppp): (f32, f32)) -> Room {
        let whole = Room {
            body: rect,
            strip: Rect::from_min_max(rect.right_top(), rect.right_bottom()),
            has_line: true,
            has_numbers: false,
        };
        if self.width_px == 0.0 {
            return whole;
        }
        let from = rect.right() - self.width_px;
        let strip = Rect::from_min_max(pos2(from, rect.top()), rect.right_bottom());
        let has_numbers = from >= rect.left() && rect.height() >= line_px;
        let end = ((from - GAP_PX) * ppp).floor() / ppp;
        if !has_numbers {
            return Room { has_line: false, ..whole };
        }
        if end - rect.left() < BODY_MIN_PX {
            return Room { strip, has_line: false, has_numbers, ..whole };
        }
        let body = Rect::from_min_max(rect.min, pos2(end, rect.bottom()));
        Room { body, strip, has_line: true, has_numbers }
    }

    /// Takes the lowest and highest value, on a lane over `range` in `unit`, in a frame at `at` whose window spans `ticks`.
    /// A value with a name is said by it. The strip gives up width only once nothing needed it for a whole span.
    pub(super) fn take(
        &mut self,
        (painter, theme): (&Painter, &Theme),
        (lowest, highest): (f64, f64),
        (range, unit, names): (ValueRange, DisplayUnit<'_>, Names<'_>),
        (height, at, ticks): (f32, Tick, i64),
    ) -> Extremes {
        let digits = LaneDigits::of_lane(range, (Digits::DEFAULT.get(), DigitsFrom::Span), unit);
        let font = theme.tick_font();
        let of = |text: &str| width(painter, text.to_owned(), font.clone());
        let (low_name, high_name) = (names.of(lowest), names.of(highest));
        let numbers = [(lowest, low_name), (highest, high_name)].into_iter().filter(|(_, name)| name.is_none());
        // the room of each value alone, and of the lower one where the unit stands once behind both
        let (mut alone, mut before) = (names.all().map(of).fold(0.0, f32::max), 0.0_f32);
        // where one of the two may be a name, the other keeps its unit
        let has_one_unit = !unit.is_empty() && names.all().next().is_none();
        for (value, _) in numbers {
            let text = digits.value_text(value, unit);
            for text in [widest(&text, unit), text] {
                alone = alone.max(of(&text));
                before = before.max(of(number(&text, has_one_unit)));
            }
        }
        let needed = match rows(height, line_px(painter, theme)) {
            Rows::Two => alone,
            Rows::One if has_one_unit => before + of(TO) + alone,
            Rows::One => alone + of(TO) + alone,
        };
        let is_over = self.wide_at.is_none_or(|t| at.0.saturating_sub(t.0) > ticks || at < t);
        if needed >= self.width_px || is_over {
            (self.width_px, self.wide_at) = (needed, Some(at));
        }
        let say = |value, name: Option<&str>| {
            let written = || digits.value_text(value, unit).trim().to_owned();
            name.map_or_else(written, str::to_owned)
        };
        (self.lowest, self.highest) = (say(lowest, low_name), say(highest, high_name));
        self.both = both(&self.lowest, &self.highest, has_one_unit);
        Extremes { lowest, highest, text: self.both.clone() }
    }

    /// Says nothing, its width kept: the window shows no value now.
    pub(super) fn clear(&mut self) {
        self.lowest.clear();
        self.highest.clear();
        self.both.clear();
    }

    /// Draws the two values in the strip of `room`: one label in its middle where they read the same.
    pub(super) fn paint(&self, painter: &Painter, theme: &Theme, room: &Room) {
        if self.highest.is_empty() {
            return;
        }
        let (r, font, ink) = (room.strip, theme.tick_font(), theme.colors.ink2);
        match rows(r.height(), line_px(painter, theme)) {
            Rows::Two if self.lowest != self.highest => {
                painter.text(r.right_top(), Align2::RIGHT_TOP, &self.highest, font.clone(), ink);
                painter.text(r.right_bottom(), Align2::RIGHT_BOTTOM, &self.lowest, font, ink);
            }
            Rows::One | Rows::Two => {
                painter.text(r.right_center(), Align2::RIGHT_CENTER, &self.both, font, ink);
            }
        }
    }
}

/// The two values in one row; a steady value once.
fn both(lowest: &str, highest: &str, has_one_unit: bool) -> String {
    if lowest == highest {
        return highest.to_owned();
    }
    format!("{}{TO}{highest}", number(lowest, has_one_unit))
}

/// `text` without its unit.
fn number(text: &str, has_unit: bool) -> &str {
    match text.rsplit_once(' ') {
        Some((number, _)) if has_unit => number,
        _ => text,
    }
}

/// The widest number of a lane's three digits in the unit of `text`, with its sign: a prefix keeps three digits before
/// or about the point, and a number without one may start with a zero before all three.
fn widest(text: &str, unit: DisplayUnit<'_>) -> String {
    if !unit.takes_prefix() || unit.is_empty() {
        let space = if unit.is_empty() { "" } else { " " };
        return format!("\u{2212}0.000{space}{}", unit.symbol());
    }
    let shown = text.rsplit_once(' ').map_or(unit.symbol(), |(_, unit)| unit);
    let prefix = if shown == unit.symbol() { "m" } else { "" };
    format!("\u{2212}00.0 {prefix}{shown}")
}

#[cfg(test)]
mod tests {
    use egui::vec2;

    use super::*;

    const LINE_PX: f32 = 12.0;

    fn room(width_px: f32, size: egui::Vec2) -> Room {
        let strip = Strip { width_px, ..Strip::default() };
        strip.room(Rect::from_min_size(pos2(10.0, 10.0), size), (LINE_PX, 1.0))
    }

    #[test]
    fn the_line_never_lies_under_the_numbers() {
        let r = room(50.0, vec2(236.0, 40.0));
        assert!(r.has_line && r.has_numbers);
        assert!(r.body.right() < r.strip.left());
    }

    #[test]
    fn the_line_gives_way_where_both_have_no_room() {
        let r = room(50.0, vec2(60.0, 40.0));
        assert!(!r.has_line && r.has_numbers);
        assert!(!room(50.0, vec2(40.0, 40.0)).has_numbers, "too narrow for the numbers");
        let flat = room(50.0, vec2(236.0, 8.0));
        assert!(!flat.has_numbers && !flat.has_line, "too flat for them");
    }

    #[test]
    fn two_values_that_read_the_same_are_said_once() {
        assert_eq!(both("69.0 mA", "69.0 mA", true), "69.0 mA");
        assert_eq!(both("68.9 mA", "69.0 mA", true), "68.9 to 69.0 mA");
        assert_eq!(both("low", "low", false), "low");
        assert_eq!(both("low", "high", false), "low to high");
    }

    #[test]
    fn a_unit_stands_once_behind_the_two_values() {
        assert_eq!(number("0.12 A", true), "0.12");
        assert_eq!(number("0.12", false), "0.12");
        let amperes = DisplayUnit::new("A", None);
        assert_eq!(widest("0.48 A", amperes), "\u{2212}00.0 mA");
        assert_eq!(widest("480 mA", amperes), "\u{2212}00.0 mA");
        assert_eq!(widest("4", DisplayUnit::default()), "\u{2212}0.000");
    }
}
