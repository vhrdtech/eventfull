//! A card's times, distances and numbers as texts: exact first, as a card stands still (TL-55).

use eventfull_time::{Clock, FloatSecs, Moment, Tick, TickSpan};

use super::{LastOfKind, Row};
use crate::moments::MomentSpan;
use crate::no_data::Near;
use crate::time_text::{TimeText, clock_time, duration_exact, duration_on};

/// The clock a card's ticks count, and how finely it tells a point in time.
#[derive(Debug, Clone, Copy)]
pub struct CardClock<'a> {
    /// The clock.
    pub clock: &'a Clock,
    /// The time a point of the screen covers, which sets the digits of a point in time; none writes it exactly.
    pub point: Option<FloatSecs>,
}

/// A card's time line: when, and at the right how long.
#[derive(Debug, Clone)]
pub struct WhenText {
    /// The start of an item; the point or both ends of a stretch.
    pub when: String,
    /// How long it lasts; none for an instant and for a stretch with an open end.
    pub lasts: Option<TimeText>,
}

/// How far a card's time is from something, as a card says it: the length, then what it is measured from.
#[derive(Debug, Clone, Copy)]
pub struct Distance<'a> {
    /// The length: with its sign, unless `side` says it.
    pub length: TimeText,
    /// `after` or `before`, or `last` for the last item of a kind; empty for the cursor.
    pub side: &'static str,
    /// What it is measured from.
    pub from: &'a str,
}

impl CardClock<'_> {
    /// The time line of an item over `t`: its own start in full, and its duration.
    pub fn item(&self, t: TickSpan) -> WhenText {
        WhenText {
            when: clock_time(self.clock, t.start(), None).to_string(),
            lasts: self.length(t),
        }
    }

    /// The time line of the exact point `m`: [Self::item] of a tick, else to what a point of the screen tells apart.
    pub fn moment(&self, m: Moment) -> WhenText {
        match m.tick() {
            Some(t) => WhenText { when: self.item(TickSpan::instant(t)).when, lasts: None },
            None => WhenText {
                when: clock_time(self.clock, m, self.point).to_string(),
                lasts: None,
            },
        }
    }

    /// [Self::stretch] of a stretch whose ends may lie between ticks.
    pub fn stretch_moments(&self, t: MomentSpan) -> WhenText {
        if let Some(whole) = t.whole() {
            return self.stretch(whole);
        }
        let time = |m: Moment| clock_time(self.clock, m, self.point);
        let when = if t.is_instant() {
            time(t.start()).to_string()
        } else {
            format!("{} \u{2026} {}", time(t.start()), time(t.end()))
        };
        let lasts = (!t.is_instant()).then(|| t.length().ok()).flatten();
        WhenText {
            when,
            lasts: lasts.map(|d| duration_exact(self.clock, d, self.point)),
        }
    }

    /// The time line of a point or a stretch `t`, an end at the first or last tick open: "0:03.4", "0:03.1 … 0:03.7",
    /// "since 0:03.1".
    pub fn stretch(&self, t: TickSpan) -> WhenText {
        let time = |t: Tick| clock_time(self.clock, t, self.point);
        let (a, b) = (t.start(), t.end());
        let when = match (a.0 == i64::MIN, b.0 == i64::MAX) {
            (true, true) => "over the whole track".to_owned(),
            (true, false) => format!("until {}", time(b)),
            (false, true) => format!("since {}", time(a)),
            (false, false) if a == b => time(a).to_string(),
            (false, false) => format!("{} \u{2026} {}", time(a), time(b)),
        };
        WhenText { when, lasts: self.length(t) }
    }

    /// How long `t` is; none for an instant and where an end is open.
    fn length(&self, t: TickSpan) -> Option<TimeText> {
        let (a, b) = (t.start().0, t.end().0);
        (a != b && a != i64::MIN && b != i64::MAX).then(|| self.between(Tick(a), Tick(b)))
    }

    /// The exact length from `from` to `to`.
    fn between(&self, from: Tick, to: Tick) -> TimeText {
        duration_on(self.clock, i128::from(to.0) - i128::from(from.0))
    }

    /// How far an item's `start` is from the cursor and from the last item of its kind, each with its sign: plus after
    /// it, minus before it.
    pub fn distances<'t>(&self, start: Tick, cursor: Option<Moment>, last: Option<LastOfKind<'t>>) -> [Option<Distance<'t>>; 2] {
        [
            cursor
                .and_then(|c| self.length_from(c, start))
                .map(|length| Distance { length: length.distance(), side: "", from: "cursor" }),
            last.map(|l| Distance {
                length: self.between(l.at, start).distance(),
                side: "last",
                from: l.kind,
            }),
        ]
    }

    /// The length from `from` to the tick `to`, from the exact place.
    fn length_from(&self, from: Moment, to: Tick) -> Option<TimeText> {
        match from.tick() {
            Some(t) => Some(self.between(t, to)),
            None => Some(duration_exact(self.clock, Moment::at(to).checked_since(from).ok()?, self.point)),
        }
    }

    /// How far a point `at` without data is after the first of `around` and before the second.
    pub fn neighbours<'t>(&self, at: Tick, around: (Option<Near<'t>>, Option<Near<'t>>)) -> [Option<Distance<'t>>; 2] {
        [
            around.0.map(|n| Distance { length: self.between(n.at, at), side: "after", from: n.name }),
            around.1.map(|n| Distance { length: self.between(at, n.at), side: "before", from: n.name }),
        ]
    }
}

impl Row<'_> {
    /// Where the row's value has its decimal mark, or would have it: a card aligns its rows there. None for a value
    /// read from its left: a text, and a whole number without a unit, which counts or names something.
    pub fn decimal_mark(&self) -> Option<usize> {
        let mark = self.value.find('.');
        let number = is_number(self.value) && (mark.is_some() || !self.unit.is_empty());
        number.then(|| mark.unwrap_or(self.value.len()))
    }
}

/// The number and the unit of a length, whose last unit is apart: "3 min 20" and "s".
pub(super) fn apart(length: String) -> (String, String) {
    match length.rsplit_once(' ') {
        Some((value, unit)) => (value.to_owned(), unit.to_owned()),
        None => (length, String::new()),
    }
}

/// Whether `text` is one number as this crate writes them: "~", "±" and a sign, digits in groups, a decimal mark, an exponent.
fn is_number(text: &str) -> bool {
    let digits = text.trim_start_matches(['~', '\u{b1}', '+', '-', '\u{2212}']);
    let (number, exponent) = digits.split_once(['e', 'E']).map_or((digits, None), |(n, e)| (n, Some(e)));
    let grouped = |c: char| c.is_ascii_digit() || matches!(c, '\u{2009}' | '\u{2007}' | '\u{a0}' | '\u{202f}');
    let whole = |t: &str| t.contains(|c: char| c.is_ascii_digit()) && t.chars().all(grouped);
    let (int, decimals) = number.split_once('.').map_or((number, None), |(i, d)| (i, Some(d)));
    whole(int) && decimals.is_none_or(whole) && exponent.is_none_or(|e| whole(e.trim_start_matches(['+', '-', '\u{2212}'])))
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;

    use super::*;
    use crate::card::Mark;

    /// A clock of `per_s` ticks a second from zero.
    fn clock(per_s: u64) -> Clock {
        let rate = Rate::new(Magnitude::ratio(per_s, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock")
    }

    fn span(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a), Tick(b)).expect("ordered")
    }

    fn said(d: [Option<Distance<'_>>; 2]) -> Vec<String> {
        d.into_iter().flatten().map(|d| format!("{}|{}|{}", d.length, d.side, d.from)).collect()
    }

    /// Q264: an item's start is written in full whatever the zoom, its duration beside it; an instant has none.
    #[test]
    fn an_item_s_start_is_in_full_and_its_duration_apart() {
        let clock = clock(1_000_000);
        let on = CardClock { clock: &clock, point: Some(FloatSecs::of(0.01)) };
        let t = on.item(span(3_400_120, 3_400_166));
        assert!(t.when.ends_with("03.400\u{2009}120"), "{}", t.when);
        assert_eq!(t.lasts.map(|l| l.to_string()).as_deref(), Some("46 \u{b5}s"));
        assert!(on.item(span(5, 5)).lasts.is_none(), "an instant");
        let point = on.stretch(span(3_400_120, 3_400_120)).when;
        assert!(point.len() < t.when.len(), "a point only as finely as the zoom tells apart: {point}");
    }

    /// TL-325: a stretch says both ends and its length, an open end in words and without a length.
    #[test]
    fn a_stretch_says_its_ends_and_open_ones_in_words() {
        let clock = clock(1_000);
        let on = CardClock { clock: &clock, point: None };
        let at = |t: i64| clock_time(&clock, Tick(t), None).to_string();
        let both = on.stretch(span(500, 1_500));
        assert_eq!(both.when, format!("{} \u{2026} {}", at(500), at(1_500)));
        assert_eq!(both.lasts.map(|l| l.to_string()).as_deref(), Some("1 s"));
        for (t, when) in [
            (span(500, i64::MAX), format!("since {}", at(500))),
            (span(i64::MIN, 500), format!("until {}", at(500))),
            (span(i64::MIN, i64::MAX), "over the whole track".to_owned()),
        ] {
            let got = on.stretch(t);
            assert_eq!((got.when, got.lasts.is_none()), (when, true));
        }
    }

    /// Q264: a distance has its sign, then what it is measured from; one of the two is left out where it is not known.
    #[test]
    fn a_distance_has_its_sign_and_what_it_is_measured_from() {
        let clock = clock(1_000_000);
        let on = CardClock { clock: &clock, point: None };
        let last = Some(LastOfKind { kind: "0x123", at: Tick(990_000) });
        assert_eq!(
            said(on.distances(Tick(1_000_000), Some(Moment::at(Tick(998_800))), last)),
            ["+1.2 ms||cursor", "+10 ms|last|0x123"]
        );
        assert_eq!(
            said(on.distances(Tick(1_000), Some(Moment::at(Tick(3_700))), None)),
            ["\u{2212}2.7 ms||cursor"],
            "before it"
        );
        assert_eq!(said(on.distances(Tick(7), Some(Moment::at(Tick(7))), None)), ["0 s||cursor"], "at it");
        assert_eq!(
            on.distances(Tick(i64::MAX), Some(Moment::at(Tick(i64::MIN))), None).iter().flatten().count(),
            1,
            "the furthest"
        );
    }

    /// TL-325: a point without data is so long after one neighbour and before the other.
    #[test]
    fn a_point_lies_between_its_neighbours() {
        let clock = clock(1_000_000);
        let on = CardClock { clock: &clock, point: None };
        let near = |name, at| Some(Near { name, at: Tick(at) });
        let got = on.neighbours(Tick(2_000), (near("READY", 800), near("T=21.4", 2_900)));
        assert_eq!(said(got), ["1.2 ms|after|READY", "900 \u{b5}s|before|T=21.4"]);
    }

    /// TL-144: numbers align on their decimal mark, one without decimals where it would stand; texts and bare whole
    /// numbers are read from the left.
    #[test]
    fn numbers_align_on_their_decimal_mark_and_texts_do_not() {
        for (value, unit, mark) in [
            ("412.50", "rpm", Some(3)),
            ("\u{2212}3.20", "N·m", Some(4)),
            ("~1\u{2009}187.5", "Hz", Some(8)),
            ("0.482", "", Some(1)),
            ("8", "B", Some(1)),
            ("1.5e\u{2212}9", "A", Some(1)),
            ("2", "", None),
            ("0x1F", "", None),
            ("10.2.3", "", None),
            ("1.e", "V", None),
            ("03 00 10", "", None),
            ("bits 0–5", "", None),
            ("", "V", None),
            ("\u{2212}", "V", None),
        ] {
            let row = Row { heading: None, name: "n", value, unit, mark: Mark::None };
            assert_eq!(row.decimal_mark(), mark, "{value:?} {unit:?}");
        }
    }
}
