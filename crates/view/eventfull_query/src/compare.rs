//! Two ranges, takes or tracks side by side: what is equal, what one of them lacks, and how far they are apart.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;

use eventfull_time::{ClockKey, ClockMap, Rounding, Tick, TickSpan};
use eventfull_view::decode::CellValue;
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::moments::{Joint, Moments};
use crate::names::TrackName;
use crate::pick::{Picked, channel, number, tick_worth};
use crate::range::{Span, length};
use crate::read::{Holding, closed, events_within, not_sealed, samples};
use crate::source::{Chosen, View};
use crate::stats::{FieldStats, Tally};
use crate::times::{Times, map, mapped};

/// The most samples, or numbers of a field, read of each side.
const NUMBERS_MAX: u64 = 2_000_000;
/// The most whole items read of each side.
const ITEMS_MAX: u64 = 200_000;
/// How far apart two items that belong together are, unless the question says.
const ITEMS_APART: &str = "1ms";

/// What is compared with what.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompareArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// The field or channel. Whole items without one; samples give their first channel.
    pub field: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// The other track; the same one unless given.
    pub other: Option<String>,
    /// Only this run of the other.
    pub other_run: Option<String>,
    /// The field or channel of the other; the same name unless given.
    pub other_field: Option<String>,
    /// The time of the other that is put on the start of the range: on the source's clock, else the other's own.
    pub other_from: Option<String>,
    /// Puts the start of the other on the start of the range.
    pub align: bool,
    /// Added to the times of the other: `-20ms`.
    pub shift: Option<String>,
    /// How far apart two that belong together may be: `50us`.
    pub tolerance: Option<String>,
}

/// The answer to the question `compare`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompareAnswer {
    /// The track asked for.
    pub one: SideRow,
    /// What it is compared with.
    pub other: SideRow,
    /// The clock the times are on.
    pub clock: String,
    /// The range compared.
    pub range: Span,
    /// How the times of the two were brought together, in words.
    pub brought: String,
    /// How far apart two that belong together may be, in `apart_unit`.
    pub tolerance: f64,
    /// `s`, or `ticks` where the clock is not known.
    pub apart_unit: &'static str,
    /// Two that belong together: by time, whole items by what they hold too.
    pub pairs: u64,
    /// Pairs that hold the same.
    pub equal: u64,
    /// Those of the track that have no partner.
    pub only_one: u64,
    /// Those of the other that have none.
    pub only_other: u64,
    /// The other less the one: of the values, or of the times of whole items. None without a pair.
    pub difference: Option<Difference>,
    /// How well the values of both go together, -1 to 1; none where one of them does not change.
    pub correlation: Option<f64>,
    /// How much the other changes when the one changes by 1, by least squares.
    pub gain: Option<f64>,
    /// The RMS of the other in dB over that of the one.
    pub level: Option<f64>,
    /// The first place where they differ.
    pub first: Option<Span>,
    /// Where reading stopped at its limit: ask again with it as `from`. None when all was read.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// One side.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SideRow {
    /// The track.
    pub track: TrackName,
    /// Its run, as short as it can be typed; empty for the track as it is shown.
    pub run: String,
    /// Items or samples compared.
    pub count: u64,
    /// What they are: `items` or `samples`.
    pub of: &'static str,
    /// The values compared; none for whole items.
    pub values: Option<FieldStats>,
}

/// How far the other is from the one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Difference {
    /// The unit; empty for none.
    pub unit: String,
    /// The least.
    pub least: Option<f64>,
    /// The most.
    pub most: Option<f64>,
    /// The mean.
    pub mean: Option<f64>,
    /// The square root of the mean square.
    pub rms: Option<f64>,
    /// Where it is the largest, up or down.
    pub largest_at: Option<Span>,
}

/// How a tick of the other is told as one of the track.
enum Way {
    Same,
    Map {
        there: ClockMap,
        back: ClockMap,
        /// The clock of the other, and of the track
        keys: (ClockKey, ClockKey),
    },
    /// Two starts put together, with the ticks of the track in one of the other
    Starts {
        other: i64,
        one: i64,
        ticks: f64,
    },
}

struct Bring {
    way: Way,
    shift: i64,
}

/// `t` ticks from one start, as from another.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "a length of time; past an i64 it saturates"
)]
fn moved(t: i64, (from, to): (i64, i64), ticks: f64) -> i64 {
    to.saturating_add((t.saturating_sub(from) as f64 * ticks).round() as i64)
}

impl Bring {
    /// Tick `t` of the other on the track's clock.
    fn there(&self, t: i64) -> Option<i64> {
        let t = match &self.way {
            Way::Same => t,
            Way::Map { there, keys, .. } => mapped(there, keys.0, Tick(t), Rounding::NearestEven)?.0,
            Way::Starts { other, one, ticks } => moved(t, (*other, *one), *ticks),
        };
        t.checked_add(self.shift)
    }

    /// Tick `t` of the track on the other's clock; an open end stays one.
    fn back(&self, t: i64) -> Option<i64> {
        if t == i64::MIN || t == i64::MAX {
            return Some(t);
        }
        let t = t.checked_sub(self.shift)?;
        Some(match &self.way {
            Way::Same => t,
            Way::Map { back, keys, .. } => mapped(back, keys.1, Tick(t), Rounding::Ceil)?.0,
            Way::Starts { other, one, ticks } => moved(t, (*one, *other), 1.0 / ticks),
        })
    }
}

/// An item or a sample on the track's clock.
struct Point {
    at: i64,
    value: f64,
    /// What it holds, hashed
    holds: u64,
}

/// What was read of a side.
struct Side {
    points: Vec<Point>,
    tally: Option<Tally>,
    name: String,
    unit: String,
    /// The shortest step of samples, in ticks of its own clock
    step: Option<f64>,
    cut: Option<i64>,
}

/// What `value` holds, hashed: a whole number is the same as an integer or not.
fn holds(value: CellValue<'_>) -> u64 {
    let mut hash = DefaultHasher::new();
    match (value, number(value)) {
        (CellValue::Int(x), Some(n)) if !is_exact(n) => x.hash(&mut hash),
        (CellValue::Text(t), _) => t.hash(&mut hash),
        // both zeros are one
        (_, n) => n.map(|n| (n + 0.0).to_bits()).hash(&mut hash),
    }
    hash.finish()
}

/// Whether a whole number of the size of `n` is told apart from the next one.
fn is_exact(n: f64) -> bool {
    n.abs() < 9_007_199_254_740_992.0
}

fn read(
    view: &View<'_>,
    chosen: &Chosen,
    (span, field): (TickSpan, Option<&str>),
    told: &dyn Fn(i64) -> Option<i64>,
) -> Result<Side, QueryError> {
    let mut points = Vec::new();
    let mut tally = Tally::default();
    let numbers_max = NUMBERS_MAX.min(view.budget().items());
    if Holding::of(chosen)? == Holding::Samples {
        let channel = channel(chosen, field)?;
        let mut step: Option<f64> = None;
        let max = NUMBERS_MAX.min(view.budget().samples(channel.width));
        let cut = samples(view, chosen, (span, max), &mut |part, first, numbers| {
            step = Some(step.map_or(part.step(), |s| s.min(part.step())));
            for (i, v) in (first..).zip(channel.of(numbers)) {
                let value = part.value(v);
                if let Some(at) = part.tick(i).and_then(told) {
                    tally.add(value);
                    points.push(Point { at, value, holds: holds(CellValue::Number(value)) });
                }
            }
            ControlFlow::Continue(())
        })?;
        return Ok(Side {
            points,
            tally: Some(tally),
            name: channel.name,
            unit: channel.unit,
            step,
            cut,
        });
    }
    let mut picked = field.map(|f| Picked::new(view, chosen, f));
    let max = if picked.is_some() {
        numbers_max
    } else {
        ITEMS_MAX.min(numbers_max)
    };
    let (mut items, mut texts, mut last, mut full) = (0_u64, false, i64::MIN, None);
    let cut = events_within(view, chosen, span, &mut |e| {
        // the items of one tick are read together, so that a next question can start after them
        if items >= max && e.start > last {
            full = Some(e.start);
            return ControlFlow::Break(());
        }
        (items, last) = (items + 1, e.start);
        let Some(at) = told(e.start) else {
            return ControlFlow::Continue(());
        };
        let (value, holds) = if let Some(p) = &mut picked {
            p.read(e);
            let Some(v) = p.value() else { return ControlFlow::Continue(()) };
            texts |= number(v).is_none();
            (number(v).unwrap_or(f64::NAN), holds(v))
        } else {
            let mut hash = DefaultHasher::new();
            (e.flags, e.payload).hash(&mut hash);
            (f64::NAN, hash.finish())
        };
        tally.add(value);
        points.push(Point { at, value, holds });
        ControlFlow::Continue(())
    })?;
    picked.as_ref().map_or(Ok(()), |p| p.is_there(items))?;
    Ok(Side {
        points,
        tally: (picked.is_some() && !texts).then_some(tally),
        name: picked.as_ref().map(Picked::name).unwrap_or_default(),
        unit: picked.map(|p| p.unit().to_owned()).unwrap_or_default(),
        step: None,
        cut: cut.or(full),
    })
}

/// How the times of `two` come to those of `one`, and that in words.
fn bring(view: &View<'_>, (one, two): (&Chosen, &Chosen), (start, args): (TickSpan, &CompareArgs)) -> Result<(Bring, String), QueryError> {
    let no_clock = |name| QueryError::Argument { name, why: "the track's clock is not known".to_owned() };
    let mut words;
    let way = if args.align || args.other_from.is_some() {
        let empty = || QueryError::Nothing("one of the two has no data to put at the start of the other".to_owned());
        let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).ok_or_else(empty)?;
        let first = closed(view, one, start)?.ok_or_else(empty)?.start().0;
        let other = match args.other_from.as_deref() {
            Some(from) => {
                Times::new(view, two, None)?
                    .range(view, two, (Some(from), None))
                    .map_err(|e| match e {
                        QueryError::Argument { why, .. } => QueryError::Argument { name: "other_from", why },
                        e => e,
                    })?
                    .start()
                    .0
            }
            None => closed(view, two, all)?.ok_or_else(empty)?.start().0,
        };
        let (a, b) = (tick_worth(one), tick_worth(two));
        if a.1 != b.1 {
            return Err(no_clock("align"));
        }
        words = "their starts are put together".to_owned();
        Way::Starts { other, one: first, ticks: b.0 / a.0 }
    } else {
        match (&one.clock, &two.clock) {
            (Some(a), Some(b)) if a.key() != b.key() => {
                let mapless = |e: QueryError| QueryError::Nothing(format!("{e}; \"align\" puts their starts together instead"));
                let there = map(view, two.run, b, a).map_err(mapless)?;
                let back = map(view, two.run, a, b).map_err(mapless)?;
                words = "by the map between their clocks".to_owned();
                Way::Map { there, back, keys: (b.key(), a.key()) }
            }
            _ => {
                words = "on one clock".to_owned();
                Way::Same
            }
        }
    };
    let shift = match args.shift.as_deref().map(str::trim) {
        Some(typed) => {
            let ticks = ticks_of(one, "shift", typed)?;
            words = format!("{words}, the other moved by {}", crate::text::name(typed));
            ticks
        }
        None => 0,
    };
    Ok((Bring { way, shift }, words))
}

/// `typed` as a length in ticks of `chosen`.
pub(crate) fn ticks_of(chosen: &Chosen, name: &'static str, typed: &str) -> Result<i64, QueryError> {
    let read = chosen.clock.as_ref().and_then(|c| length(c, typed)).map(|t| t.0).or_else(|| typed.parse().ok());
    read.ok_or_else(|| QueryError::Argument {
        name,
        why: format!("\"{}\" is no length of time: ticks, 20ms, 1.5s", crate::text::name(typed)),
    })
}

/// The points that belong together, by their places in `one` and `two`.
fn by_time(one: &[Point], two: &[Point], apart: u64) -> Vec<(usize, usize)> {
    let mut pairs = Vec::with_capacity(one.len().min(two.len()));
    let mut next = 0;
    for (i, a) in one.iter().enumerate() {
        let far = |k: usize| two.get(k).map(|b| b.at.abs_diff(a.at));
        while far(next + 1).zip(far(next)).is_some_and(|(then, now)| then < now) {
            next += 1;
        }
        if far(next).is_some_and(|d| d <= apart) {
            pairs.push((i, next));
            next += 1;
        }
    }
    pairs
}

/// The same for points that have to hold the same.
fn by_what_they_hold(one: &[Point], two: &[Point], apart: u64) -> Vec<(usize, usize)> {
    let mut waiting: HashMap<u64, VecDeque<usize>> = HashMap::new();
    for (k, b) in two.iter().enumerate() {
        waiting.entry(b.holds).or_default().push_back(k);
    }
    let mut pairs = Vec::new();
    for (i, a) in one.iter().enumerate() {
        let Some(queue) = waiting.get_mut(&a.holds) else { continue };
        while let Some((k, b)) = queue.front().and_then(|k| Some((*k, two.get(*k)?))) {
            if b.at.abs_diff(a.at) <= apart {
                pairs.push((i, k));
                queue.pop_front();
                break;
            }
            if b.at > a.at {
                break;
            }
            queue.pop_front();
        }
    }
    pairs
}

/// What the pairs say.
struct Found {
    equal: u64,
    only_one: u64,
    only_other: u64,
    difference: Moments,
    largest: Option<(f64, i64)>,
    joint: Joint,
    first: Option<i64>,
}

/// Compares the pairs; a point of `two` outside of `range` may have a partner but needs none.
fn compared((one, two): (&[Point], &[Point]), pairs: &[(usize, usize)], (range, values, tick): (TickSpan, bool, f64)) -> Found {
    let mut found = Found {
        equal: 0,
        only_one: (one.len() - pairs.len()) as u64,
        only_other: 0,
        difference: Moments::default(),
        largest: None,
        joint: Joint::default(),
        first: None,
    };
    let differs = |first: &mut Option<i64>, at: i64| *first = Some(first.map_or(at, |f| f.min(at)));
    let mut paired = (vec![false; one.len()], vec![false; two.len()]);
    for &(i, k) in pairs {
        let (Some(a), Some(b)) = (one.get(i), two.get(k)) else { continue };
        paired.0.get_mut(i).into_iter().chain(paired.1.get_mut(k)).for_each(|p| *p = true);
        #[expect(clippy::cast_precision_loss, reason = "two that are close in time")]
        let d = if values {
            b.value - a.value
        } else {
            b.at.saturating_sub(a.at) as f64 * tick
        };
        found.difference.add(d);
        if a.value.is_finite() && b.value.is_finite() {
            found.joint.add(a.value, b.value);
        }
        if d.is_finite() && found.largest.is_none_or(|(most, _)| d.abs() > most) {
            found.largest = Some((d.abs(), a.at));
        }
        if a.holds == b.holds {
            found.equal += 1;
        } else {
            differs(&mut found.first, a.at);
        }
    }
    if let Some((a, _)) = one.iter().zip(&paired.0).find(|(_, paired)| !**paired) {
        differs(&mut found.first, a.at);
    }
    for (b, _) in two.iter().zip(&paired.1).filter(|(_, paired)| !**paired) {
        if b.at >= range.start().0 && b.at < range.end().0 {
            found.only_other += 1;
            differs(&mut found.first, b.at);
        }
    }
    found
}

pub(crate) fn answer(view: &View<'_>, args: &CompareArgs) -> Result<CompareAnswer, QueryError> {
    let one = view.track(&args.track, args.run.as_deref())?;
    let same_track = args.other.is_none();
    let other_run = args.other_run.as_deref().or(args.run.as_deref().filter(|_| same_track));
    let two = view.track(args.other.as_deref().unwrap_or(&args.track), other_run)?;
    let other_field = args.other_field.as_deref().or(args.field.as_deref());
    let moved = args.shift.is_some() || args.other_from.is_some();
    if one.id == two.id && one.asked == two.asked && other_field == args.field.as_deref() && !moved {
        return Err(QueryError::Nothing(
            "both sides are the same: name \"other\", \"other_run\", \"other_field\", \"other_from\" or \"shift\"".to_owned(),
        ));
    }
    let of = (Holding::of(&one)?, Holding::of(&two)?);
    let times = Times::new(view, &one, args.clock.as_deref())?;
    let mut range = times.range(view, &one, (args.from.as_deref(), args.to.as_deref()))?;
    let (bring, brought) = bring(view, (&one, &two), (range, args))?;
    let tolerance = args.tolerance.as_deref().map(|t| ticks_of(&one, "tolerance", t.trim())).transpose()?;
    let tolerance = tolerance
        .map(|t| u64::try_from(t).map_err(|_negative| QueryError::Argument { name: "tolerance", why: "it is not negative".to_owned() }));
    let tolerance = tolerance.transpose()?;

    let mut a = read(view, &one, (range, args.field.as_deref()), &Some)?;
    let until = |range: TickSpan, cut: Option<i64>| cut.and_then(|c| TickSpan::new(range.start(), Tick(c))).unwrap_or(range);
    range = until(range, a.cut);
    let items_apart = one.clock.as_ref().and_then(|c| length(c, ITEMS_APART)).map_or(0, |t| t.0.unsigned_abs());
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "half a step of samples in ticks"
    )]
    let half = |step: f64| (step / 2.0) as u64;
    let near = tolerance.unwrap_or_else(|| a.step.map_or(items_apart, half));
    let beyond = || QueryError::Nothing("the range is outside of the other's clock".to_owned());
    // partners of the first and the last may lie just outside
    let (start, end) = (range.start().0.saturating_sub_unsigned(near), range.end().0.saturating_add_unsigned(near));
    let other_range = bring.back(start).zip(bring.back(end)).ok_or_else(beyond)?;
    let other_range = TickSpan::new(Tick(other_range.0), Tick(other_range.1)).ok_or_else(beyond)?;
    let mut b = read(view, &two, (other_range, other_field), &|t| bring.there(t))?;
    let cut = b.cut.and_then(|c| bring.there(c)).filter(|c| *c < range.end().0).or(a.cut);
    if let Some(cut) = cut.filter(|c| Some(*c) != a.cut) {
        range = until(range, Some(cut));
        a.points.retain(|p| p.at < cut);
        b.points.retain(|p| p.at < cut);
        // the figures are of what is compared
        a.tally = a.tally.map(|_| tally(&a.points));
        b.tally = b.tally.map(|_| tally(&b.points));
    }

    let values = match (&a.tally, &b.tally) {
        (Some(_), Some(_)) => true,
        (None, None) => false,
        _ => {
            let why = "one side holds numbers and the other does not: name the fields to compare".to_owned();
            return Err(QueryError::Argument { name: "field", why });
        }
    };
    let (tick, apart_unit) = tick_worth(&one);
    let steps = a.step.into_iter().chain(b.step.map(|s| s * tick_worth(&two).0 / tick));
    let apart = tolerance.unwrap_or_else(|| steps.reduce(f64::min).map_or(items_apart, half));
    view.budget().go_on()?;
    let pairs = if values { by_time } else { by_what_they_hold }(&a.points, &b.points, apart);
    let found = compared((&a.points, &b.points), &pairs, (range, values, tick));
    let mut trouble: Vec<String> = not_sealed(view, &one).into_iter().chain(not_sealed(view, &two)).collect();
    trouble.dedup();
    if values && a.unit != b.unit {
        trouble.push(format!(
            "The units differ: \"{}\" and \"{}\"; the numbers are compared as they are.",
            a.unit, b.unit
        ));
    }
    let instant = |t: i64| times.instant(t);
    let difference = (!pairs.is_empty()).then(|| Difference {
        unit: if values { b.unit.clone() } else { apart_unit.to_owned() },
        least: found.difference.least(),
        most: found.difference.most(),
        mean: found.difference.mean(),
        rms: found.difference.rms(),
        largest_at: found.largest.filter(|l| l.0 > 0.0).map(|l| instant(l.1)),
    });
    let side = |chosen: Chosen, side: Side, of: Holding| SideRow {
        run: chosen.asked.map(|r| view.runs().of(r).short).unwrap_or_default(),
        track: chosen.name,
        count: side.points.len() as u64,
        of: of.text(),
        values: side.tally.map(|t| t.row(side.name, side.unit)),
    };
    let (row, other) = (side(one, a, of.0), side(two, b, of.1));
    let rms = |s: &SideRow| s.values.as_ref().and_then(|v| v.rms).filter(|x| *x > 0.0);
    Ok(CompareAnswer {
        clock: times.name(),
        range: times.span(range),
        brought,
        #[expect(clippy::cast_precision_loss, reason = "a short time to tell")]
        tolerance: apart as f64 * tick,
        apart_unit,
        pairs: pairs.len() as u64,
        equal: found.equal,
        only_one: found.only_one,
        only_other: found.only_other,
        difference,
        correlation: found.joint.correlation().filter(|_| values),
        gain: found.joint.gain().filter(|_| values),
        level: rms(&row).zip(rms(&other)).map(|(a, b)| 20.0 * (b / a).log10()),
        first: found.first.map(instant),
        cut_at: cut.and_then(|t| times.tick(t)),
        trouble,
        one: row,
        other,
    })
}

fn tally(points: &[Point]) -> Tally {
    let mut tally = Tally::default();
    for p in points {
        tally.add(p.value);
    }
    tally
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(all: &[(i64, u64)]) -> Vec<Point> {
        all.iter().map(|&(at, holds)| Point { at, value: 0.0, holds }).collect()
    }

    #[test]
    fn the_nearest_belong_together() {
        let (one, two) = (points(&[(0, 0), (10, 0), (20, 0), (40, 0)]), points(&[(1, 0), (8, 0), (12, 0), (29, 0)]));
        assert_eq!(by_time(&one, &two, 5), [(0, 0), (1, 1)]);
        assert_eq!(by_time(&one, &two, 11), [(0, 0), (1, 1), (2, 2), (3, 3)]);
        assert_eq!(by_time(&one, &[], 5), []);
    }

    #[test]
    fn items_that_hold_the_same_belong_together_one_by_one() {
        let (one, two) = (points(&[(0, 7), (10, 8), (11, 7), (50, 8)]), points(&[(1, 7), (9, 8), (12, 7), (12, 7), (70, 8)]));
        assert_eq!(by_what_they_hold(&one, &two, 3), [(0, 0), (1, 1), (2, 2)]);
    }

    #[test]
    fn a_whole_number_holds_the_same_in_either_kind() {
        assert_eq!(holds(CellValue::Int(5)), holds(CellValue::Number(5.0)));
        assert_eq!(holds(CellValue::Number(-0.0)), holds(CellValue::Int(0)));
        assert_ne!(holds(CellValue::Int(i64::MAX)), holds(CellValue::Int(i64::MAX - 1)));
    }
}
