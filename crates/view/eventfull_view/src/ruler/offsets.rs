//! What the ruler's offset labels read: the part they all share, which the head shows once, and what each adds to it.
//!
//! Every step has a period, a round length of at least a hundred steps: 1 ms for steps of 500 ns. The shared part is
//! the whole periods up to the window's far end, so it changes once a period as the window pans and is none near the
//! reference. A label is under a period, or before it by less than the window: exact in two decimals.

use eventfull_time::Moment;

use super::{APPROX, Grid, Instant, RulerStyle, Run, Rung, duration_of, exact_digits};
use crate::exact::{between_digits, div_round, point_digits, pow10};

/// The fewest steps a period holds.
const PERIOD_STEPS: i128 = 100;
/// The decimal exponents of the periods below a second, finest first.
const PERIODS_SUB: [u32; 5] = [15, 12, 9, 6, 3];
/// The periods from a second up, in seconds: those at which a length of time changes its units.
// spirit-level: allow(C0033) exact arithmetic on i128 whole seconds: exact_units stores no i128
const PERIODS_S: [i128; 4] = [1, 60, 3_600, 86_400];

/// The offsets a ruler shows, in units of its grid from the reference.
#[derive(Debug, Clone, Copy)]
pub(super) struct Offsets<'a> {
    g: &'a Grid,
    ref_at: Instant,
    /// The first and last offset in view.
    ends: (i128, i128),
    /// Minutes are written short, "+1:05": every tick of the compact style wants its label.
    short_minutes: bool,
}

impl<'a> Offsets<'a> {
    /// The offsets from `ref_at` over `runs`; None without a run, or past `i128`.
    pub(super) fn new(g: &'a Grid, ref_at: Instant, runs: &[Run], style: RulerStyle) -> Option<Self> {
        let at = |t: Instant| g.units(g.sub(t, ref_at));
        let ends = (at(runs.first()?.lo)?, at(runs.last()?.hi)?);
        Some(Self { g, ref_at, ends, short_minutes: style == RulerStyle::Compact })
    }

    /// The period of `rung` in units, and the decimals of a second it is written with; None for steps of an hour and
    /// more, whose offsets are exact as they are.
    fn period(&self, rung: Rung) -> Option<(i128, Option<u32>)> {
        let per_s = self.g.per_s();
        let least = rung.step_units(self.g)?.checked_mul(PERIOD_STEPS)?;
        let sub = PERIODS_SUB.into_iter().filter(|k| per_s % pow10(*k) == 0).map(|k| (per_s / pow10(k), Some(k)));
        let secs = PERIODS_S.into_iter().filter_map(|s| Some((s.checked_mul(per_s)?, (s == 1).then_some(0))));
        // half an hour is a day's 48th part
        let day = PERIODS_S.last().and_then(|d| d.checked_mul(per_s)).filter(|d| least / PERIOD_STEPS * 48 <= *d);
        sub.chain(secs).find(|(p, _)| *p >= least).or(day.map(|d| (d, None)))
    }

    /// The part the labels of `rung` share, in units; zero where the reference is in view.
    ///
    /// The far end counts half a step short: a window that holds still on a whole period does not change it by the
    /// rounding of its ends.
    pub(super) fn shared(&self, rung: Rung) -> i128 {
        let (lo, hi) = self.ends;
        let (far, sign) = match (lo > 0, hi < 0) {
            (true, _) => (hi, 1),
            (_, true) => (lo.saturating_neg(), -1),
            _ => return 0,
        };
        let (Some(step), Some((period, _))) = (rung.step_units(self.g), self.period(rung)) else {
            return 0;
        };
        sign * ((far - step / 2).max(0) / period * period)
    }

    /// The shared part as the head writes it, at a width that holds from one period to the next: "+8.750 s"; empty
    /// for none.
    pub(super) fn shared_text(&self, rung: Rung) -> String {
        let units = self.shared(rung);
        if units == 0 {
            return String::new();
        }
        let whole = duration_of(units, self.g.per_s()).distance();
        match self.period(rung) {
            Some((_, Some(decimals))) => whole.in_seconds(decimals).to_string(),
            _ => self.exact(units),
        }
    }

    /// The offset of `t` past the part labels of `rung` share: "+94.5 µs", "0" at the reference, "±0" at the end of a
    /// shared part. Rounded to two decimals where it needs more.
    pub(super) fn past(&self, t: Instant, rung: Option<Rung>) -> Option<String> {
        let shared = rung.map_or(0, |r| self.shared(r));
        let units = self.g.units(self.g.sub(t, self.ref_at))? - shared;
        Some(match (units, shared) {
            (0, 0) => "0".to_owned(),
            (0, _) => "±0".to_owned(),
            _ => duration_of(units, self.g.per_s()).distance().to_string(),
        })
    }

    /// As [Self::past] for the exact place `m`, from `from` where the reference lies between ticks: where either does,
    /// to the digits a point of `point` seconds tells apart, "~" before one that had to be rounded.
    pub(super) fn past_at(&self, from: Option<Instant>, m: Moment, rung: Option<Rung>, point: f64) -> Option<String> {
        if from.is_none() && m.tick().is_some() {
            return self.past(self.g.tick(m.floor()), rung);
        }
        let placed = self.g.moment(m)?;
        let fine = placed.grid;
        let scale = fine.per_s() / self.g.per_s();
        let from = match from {
            Some(from) => from,
            None => fine.from_units(self.g.units(self.ref_at)?.checked_mul(scale)?),
        };
        let shared = rung.map_or(0, |r| self.shared(r));
        let units = fine.units(fine.sub(placed.at, from))? - shared.checked_mul(scale)?;
        if units == 0 {
            return Some(if shared == 0 { "0" } else { "±0" }.to_owned());
        }
        let exact = exact_digits((units % fine.per_s()).abs(), fine.per_s());
        let digits = between_digits((exact, self.g.tick_digits()), point_digits(Some(point)), self.g.digits());
        let step = fine.per_s() / pow10(digits);
        let (n, whole) = div_round(units.abs(), step);
        let text = duration_of(if units < 0 { -n } else { n }, pow10(digits)).distance().to_string();
        let mark = if whole || text.starts_with(APPROX) { "" } else { "~" };
        Some(format!("{mark}{text}"))
    }

    /// The label of `t`, a step of `rung`: [Self::past], with every decimal where two are too few.
    pub(super) fn label(&self, t: Instant, rung: Rung) -> Option<String> {
        let units = self.g.units(self.g.sub(t, self.ref_at))? - self.shared(rung);
        if units == 0 {
            return self.past(t, Some(rung));
        }
        Some(self.step_text(units, rung))
    }

    /// `units`, a whole number of steps of `rung`, as its label writes it.
    fn step_text(&self, units: i128, rung: Rung) -> String {
        let per_s = self.g.per_s();
        if self.short_minutes && rung.step_units(self.g).is_some_and(|s| s % per_s == 0) && units % per_s == 0 {
            return duration_of(units, per_s).distance().with_colon().to_string();
        }
        self.exact(units)
    }

    /// `units` in the short form where that is exact, else with every decimal.
    fn exact(&self, units: i128) -> String {
        let t = duration_of(units, self.g.per_s()).distance();
        let short = t.to_string();
        if short.starts_with(APPROX) {
            t.in_full().to_string()
        } else {
            short
        }
    }

    /// The longest label of `rung` in a window like this one: of nine steps, of the largest offset with as many digits
    /// and in the same units as the largest in view, and past a period where the window is longer than one. It holds
    /// while the window pans until the labels grow by a digit, and for good past a shared part, so the labelled level
    /// does too.
    pub(super) fn longest(&self, rung: Rung) -> Option<String> {
        let nine = |step: i128| self.step_text(9 * step, rung);
        let step = rung.step_units(self.g)?;
        let shared = self.shared(rung);
        let far = (self.ends.0 - shared).saturating_abs().max((self.ends.1 - shared).saturating_abs()) - step / 2;
        // the first power of ten steps past the far end, or the next unit of time where that is nearer
        let mut limit = step;
        for k in [18, 15, 12, 9, 6, 3, 0] {
            let decade = self.g.per_s() / pow10(k);
            if self.g.per_s() % pow10(k) == 0 && decade <= step {
                limit = decade;
            }
        }
        while limit <= far.max(step) {
            limit = limit.checked_mul(10)?;
        }
        let unit = PERIODS_S.iter().filter_map(|s| s.checked_mul(self.g.per_s())).find(|u| *u > far.max(step));
        let period = self.period(rung).map(|(p, _)| p);
        // past a shared part the labels run through whole periods: the longest of one, wherever the window is in it
        let limit = match period {
            Some(p) if shared != 0 => p,
            _ => unit.map_or(limit, |u| u.min(limit)),
        };
        let past = period.filter(|p| *p <= far).map(|p| self.step_text(p + step, rung));
        [nine(step), self.step_text((limit - 1) / step * step, rung)]
            .into_iter()
            .chain(past)
            .max_by_key(|s| s.chars().count())
    }
}
