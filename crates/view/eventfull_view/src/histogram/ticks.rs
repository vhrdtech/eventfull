//! The ticks of a chart's axis: round values as close as their numbers have room, fine lines between them, and one
//! prefix for the axis with the unit at its highest number.
//!
//! A log axis has numbers inside a decade too where they fit: from 2 to 8 it says "2", "3" and "5". One that spans more
//! than two decades writes each number with a prefix of its own, "100 Hz" and "10 kHz": in one prefix its low end would
//! be a row of zeros.

use super::plot::Axis;
use super::{Range, Scale};
use crate::series::{DisplayUnit, LaneDigits};

/// The most numbers an axis gets, however long it is.
pub const TICKS_MAX: usize = 40;
/// The least room between two fine lines, in points.
const FINE_APART_PX: f64 = 4.0;
/// The most round values looked at in one step of a search.
const VALUES_MAX: f64 = 4096.0;
/// The greatest whole number of steps an f64 tells from its neighbours.
const STEPS_MAX: f64 = 9.0e15;
/// How far past an end of its axis a round value still counts, as a share of a step or of the value.
const SLACK: f64 = 1e-9;
/// The greatest number of an axis over the least that share one prefix.
const ONE_PREFIX_RATIO_MAX: f64 = 100.5;
/// The decades of steps a search goes down through before it gives up.
const STEP_DECADES: i32 = 6;

/// The mantissas numbered on a log axis, the closest first; every decade has them all or none.
const NUMBERED: [&[f64]; 5] = [
    &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0],
    &[1.0, 2.0, 3.0, 5.0],
    &[1.0, 2.0, 5.0],
    &[1.0, 3.0],
    &[1.0],
];
/// The mantissas with a line on a log axis, the closest first.
const LINED: [&[f64]; 4] = [
    &[
        1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0, 7.5, 8.0, 8.5, 9.0, 9.5,
    ],
    &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0],
    &[1.0, 2.0, 5.0],
    &[1.0],
];
/// How many decades lie between two numbers where not every one has room.
const EVERY: [i32; 7] = [2, 3, 6, 12, 24, 60, 120];

/// Which way an axis lies: its numbers stand beside each other or above each other, which takes more or less room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lies {
    /// From the left to the right.
    Across,
    /// From the bottom to the top.
    Up,
}

impl Lies {
    /// The least room between two numbers, in points.
    pub fn apart_px(self) -> f64 {
        match self {
            Self::Across => 64.0,
            Self::Up => 28.0,
        }
    }
}

/// What an axis measures.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "one per axis and frame, on the stack")]
pub enum Measured<'u> {
    /// Values in a unit, or plain numbers for the empty one.
    In(DisplayUnit<'u>),
    /// Things counted: ticks at whole numbers alone.
    Counts,
}

/// The ticks of an axis, by value, rising.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisTicks {
    /// The numbered values, each with its text. The unit stands at the highest, or at each on an axis of many decades.
    pub main: Vec<(f64, String)>,
    /// The values between them with a fine line and no number.
    pub fine: Vec<f64>,
}

/// Round values and the step between them; None where they are the mantissas of decades.
struct Round {
    values: Vec<f64>,
    step: Option<Step>,
}

/// A step of 1, 2 or 5 times a power of ten.
#[derive(Clone, Copy)]
struct Step {
    mantissa: f64,
    exp10: i32,
}

impl Step {
    fn new(mantissa: f64, exp10: i32) -> Self {
        Self { mantissa, exp10 }
    }

    /// `count` steps, rounded once.
    fn times(self, count: f64) -> f64 {
        by_power(count * self.mantissa, self.exp10)
    }

    /// The steps that divide this one for fine lines, the closest first.
    fn parts(self) -> [Self; 2] {
        let below = self.exp10 - 1;
        match self.mantissa {
            5.0 => [Self::new(1.0, self.exp10); 2],
            2.0 => [Self::new(5.0, below), Self::new(1.0, self.exp10)],
            _ => [Self::new(2.0, below), Self::new(5.0, below)],
        }
    }
}

/// `v` times ten to `exp10`, as close as an f64 is to it: a negative power is no f64, its inverse is.
fn by_power(v: f64, exp10: i32) -> f64 {
    if exp10 < 0 { v / 10f64.powi(-exp10) } else { v * 10f64.powi(exp10) }
}

impl Axis {
    /// The ticks of an axis that lies as `lies` says: numbers no closer than [Lies::apart_px], two at least wherever the
    /// axis has two round values, and fine lines between them where those have room.
    pub fn ticks(&self, lies: Lies, measured: Measured<'_>) -> AxisTicks {
        let is_whole = measured == Measured::Counts;
        let main = match self.scale {
            Scale::Linear => self.stepped(lies.apart_px(), is_whole),
            Scale::Log => self.in_decades(lies.apart_px(), is_whole),
        };
        let mut fine = self.fine(&main, is_whole);
        let is_main = |v: f64| main.values.iter().any(|m| (m - v).abs() <= SLACK * v.abs());
        fine.retain(|v| !is_main(*v));
        let unit = match measured {
            Measured::In(unit) => unit,
            Measured::Counts => DisplayUnit::default(),
        };
        let texts = texts(&main, unit);
        AxisTicks { main: main.values.into_iter().zip(texts).collect(), fine }
    }

    /// The multiples of `step` on the axis; none where they are too many, or too close for an f64.
    fn multiples(&self, step: Step) -> Vec<f64> {
        let Range { lo, hi } = self.range;
        let size = step.times(1.0);
        let (first, last) = ((lo / size - SLACK).ceil(), (hi / size + SLACK).floor());
        if !(size > 0.0 && first.abs() < STEPS_MAX && last.abs() < STEPS_MAX && last - first < VALUES_MAX) {
            return Vec::new();
        }
        // at most VALUES_MAX, and a zero without a sign
        let count = (last - first + 1.0).max(0.0) as u32;
        (0..count).map(|k| step.times(first + f64::from(k)) + 0.0).collect()
    }

    /// `mantissas` of every `every`th decade on the axis.
    fn decades(&self, mantissas: &[f64], every: i32) -> Vec<f64> {
        let Range { lo, hi } = self.range;
        // the powers of ten of an f64: a few hundred
        let powers = lo.log10().floor() as i32..=hi.log10().ceil() as i32;
        let is_on = |v: &f64| lo * (1.0 - SLACK) <= *v && *v <= hi * (1.0 + SLACK);
        powers
            .filter(|e| e.rem_euclid(every) == 0)
            .flat_map(|e| mantissas.iter().map(move |m| by_power(*m, e)))
            .filter(is_on)
            .collect()
    }

    /// The least room between two neighbours of `values`, in points; without end for fewer than two.
    fn tightest(&self, values: &[f64]) -> f64 {
        let gaps = values.iter().zip(values.iter().skip(1)).map(|(a, b)| match (self.px(*a), self.px(*b)) {
            (Some(a), Some(b)) => b - a,
            _ => 0.0,
        });
        gaps.fold(f64::INFINITY, f64::min)
    }

    /// Whether numbers at `values` have `apart` points each.
    fn fits(&self, values: &[f64], apart: f64) -> bool {
        values.len() <= TICKS_MAX && self.tightest(values) >= apart
    }

    /// Multiples of the least step whose numbers fit; those of the widest with two of them where none fits, the ones
    /// too close left out.
    fn stepped(&self, apart: f64, is_whole: bool) -> Round {
        let span = self.range.hi - self.range.lo;
        let top = if span.is_finite() { span.log10().floor() as i32 + 1 } else { 0 };
        let mut best = None;
        for (exp10, mantissa) in (0..STEP_DECADES).flat_map(|down| [5.0, 2.0, 1.0].map(|m| (top - down, m))) {
            let step = Step::new(mantissa, exp10);
            if is_whole && exp10 < 0 {
                break;
            }
            let values = self.multiples(step);
            if values.len() < 2 {
                continue;
            }
            if self.fits(&values, apart) {
                best = Some(Round { values, step: Some(step) });
                continue;
            }
            let thinned = || Round { values: self.thinned(&values, apart), step: Some(step) };
            return best.unwrap_or_else(thinned);
        }
        let one = Step::new(1.0, 0);
        best.unwrap_or_else(|| Round { values: self.multiples(one), step: Some(one) })
    }

    /// The closest mantissas whose numbers fit in every decade, else some of the decades; steps where a part of a decade
    /// has more of those.
    fn in_decades(&self, apart: f64, is_whole: bool) -> Round {
        let sets = NUMBERED.into_iter().map(|set| (set, 1)).chain(EVERY.map(|every| (&[1.0][..], every)));
        let found = sets
            .map(|(set, every)| self.decades(set, every))
            .map(|values| values.into_iter().filter(|v| !is_whole || *v >= 1.0).collect::<Vec<_>>())
            .find(|values| values.len() >= 2 && self.fits(values, apart));
        let found = found.unwrap_or_default();
        if found.len() < 3 {
            let stepped = self.stepped(apart, is_whole);
            if stepped.values.len() > found.len() {
                return stepped;
            }
        }
        Round { values: found, step: None }
    }

    /// `values` without those closer than `apart` to the one before; the first and the last where one alone is left.
    fn thinned(&self, values: &[f64], apart: f64) -> Vec<f64> {
        let mut kept: Vec<f64> = Vec::new();
        for v in values {
            if kept.last().is_none_or(|last| self.tightest(&[*last, *v]) >= apart) {
                kept.push(*v);
            }
        }
        match (kept.len(), values) {
            (0 | 1, [first, .., last]) => vec![*first, *last],
            _ => kept,
        }
    }

    /// The closest lines that have room, those of `main` among them.
    fn fine(&self, main: &Round, is_whole: bool) -> Vec<f64> {
        let has_room = |values: &Vec<f64>| self.tightest(values) >= FINE_APART_PX;
        let lines = match main.step {
            Some(step) => {
                let parts = step.parts().into_iter().filter(|part| !is_whole || part.exp10 >= 0);
                parts.map(|part| self.multiples(part)).find(has_room)
            }
            None => LINED.into_iter().map(|set| self.decades(set, 1)).find(has_room),
        };
        let mut lines = lines.unwrap_or_default();
        lines.retain(|v| !is_whole || *v >= 1.0);
        lines
    }
}

/// The text of each of `main`: in one prefix with the unit at the highest, or each in its own over many decades.
fn texts(main: &Round, unit: DisplayUnit<'_>) -> Vec<String> {
    let sizes = || main.values.iter().map(|v| v.abs()).filter(|v| *v > 0.0);
    let (least, most) = (sizes().fold(f64::INFINITY, f64::min), sizes().fold(0.0, f64::max));
    if main.step.is_none() && most > least * ONE_PREFIX_RATIO_MAX {
        return main.values.iter().map(|v| alone(*v, unit)).collect();
    }
    // a unit without prefixes leaves large and small numbers to a power of ten, which stands once, beside the unit
    let exp10 = if is_power(&shared(most, (most, most), unit).value) {
        (most.log10() / 3.0).floor() as i32 * 3
    } else {
        0
    };
    let factor = if exp10 == 0 {
        String::new()
    } else {
        format!(" \u{d7}{}", power_of_ten(exp10))
    };
    let last = main.values.len().saturating_sub(1);
    let text = |(at, v): (usize, &f64)| {
        // each as short as it is, or all with the decimals of their step
        let step = main.step.map_or(*v, |step| step.times(1.0));
        let number = shared(by_power(*v, -exp10), (by_power(most, -exp10), by_power(step, -exp10)), unit);
        match (at == last, number.unit.is_empty()) {
            (false, _) => number.value,
            (true, true) => format!("{}{factor}", number.value),
            (true, false) => format!("{}{factor} {}", number.value, number.unit),
        }
    };
    main.values.iter().enumerate().map(text).collect()
}

/// `v` in the prefix of `most`, with the decimals that tell `step` apart.
fn shared(v: f64, (most, step): (f64, f64), unit: DisplayUnit<'_>) -> crate::lane_card::LaneNumber {
    LaneDigits::of_span((0.0, most), Some(step), 1, unit).number(Some(v), unit)
}

/// `v`, one digit and a power of ten, in a prefix of its own with its unit; as a power of ten where it has none.
fn alone(v: f64, unit: DisplayUnit<'_>) -> String {
    let text = LaneDigits::of_value(v, 1, unit).tick_shown(v, unit).to_string();
    if !is_power(text.split(' ').next().unwrap_or_default()) {
        return text;
    }
    // a decade is its power alone, "10⁷" and not "10×10⁶"
    let exp10 = (v.log10() + SLACK).floor() as i32;
    let (mantissa, power) = (by_power(v, -exp10).round(), power_of_ten(exp10));
    let number = if mantissa == 1.0 {
        power
    } else {
        format!("{mantissa}\u{d7}{power}")
    };
    if unit.is_empty() {
        number
    } else {
        format!("{number} {}", unit.symbol())
    }
}

/// The values from `lo` to `hi`, "12.0 – 15.5", and their unit: both in one prefix, with the decimals that tell them
/// apart.
pub fn span_text(range: Range, unit: DisplayUnit<'_>) -> (String, String) {
    let Range { lo, hi } = range;
    let step = if lo > 0.0 { lo.min(hi - lo) } else { hi - lo };
    let digits = LaneDigits::of_span((lo, hi), Some(step), 2, unit);
    let (from, to) = (digits.number(Some(lo), unit), digits.number(Some(hi), unit));
    (format!("{} \u{2013} {}", raised(from.value), raised(to.value)), to.unit)
}

/// `number`, which may end in a unit, with a power of ten as people write it: "1.23×10⁶" for "1.23e6".
pub fn raised(number: String) -> String {
    let (value, rest) = number.split_once(' ').map_or((number.as_str(), None), |(value, rest)| (value, Some(rest)));
    let power = value
        .split_once('e')
        .and_then(|(mantissa, exp10)| Some((mantissa, exp10.replace('\u{2212}', "-").parse().ok()?)));
    let Some((mantissa, exp10)) = power else { return number };
    let value = format!("{mantissa}\u{d7}{}", power_of_ten(exp10));
    rest.map_or_else(|| value.clone(), |rest| format!("{value} {rest}"))
}

/// Whether `number` was written with a power of ten: "1.23e6".
fn is_power(number: &str) -> bool {
    number.contains('e')
}

/// Ten to `exp10` as people write it: "10⁶", "10⁻⁹".
fn power_of_ten(exp10: i32) -> String {
    let small = |c: char| match c {
        '-' => '\u{207b}',
        '1' => '\u{b9}',
        '2' => '\u{b2}',
        '3' => '\u{b3}',
        // the other digits stand in a row from U+2070
        digit => digit.to_digit(10).and_then(|d| char::from_u32(0x2070 + d)).unwrap_or(digit),
    };
    core::iter::once("10".to_owned())
        .chain(exp10.to_string().chars().map(|c| small(c).to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(scale: Scale, lo: f64, hi: f64, len_px: f64) -> Axis {
        Axis::new(scale, Range::new(lo, hi).expect("a range"), len_px).expect("an axis")
    }

    fn said(axis: &Axis, unit: &str) -> Vec<String> {
        let ticks = axis.ticks(Lies::Across, Measured::In(unit.into()));
        ticks.main.into_iter().map(|(_, text)| text).collect()
    }

    #[test]
    fn a_log_axis_inside_a_decade_has_numbers() {
        assert_eq!(said(&axis(Scale::Log, 2.0, 8.0, 500.0), "Hz"), ["2", "3", "5 Hz"]);
        assert_eq!(said(&axis(Scale::Log, 2.0, 8.0, 1500.0), ""), ["2", "3", "4", "5", "6", "7", "8"]);
        // no round mantissa lies there
        assert_eq!(said(&axis(Scale::Log, 2.1, 2.9, 300.0), "V"), ["2.2", "2.4", "2.6", "2.8 V"]);
    }

    #[test]
    fn numbers_come_with_the_room() {
        let count = |len| said(&axis(Scale::Linear, 0.0, 1.0, len), "V").len();
        assert_eq!((count(150.0), count(400.0), count(1600.0)), (3, 6, 21));
    }

    #[test]
    fn an_axis_has_one_prefix_and_its_unit_once() {
        assert_eq!(said(&axis(Scale::Linear, 0.0, 1e6, 400.0), "Hz"), ["0.0", "0.2", "0.4", "0.6", "0.8", "1.0 MHz"]);
        assert_eq!(said(&axis(Scale::Linear, 0.0, 4e-3, 400.0), "A"), ["0", "1", "2", "3", "4 mA"]);
        assert_eq!(said(&axis(Scale::Log, 10.0, 1000.0, 400.0), "Hz").last().map(String::as_str), Some("1 kHz"));
    }

    #[test]
    fn decades_are_each_in_a_prefix_of_their_own() {
        let ticks = said(&axis(Scale::Log, 100.0, 1e6, 300.0), "Hz");
        assert_eq!(ticks, ["100 Hz", "1 kHz", "10 kHz", "100 kHz", "1 MHz"]);
        let plain = said(&axis(Scale::Log, 1e3, 1e8, 400.0), "");
        assert_eq!(
            plain,
            [
                "1\u{2009}000",
                "10\u{2009}000",
                "100\u{2009}000",
                "10\u{2076}",
                "10\u{2077}",
                "10\u{2078}"
            ]
        );
    }

    #[test]
    fn a_power_of_ten_stands_once_beside_the_unit() {
        assert_eq!(said(&axis(Scale::Linear, 0.0, 4e6, 400.0), ""), ["0", "1", "2", "3", "4 \u{d7}10\u{2076}"]);
        let small = said(&axis(Scale::Linear, 0.0, 4e-6, 400.0), "\u{b0}");
        assert_eq!(small, ["0", "1", "2", "3", "4 \u{d7}10\u{207b}\u{2076} \u{b0}"]);
    }

    #[test]
    fn a_span_has_one_prefix() {
        let said = |lo, hi, unit: &str| span_text(Range { lo, hi }, unit.into());
        assert_eq!(said(1200.0, 1500.0, "Hz"), ("1.20 \u{2013} 1.50".to_owned(), "kHz".to_owned()));
        assert_eq!(said(0.0, 4.0, ""), ("0.0 \u{2013} 4.0".to_owned(), String::new()));
    }

    #[test]
    fn a_bare_exponent_is_raised() {
        for (number, said) in [
            ("1.23e6", "1.23\u{d7}10\u{2076}"),
            ("\u{2212}4e\u{2212}12 dB", "\u{2212}4\u{d7}10\u{207b}\u{b9}\u{b2} dB"),
            ("12.5 eV", "12.5 eV"),
            ("none", "none"),
        ] {
            assert_eq!(raised(number.to_owned()), said);
        }
    }

    #[test]
    fn counts_have_whole_ticks() {
        let ticks = |scale, lo, hi| axis(scale, lo, hi, 300.0).ticks(Lies::Up, Measured::Counts);
        let few = ticks(Scale::Linear, 0.0, 2.16);
        assert_eq!(few.main.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["0", "1", "2"]);
        assert_eq!(few.fine, Vec::<f64>::new());
        assert!(ticks(Scale::Log, 0.6, 20.0).main.iter().all(|(v, _)| *v >= 1.0));
    }

    /// Rule for every axis of a chart: two numbers at least, none twice, none too close, none with a bare exponent.
    #[test]
    fn every_axis_can_be_read() {
        let ranges = [
            (0.0, 1.0),
            (2.0, 8.0),
            (-3.0, 5.0),
            (2.4e9, 2.4835e9),
            (1e-12, 3e-3),
            (0.97, 1.03),
            (1.0, 1e12),
            (-2e7, -1e7),
            (3.0, 4.5),
            (1e-200, 1e200),
        ];
        for (lo, hi) in ranges {
            for scale in [Scale::Linear, Scale::Log].into_iter().filter(|s| *s == Scale::Linear || lo > 0.0) {
                for len in [140.0, 300.0, 640.0, 1500.0] {
                    for (lies, unit) in [(Lies::Across, "Hz"), (Lies::Up, ""), (Lies::Up, "dB")] {
                        let axis = axis(scale, lo, hi, len);
                        let AxisTicks { main, fine } = axis.ticks(lies, Measured::In(unit.into()));
                        let about = format!("{scale:?} {lo} to {hi} {unit} over {len}: {main:?}");
                        assert!((2..=TICKS_MAX).contains(&main.len()), "{about}");
                        let values: Vec<f64> = main.iter().map(|(v, _)| *v).collect();
                        assert!(values.len() == 2 || axis.tightest(&values) >= lies.apart_px(), "{about}");
                        assert!(main.iter().zip(main.iter().skip(1)).all(|(a, b)| a.1 != b.1), "{about}");
                        assert!(main.iter().all(|(_, text)| !text.contains('e')), "{about}");
                        assert!(axis.tightest(&fine) >= FINE_APART_PX, "{about}");
                        assert!(fine.iter().all(|v| !values.contains(v)), "{about}");
                    }
                }
            }
        }
    }
}
