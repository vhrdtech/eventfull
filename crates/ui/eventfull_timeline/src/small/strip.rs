//! The strip at a small lane's end with the lowest and highest value it shows: beside the line, never over it, and as wide
//! as the widest number of the span, so nothing moves while the values change.

use egui::{Align2, Color32, FontId, Painter, Rect, pos2};
use eventfull_time::Tick;
use eventfull_view::series::{Digits, DigitsFrom, DisplayUnit, LaneDigits, ValueRange};

use super::Extremes;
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
    /// The strip gives up width only once no number needed it for a whole span.
    pub(super) fn take(
        &mut self,
        (painter, theme): (&Painter, &Theme),
        (lowest, highest): (f64, f64),
        (range, unit): (ValueRange, DisplayUnit<'_>),
        (height, at, ticks): (f32, Tick, i64),
    ) -> Extremes {
        let digits = LaneDigits::of_lane(range, (Digits::DEFAULT.get(), DigitsFrom::Span), unit);
        let (low, high) = (digits.value_text(lowest, unit), digits.value_text(highest, unit));
        let has_unit = !unit.is_empty();
        let font = theme.tick_font();
        let widest = widest(&high, unit);
        let of = |text: &str| width(painter, text.to_owned(), font.clone());
        let line = line_px(painter, theme);
        let needed = match rows(height, line) {
            Rows::Two => of(&low).max(of(&high)).max(of(&widest)),
            Rows::One => {
                let number = of(number(&low, has_unit)).max(of(number(&widest, has_unit)));
                number + of(TO) + of(&high).max(of(&widest))
            }
        };
        let is_over = self.wide_at.is_none_or(|t| at.0.saturating_sub(t.0) > ticks || at < t);
        if needed >= self.width_px || is_over {
            (self.width_px, self.wide_at) = (needed, Some(at));
        }
        self.lowest.clear();
        self.lowest.push_str(low.trim());
        self.highest.clear();
        self.highest.push_str(high.trim());
        Extremes {
            lowest,
            highest,
            text: format!("{}{TO}{}", number(&self.lowest, has_unit), self.highest),
        }
    }

    /// Says nothing, its width kept: the window shows no value now.
    pub(super) fn clear(&mut self) {
        self.lowest.clear();
        self.highest.clear();
    }

    /// Draws the two values in the strip of `room`.
    pub(super) fn paint(&self, painter: &Painter, theme: &Theme, room: &Room) {
        if self.highest.is_empty() {
            return;
        }
        let (r, font, ink) = (room.strip, theme.tick_font(), theme.colors.ink2);
        match rows(r.height(), line_px(painter, theme)) {
            Rows::Two => {
                painter.text(r.right_top(), Align2::RIGHT_TOP, &self.highest, font.clone(), ink);
                painter.text(r.right_bottom(), Align2::RIGHT_BOTTOM, &self.lowest, font, ink);
            }
            Rows::One => {
                // a number without a unit has no space to end at
                let has_unit = self.highest.contains(' ');
                let text = format!("{}{TO}{}", number(&self.lowest, has_unit), self.highest);
                painter.text(r.right_center(), Align2::RIGHT_CENTER, text, font, ink);
            }
        }
    }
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
    fn a_unit_stands_once_behind_the_two_values() {
        assert_eq!(number("0.12 A", true), "0.12");
        assert_eq!(number("0.12", false), "0.12");
        let amperes = DisplayUnit::new("A", None);
        assert_eq!(widest("0.48 A", amperes), "\u{2212}00.0 mA");
        assert_eq!(widest("480 mA", amperes), "\u{2212}00.0 mA");
        assert_eq!(widest("4", DisplayUnit::default()), "\u{2212}0.000");
    }
}
