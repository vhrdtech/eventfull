//! The pointer's time on the ruler (TL-350): a tag over the hover line in the ruler's own form, with the digits the zoom
//! can tell apart, how far the cursor is, and the time on the clock of the lanes under the pointer.

use eventfull_time::{Clock, ClockOrigin, Moment, Tick};

use super::{
    APPROX, DateStyle, EXACT_DIGITS_MAX, FLAG_LOOP, FLAG_PAD, FLAG_PAD_V, Instant, LINE_PX, LabelFit, RulerLayout, RulerStyle, Scale,
    WallShape, dmy_label, fmt_seconds, fmt_wall, past_lead, utc_instant, wrap,
};
use crate::axis::{Orientation, TimeAxis};
use crate::exact::{Grid, div_round};
use crate::time_text::{Fineness, HeldLength};

/// Between the pointer's time and its distance from the cursor, in points.
pub const BESIDE_GAP: f64 = 6.0;
/// The room the pointer's tag keeps from the cursor's flag, in points.
const FLAG_GAP: f64 = 2.0;
/// Seconds a point from which a time names the minute, and the day on a calendar.
const MINUTE_PX: f64 = 60.0;
const DAY_PX: f64 = 86_400.0;

/// The pointer's time on a ruler.
#[derive(Debug, Clone, PartialEq)]
pub struct PointerTag {
    /// Points along the axis of the pointer.
    pub along: f64,
    /// Points along the axis where the tag starts.
    pub along0: f64,
    /// Points along the axis where it ends.
    pub along1: f64,
    /// The pointer's time, in lines where time runs down and one is too narrow.
    pub text: String,
    /// How far it is from the cursor while that is in view: "+2.484 ms".
    pub beside: Option<String>,
    /// The time on the clock of the lanes under the pointer, under the first.
    pub second: Option<ClockTag>,
}

/// The pointer's time on a second clock.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockTag {
    /// Points along the axis where the tag starts.
    pub along0: f64,
    /// Points along the axis where it ends.
    pub along1: f64,
    /// The clock's name and its time: "device 81.224 8 s".
    pub text: String,
}

/// Where the pointer is, and what its time is written with.
#[derive(Debug, Clone, Copy)]
pub struct Pointed<'a> {
    /// Points along the axis.
    pub along: f64,
    /// The ruler's clock.
    pub clock: &'a Clock,
    /// The cursor's exact place.
    pub cursor: Option<Moment>,
    /// Where the skimmer is ([ViewState::free_moment](crate::ViewState::free_moment)): the tag says it where it lies
    /// between two ticks, else the time under `along`.
    pub skim: Option<Moment>,
    /// How dates read.
    pub date: DateStyle,
    /// The UTC of the clock's tick 0 ([RulerInput::wall_zero](super::RulerInput::wall_zero)).
    pub wall_zero: Option<Tick>,
    /// The clock of the lanes under the pointer and their axis, where it is not the ruler's.
    pub second: Option<(&'a Clock, &'a TimeAxis)>,
}

impl RulerLayout {
    /// Puts the pointer's time on the ruler laid out over `axis` and leaves out the labels that would lie under it.
    pub fn point_at(&mut self, axis: &TimeAxis, p: &Pointed<'_>, fit: &LabelFit<'_>) {
        let g = axis.grid();
        // on the axis' grid, to its nearest unit
        let skim = p.skim.filter(|m| m.tick().is_none()).and_then(|m| g.moment(m)).and_then(|s| {
            let scale = s.grid.per_s() / g.per_s();
            Some(g.from_units(div_round(s.grid.units(s.at)?, scale).0))
        });
        let t = skim.unwrap_or_else(|| axis.instant_floor(axis.offset_at(p.along)));
        let text = self.time_text(t, (g, axis.s_per_px()), p, fit);
        // the cursor's flag stands on the ruler while the cursor is in view
        let cursor = p.cursor.filter(|_| self.cursor.is_some());
        let beside = cursor.and_then(|c| from_cursor((g, c), t, digits(axis.s_per_px(), g)));
        let half = self.half(&text, beside.as_deref(), fit);
        let len = axis.len_px();
        let (along0, along1) = beside_flag((p.along, half), len, self.flag_reach(len, fit));
        let second = p.second.map(|(clock, own)| {
            let (g, t) = (own.grid(), own.instant_floor(own.offset_at(p.along)));
            let time = fmt_seconds(t, g, digits(own.s_per_px(), g));
            let text = format!("{} {}", clock.label(), time.trim_start_matches(APPROX));
            self.under(text, (f64::midpoint(along0, along1), along1), len, fit)
        });
        let tag = PointerTag { along: p.along, along0, along1, text, beside, second };
        self.uncover(&tag, fit);
        self.pointer = Some(tag);
    }

    /// The wall time of `t` as the ruler writes its times, down to what `s_per_px` seconds a point tell apart.
    fn time_text(&self, t: Instant, (g, s_per_px): (&Grid, f64), p: &Pointed<'_>, fit: &LabelFit<'_>) -> String {
        let utc = p.wall_zero.map(|ns| utc_instant(g, ns));
        let calendar = utc.is_some() || p.clock.origin() == ClockOrigin::UnixEpoch;
        let t = utc.map_or(t, |zero| g.add(t, zero));
        let shape = if calendar && s_per_px >= DAY_PX {
            WallShape::Day
        } else if s_per_px >= MINUTE_PX {
            WallShape::Minutes
        } else {
            WallShape::Fraction(digits(s_per_px, g))
        };
        let written = |shape: WallShape| {
            let text = fmt_wall(t, g, shape, calendar);
            // a time read off a point is as exact as the point: no mark of rounding
            let text = text.trim_start_matches(APPROX);
            if calendar && p.date == DateStyle::DayMonthYear {
                dmy_label("", text)
            } else {
                text.to_owned()
            }
        };
        let full = written(shape);
        let head = self.prefix.trim_start_matches(APPROX);
        if fit.orientation == Orientation::Vertical {
            let text = past_lead(&full, head).filter(|rest| !rest.is_empty()).unwrap_or(full);
            let room = fit.px(self.style.flag_room_v() - FLAG_PAD);
            return wrap(&text, &|l| (fit.width)(l, true) <= room, true);
        }
        let date = format!("{} ", written(WallShape::Day));
        if calendar && head.starts_with(&date) {
            past_lead(&full, &date).unwrap_or(full)
        } else {
            full
        }
    }

    /// Half the extent along the axis of a tag with `text` and `beside`.
    fn half(&self, text: &str, beside: Option<&str>, fit: &LabelFit<'_>) -> f64 {
        let (gap, pad) = match self.orientation {
            Orientation::Horizontal => (fit.px(BESIDE_GAP), fit.px(FLAG_PAD)),
            Orientation::Vertical => (0.0, 2.0 * fit.px(FLAG_PAD_V)),
        };
        let beside = beside.map_or(0.0, |b| gap + fit.size(b, false));
        (fit.size(text, true) + beside + pad) / 2.0
    }

    /// Where the cursor's flag stands along the axis.
    fn flag_reach(&self, len: f64, fit: &LabelFit<'_>) -> Option<(f64, f64)> {
        let flag = self.cursor.as_ref()?;
        let half = self.half(&flag.text, None, fit);
        if self.orientation == Orientation::Vertical {
            return Some((flag.along - half, flag.along + half));
        }
        let half = half + if flag.looping { fit.px(FLAG_LOOP) / 2.0 } else { 0.0 };
        let at = flag.along.clamp(half, (len - half).max(half));
        Some((at - half, at + half))
    }

    /// The second clock's tag: under the first at `middle` where time runs across, after its end where it runs down.
    fn under(&self, text: String, (middle, end): (f64, f64), len: f64, fit: &LabelFit<'_>) -> ClockTag {
        let (text, half) = match self.orientation {
            Orientation::Horizontal => {
                let half = f64::midpoint(fit.size(&text, false), fit.px(FLAG_PAD));
                (text, half)
            }
            Orientation::Vertical => {
                let room = fit.px(self.style.flag_room_v() - FLAG_PAD);
                let text = wrap(&text, &|l| (fit.width)(l, false) <= room, true);
                let half = fit.size(&text, false) / 2.0 + fit.px(FLAG_PAD_V);
                (text, half)
            }
        };
        let at = match self.orientation {
            Orientation::Horizontal => middle.clamp(half, (len - half).max(half)),
            Orientation::Vertical => end + half,
        };
        ClockTag { along0: at - half, along1: at + half, text }
    }

    /// Leaves out the labels under `tag`: time across, the wall times under the first line and the offsets under the
    /// second; time down, both beside either.
    fn uncover(&mut self, tag: &PointerTag, fit: &LabelFit<'_>) {
        let first = (tag.along0, tag.along1);
        let second = tag.second.as_ref().map(|s| (s.along0, s.along1));
        let across = self.orientation == Orientation::Horizontal;
        // the compact ruler's wall time and offset stand as two lines around one tick
        let pair = !across && self.style.known() == RulerStyle::Compact;
        self.labels.retain(|l| {
            let half = if pair { fit.px(LINE_PX) } else { fit.size(&l.text, l.bold) / 2.0 };
            let under = |(a, b): (f64, f64)| l.along + half > a && l.along - half < b;
            let (by_first, by_second) = (!across || l.scale == Scale::Wall, !across || l.scale == Scale::Offset);
            !(by_first && under(first) || by_second && second.is_some_and(under))
        });
    }
}

/// The decimals of a second that tell two points `s_per_px` seconds apart, as the hover card's time has them, down to
/// what the clock counts.
fn digits(s_per_px: f64, g: &Grid) -> u32 {
    let most = g.digits().min(EXACT_DIGITS_MAX);
    // a point of a round length keeps its digit whichever way its f64 was rounded
    (0..most).find(|d| 0.1f64.powf(f64::from(*d)) <= s_per_px * (1.0 + 1e-9)).unwrap_or(most)
}

/// [distance] from the cursor at `cursor` to `t` of `g`.
fn from_cursor((g, cursor): (&Grid, Moment), t: Instant, digits: u32) -> Option<String> {
    if let Some(tick) = cursor.tick() {
        return distance(g, (g.tick(tick), t), digits);
    }
    let c = g.moment(cursor)?;
    let t = c.grid.from_units(g.units(t)?.checked_mul(c.grid.per_s() / g.per_s())?);
    distance(&c.grid, (c.at, t), digits)
}

/// How far `t` is from the cursor, to `digits` decimals of a second, as wide at every distance of its unit.
fn distance(g: &Grid, (cursor, t): (Instant, Instant), digits: u32) -> Option<String> {
    let units = g.units(g.sub(t, cursor))?;
    let fine = Fineness::Decimals(u8::try_from(digits).ok()?);
    let shown = HeldLength::default().show_units(units, g.per_s(), fine).to_string();
    if units <= 0 {
        return Some(shown);
    }
    // the plus stands before the number, where a minus would
    let number = shown.find(|c: char| c.is_ascii_digit())?;
    let (lead, number) = shown.split_at(number);
    Some(format!("{lead}+{number}"))
}

/// The reach of a tag `2 * half` long at `along`, held to the axis and beside the cursor's flag where they would meet.
fn beside_flag((along, half): (f64, f64), len: f64, flag: Option<(f64, f64)>) -> (f64, f64) {
    let hold = |at: f64| at.clamp(half, (len - half).max(half));
    let at = hold(along);
    let meets = flag.filter(|(a, b)| at + half + FLAG_GAP > *a && at - half - FLAG_GAP < *b);
    let at = meets.map_or(at, |(a, b)| {
        let (before, after) = (a - FLAG_GAP - half, b + FLAG_GAP + half);
        let sides = if along < f64::midpoint(a, b) {
            [before, after]
        } else {
            [after, before]
        };
        sides.into_iter().find(|s| hold(*s) == *s).unwrap_or(at)
    });
    (at - half, at + half)
}
