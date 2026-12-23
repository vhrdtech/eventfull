//! The card over something that is held against another (TL-55): a measured value against the expected one, a run
//! against another, an item and the one that answers it.
//!
//! The host knows what belongs together, so it gives the parts: [Judged], [ComparedRuns], [Answered]. Each becomes a
//! [PairCard], whose numbers share one unit prefix and one count of decimals.

use eventfull_time::{Clock, Tick, TickSpan};

use super::text::apart;
use super::{CardClock, Mark, Tone, WhenText};
use crate::colour::LaneColour;
use crate::series::{DisplayUnit, LaneDigits};
use crate::time_text::{clock_time, duration_on};

/// When what a [PairCard] is about shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairTime {
    /// The point under the pointer, written as finely as the zoom tells points apart.
    At(Tick),
    /// An item, its start written in full, how long it lasts at the right.
    Item(TickSpan),
}

/// A row of a [PairCard].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairRow {
    /// What it is.
    pub name: String,
    /// Its value; a dash for none.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
    /// The colour of the lane, the run or the item it is of.
    pub mark: Mark,
}

/// What the card over something held against another says, a line each in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairCard {
    /// What is under the pointer.
    pub title: String,
    /// How it came out, or which run it is of; empty for neither.
    pub key: String,
    /// The outcome's colour.
    pub tone: Tone,
    /// When.
    pub time: PairTime,
    /// A line in words; empty for none.
    pub text: String,
    /// The two and what lies between them.
    pub rows: Vec<PairRow>,
}

/// A value against the one expected there, at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Judged<'a> {
    /// The signal.
    pub title: &'a str,
    /// The time of both values.
    pub at: Tick,
    /// The value measured and its lane's colour; NaN for none.
    pub measured: (f64, LaneColour),
    /// The value expected and its lane's colour; NaN for none.
    pub expected: (f64, LaneColour),
    /// How far the measured value may be from the expected one, where that is limited.
    pub limit: Option<f64>,
    /// The unit of them all.
    pub unit: DisplayUnit<'a>,
    /// The significant digits of the largest.
    pub digits: u8,
}

/// One of two runs compared, at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComparedRun<'a> {
    /// Its name: "run B".
    pub name: &'a str,
    /// Its value; NaN for none.
    pub value: f64,
    /// Its colour.
    pub colour: LaneColour,
}

/// A signal of two runs laid over each other, at one time.
#[derive(Debug, Clone, Copy)]
pub struct ComparedRuns<'a> {
    /// The signal.
    pub title: &'a str,
    /// The time on the view's clock.
    pub at: Tick,
    /// The run under the pointer.
    pub of: ComparedRun<'a>,
    /// The run it is held against.
    pub to: ComparedRun<'a>,
    /// That time as the run under the pointer counts it, where its clock is another.
    pub own: Option<(&'a Clock, Tick)>,
    /// The unit of both values.
    pub unit: DisplayUnit<'a>,
    /// The significant digits of the largest.
    pub digits: u8,
}

/// An item and the one it is linked to.
#[derive(Debug, Clone, Copy)]
pub struct Answered<'a> {
    /// The item under the pointer.
    pub title: &'a str,
    /// Its outcome in a word and that word's colour.
    pub outcome: Option<(&'a str, Tone)>,
    /// When it shows.
    pub time: TickSpan,
    /// How the two are linked: "answered by".
    pub link: &'a str,
    /// The other item and its colour.
    pub other: (&'a str, Mark),
    /// Where the other starts.
    pub other_at: Tick,
}

impl PairCard {
    /// The card of a value against the expected one: inside or outside its limit, the difference, the limit.
    pub fn judged(j: &Judged<'_>) -> Self {
        let ((measured, measured_colour), (expected, expected_colour)) = (j.measured, j.expected);
        let difference = measured - expected;
        let limit = j.limit.filter(|l| l.is_finite()).map(f64::abs);
        let numbers = Numbers::of(&[measured, expected, difference, limit.unwrap_or(f64::NAN)], (j.unit, j.digits));
        let mut rows = vec![
            numbers.row("measured", measured, Mark::Lane(measured_colour)),
            numbers.row("expected", expected, Mark::Lane(expected_colour)),
            numbers.row("difference", difference, Mark::None),
        ];
        rows.extend(limit.map(|l| {
            let mut row = numbers.row("limit", l, Mark::None);
            row.value.insert(0, '\u{b1}');
            row
        }));
        // a difference of the limit itself is inside it, whatever the subtraction rounds
        let slack = 4.0 * f64::EPSILON * measured.abs().max(expected.abs());
        let (key, tone) = match limit {
            Some(l) if difference.abs() > l + slack => ("outside", Tone::Error),
            Some(_) if difference.is_finite() => ("inside", Tone::Plain),
            _ => ("", Tone::Plain),
        };
        Self {
            title: j.title.to_owned(),
            key: key.to_owned(),
            tone,
            time: PairTime::At(j.at),
            text: String::new(),
            rows,
        }
    }

    /// The card of two runs compared: the value of each, how far the one under the pointer is from the other, and the
    /// time in its own run.
    pub fn compared(c: &ComparedRuns<'_>) -> Self {
        let difference = c.of.value - c.to.value;
        let numbers = Numbers::of(&[c.of.value, c.to.value, difference], (c.unit, c.digits));
        let between = format!("{} \u{2212} {}", c.of.name, c.to.name);
        Self {
            title: c.title.to_owned(),
            key: c.of.name.to_owned(),
            tone: Tone::Plain,
            time: PairTime::At(c.at),
            text: c
                .own
                .map(|(clock, at)| format!("{} in {}'s own time", clock_time(clock, at, None), c.of.name))
                .unwrap_or_default(),
            rows: vec![
                numbers.row(c.of.name, c.of.value, Mark::Lane(c.of.colour)),
                numbers.row(c.to.name, c.to.value, Mark::Lane(c.to.colour)),
                numbers.row(&between, difference, Mark::None),
            ],
        }
    }

    /// The card of an item linked to another, both on `clock`: how they are linked, and how long from the start of the
    /// one to the start of the other.
    pub fn answered(a: &Answered<'_>, clock: &Clock) -> Self {
        let ticks = i128::from(a.other_at.0) - i128::from(a.time.start().0);
        let (value, unit) = apart(duration_on(clock, ticks.abs()).to_string());
        let (key, tone) = a.outcome.unwrap_or_default();
        Self {
            title: a.title.to_owned(),
            key: key.to_owned(),
            tone,
            time: PairTime::Item(a.time),
            text: String::new(),
            rows: vec![
                PairRow {
                    name: a.link.to_owned(),
                    value: a.other.0.to_owned(),
                    unit: String::new(),
                    mark: a.other.1,
                },
                PairRow {
                    name: if ticks < 0 { "before" } else { "after" }.to_owned(),
                    value,
                    unit,
                    mark: Mark::None,
                },
            ],
        }
    }
}

impl CardClock<'_> {
    /// The time line of a [PairCard].
    pub fn pair(&self, t: PairTime) -> WhenText {
        match t {
            PairTime::Item(t) => self.item(t),
            PairTime::At(t) => WhenText {
                when: clock_time(self.clock, t, self.point).to_string(),
                lasts: None,
            },
        }
    }
}

/// How a card writes numbers that are read against each other: in one prefix, to one decimal.
struct Numbers<'a> {
    digits: LaneDigits,
    unit: DisplayUnit<'a>,
}

impl<'a> Numbers<'a> {
    /// For `values` in `unit`, those that are finite, with that many significant digits of the largest.
    fn of(values: &[f64], (unit, digits): (DisplayUnit<'a>, u8)) -> Self {
        let finite = || values.iter().copied().filter(|v| v.is_finite());
        let ends = finite().reduce(f64::min).zip(finite().reduce(f64::max)).unwrap_or((0.0, 0.0));
        Self { digits: LaneDigits::of_span(ends, None, digits, unit), unit }
    }

    /// The row `name` of `v`, a dash where there is no value.
    fn row(&self, name: &str, v: f64, mark: Mark) -> PairRow {
        PairRow {
            name: name.to_owned(),
            // the card aligns the numbers itself
            value: self.digits.number_shown(v, self.unit).to_string().trim().to_owned(),
            unit: if v.is_finite() {
                self.digits.unit_alone(self.unit).to_string()
            } else {
                String::new()
            },
            mark,
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;

    use super::*;

    const MEASURED: LaneColour = LaneColour::palette(0);
    const EXPECTED: LaneColour = LaneColour::palette(1);

    /// A clock of microseconds.
    fn clock() -> Clock {
        let rate = Rate::new(Magnitude::ratio(1_000_000, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock")
    }

    fn judged(measured: f64, limit: Option<f64>) -> PairCard {
        PairCard::judged(&Judged {
            title: "v.out",
            at: Tick(5),
            measured: (measured, MEASURED),
            expected: (5.0, EXPECTED),
            limit,
            unit: "V".into(),
            digits: 3,
        })
    }

    fn rows(c: &PairCard) -> Vec<(&str, &str, &str)> {
        c.rows.iter().map(|r| (r.name.as_str(), r.value.as_str(), r.unit.as_str())).collect()
    }

    /// T25: a measured value outside its limit says so in the error's colour, every number to the same decimal.
    #[test]
    fn a_value_is_judged_against_its_limit() {
        let c = judged(4.71, Some(0.2));
        assert_eq!((c.key.as_str(), c.tone), ("outside", Tone::Error));
        assert_eq!(
            rows(&c),
            [
                ("measured", "4.71", "V"),
                ("expected", "5.00", "V"),
                ("difference", "\u{2212}0.29", "V"),
                ("limit", "\u{b1}0.20", "V"),
            ]
        );
        let marks: Vec<Mark> = c.rows.iter().take(2).map(|r| r.mark).collect();
        assert_eq!(marks, [Mark::Lane(MEASURED), Mark::Lane(EXPECTED)]);
        let c = judged(5.2, Some(0.2));
        assert_eq!((c.key.as_str(), c.tone), ("inside", Tone::Plain), "at the limit itself");
        let c = judged(4.71, None);
        assert_eq!((c.key.as_str(), c.rows.len()), ("", 3), "nothing to judge by without a limit");
    }

    /// T25: a value that is missing is a dash, and nothing is said of its limit.
    #[test]
    fn a_missing_value_is_a_dash() {
        let c = judged(f64::NAN, Some(0.2));
        assert_eq!(c.key, "");
        let dash = LaneDigits::of_value(1.0, 3, "").value_text(f64::NAN, "").trim().to_owned();
        let said = rows(&c);
        let [measured, expected, difference, ..] = said[..] else {
            panic!("three rows: {said:?}")
        };
        assert_eq!(measured, ("measured", dash.as_str(), ""));
        assert_eq!(difference, ("difference", dash.as_str(), ""));
        assert_eq!(expected.1, "5.00");
    }

    /// T25: the run under the pointer comes first, then the other, then how far apart; its own time is a line of its own.
    #[test]
    fn two_runs_are_compared() {
        let run = |name, value, index| ComparedRun { name, value, colour: LaneColour::palette(index) };
        let own = clock();
        let runs = ComparedRuns {
            title: "torque",
            at: Tick(5),
            of: run("run B", -2.88, 3),
            to: run("run A", -3.2, 0),
            own: Some((&own, Tick(41_225_100))),
            unit: "V".into(),
            digits: 3,
        };
        let c = PairCard::compared(&runs);
        assert_eq!(
            rows(&c),
            [
                ("run B", "\u{2212}2.88", "V"),
                ("run A", "\u{2212}3.20", "V"),
                ("run B \u{2212} run A", "0.32", "V"),
            ]
        );
        assert_eq!(c.key, "run B");
        assert_eq!(c.text, format!("{} in run B's own time", clock_time(&own, Tick(41_225_100), None)));
        assert_eq!(PairCard::compared(&ComparedRuns { own: None, ..runs }).text, "", "one clock for both");
    }

    /// T25: an item names the one that answers it and how long that took from start to start, or how long before it was.
    #[test]
    fn an_item_names_its_answer() {
        let of = |other_at| {
            let a = Answered {
                title: "read 12",
                outcome: Some(("ok", Tone::Plain)),
                time: TickSpan::new(Tick(1_000), Tick(1_400)).expect("ordered"),
                link: "answered by",
                other: ("ok 12", Mark::Category(2)),
                other_at: Tick(other_at),
            };
            PairCard::answered(&a, &clock())
        };
        let c = of(2_310);
        assert_eq!((c.title.as_str(), c.key.as_str()), ("read 12", "ok"));
        assert_eq!(rows(&c), [("answered by", "ok 12", ""), ("after", "1.31", "ms")]);
        assert_eq!(c.rows.first().map(|r| r.mark), Some(Mark::Category(2)));
        assert_eq!(rows(&of(500)).get(1), Some(&("before", "500", "\u{b5}s")));
    }
}
