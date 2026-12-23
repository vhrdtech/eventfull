//! An events track: its items along time, and how the values of each field spread.

use eventfull_field::{FieldError, NumberAt};
use eventfull_spread::{Items, SPREADS_MAX, Spread};
use eventfull_time::FloatSecs;
use ww_tape::Ends;

use super::Count;
use super::numbers::{Bars, BarsScale, Mark, TimeSpan, display, row_texts, scale_of, seconds_of, time_texts, value_text};
use crate::digits::group_digits;
use crate::series::DisplayUnit;

/// The most bars of a row.
const ROW_BARS_MAX: usize = 100;
/// The most bars of items a second.
const RATE_BARS_MAX: usize = 128;
/// The height of the lowest item, as a share of the highest.
const HEIGHT_MIN: f64 = 0.06;

/// The fields of the items, as far as they read as numbers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Fields {
    numbers: Vec<NumberAt>,
    /// Whether items have an end of their own
    spans: bool,
    /// Why the fields are not all here
    left_out: Option<String>,
    /// How many fields are numbers, those left out too; None where the fields are not known.
    in_all: Option<usize>,
}

impl Fields {
    pub(super) fn new(ends: Ends, numbers: Result<Vec<NumberAt>, FieldError>) -> Self {
        let (mut numbers, mut left_out) = match numbers {
            Ok(numbers) => (numbers, None),
            Err(e) => (Vec::new(), Some(format!("The fields of an item are not known: {e}."))),
        };
        let in_all = left_out.is_none().then_some(numbers.len());
        if numbers.len() > SPREADS_MAX {
            left_out = Some(format!("Only the first {SPREADS_MAX} of {} fields are counted.", numbers.len()));
            numbers.truncate(SPREADS_MAX);
        }
        Self { numbers, spans: ends != Ends::Instants, left_out, in_all }
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.numbers.iter().map(|n| n.path.clone()).collect()
    }

    /// How many fields are numbers; None where the fields are not known.
    pub(super) fn count(&self) -> Option<usize> {
        self.in_all
    }

    pub(super) fn left_out(&self) -> Option<String> {
        self.left_out.clone()
    }
}

/// An events track's figures.
#[derive(Debug, Clone, PartialEq)]
pub struct EventsFigure {
    /// The time along both figures.
    pub time: TimeSpan,
    /// The items in order of time; those that start within a thousandth of the track's length share a bar.
    pub items: Vec<ItemBar>,
    /// The field a bar is as high as, and whether on a log scale; None where the items have no number.
    pub height: Option<(String, BarsScale)>,
    /// Items a second.
    pub rate: RateBars,
    /// The items' lengths, where they have an end of their own, and the quiet between them.
    pub times: Vec<FieldRow>,
    /// Each field of the items that is a number.
    pub fields: Vec<FieldRow>,
}

impl EventsFigure {
    /// The values of the field at `path`, its names joined by dots; None where they are not counted.
    pub fn field(&self, path: &str) -> Option<&FieldRow> {
        self.fields.iter().find(|row| row.name == path)
    }
}

/// One item, or a few that start together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemBar {
    /// Where it starts and ends along the time, 0 to 1.
    pub at: (f64, f64),
    /// Its height, 0 to 1.
    pub height: f64,
}

/// How many items start in each second, over stretches of one length.
#[derive(Debug, Clone, PartialEq)]
pub struct RateBars {
    /// The start and the end of each along the time, 0 to 1, and its height as a share of the most.
    pub bars: Vec<(f64, f64, f64)>,
    /// The most items a second, as text; None where all start at one time, which gives no rate and no bars.
    pub most: Option<String>,
}

/// One field of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldRow {
    /// Its path, or what else it is: `length`, `quiet between`.
    pub name: String,
    /// The items that hold it, where not all do: "in 12 of 40 items".
    pub held_by: Option<String>,
    /// How its values spread.
    pub shown: FieldShown,
}

/// The values of a field.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldShown {
    /// They differ.
    Spread {
        /// How often which come.
        bars: Bars,
        /// Half of them are below.
        middle: Mark,
        /// 95 % of them are below.
        high: Mark,
        /// Least, middle, 95 % and most, without the unit.
        texts: [String; 4],
        /// The unit; empty for a plain number.
        unit: String,
    },
    /// One sentence says it all: "false in all 1 211 items".
    Said(String),
}

pub(super) fn figure(fields: &Fields, items: &Items, spreads: &[Spread], count: &Count<'_>) -> Option<EventsFigure> {
    let starts = items.starts();
    let (first, last) = starts.span()?;
    let time = TimeSpan::new(count.clock, first, items.end().map_or(last, |end| end.max(last)));
    // the height is of the first number that is no bool
    let tall = fields.numbers.iter().zip(spreads).position(|(n, s)| !n.is_bool && s.count() > 0);
    let height = tall.and_then(|i| {
        let spread = spreads.get(i)?;
        Some((i, scale_of(spread), (spread.least()?, spread.most()?)))
    });
    let bar = |(at, (start, row)): (usize, (&[eventfull_spread::Starts], &[eventfull_spread::Stat]))| {
        let start = start.first()?;
        let share = height.and_then(|(i, scale, ends)| Some(height_of(scale, ends, row.get(i)?.most()?)));
        let from = starts.ticks(at).start.max(first);
        Some(ItemBar {
            at: (time.share(from), time.share(start.end()?)),
            height: share.unwrap_or(if height.is_some() { HEIGHT_MIN } else { 1.0 }),
        })
    };
    let bars = starts.iter().zip(items.fields().iter()).enumerate().filter_map(bar).collect();
    let per_tick = seconds_of(count.clock, 1).get();
    let lengths = fields.spans.then(|| time_row("length", items.lengths(), per_tick, count));
    let quiet = time_row("quiet between", items.quiet(), per_tick, count);
    Some(EventsFigure {
        items: bars,
        height: height.and_then(|(i, scale, _)| Some((fields.numbers.get(i)?.path.clone(), scale))),
        rate: rate_of(items, &time, count),
        time,
        times: lengths.into_iter().chain([quiet]).collect(),
        fields: fields.numbers.iter().zip(spreads).map(|(n, s)| field_row(n, s, count)).collect(),
    })
}

fn height_of(scale: BarsScale, (lo, hi): (f64, f64), v: f64) -> f64 {
    if hi <= lo {
        return 1.0;
    }
    let share = match scale {
        BarsScale::Linear => (v - lo) / (hi - lo),
        BarsScale::Log => (v / lo).ln() / (hi / lo).ln(),
    };
    HEIGHT_MIN + (1.0 - HEIGHT_MIN) * share.clamp(0.0, 1.0)
}

#[expect(clippy::cast_precision_loss, reason = "counts drawn as heights")]
fn rate_of(items: &Items, time: &TimeSpan, count: &Count<'_>) -> RateBars {
    let starts = items.starts();
    if starts.span().is_none_or(|(first, last)| first == last) {
        return RateBars { bars: Vec::new(), most: None };
    }
    let group = starts.len().div_ceil(RATE_BARS_MAX).max(1);
    let columns: Vec<u64> = starts.iter().map(|c| c.first().map_or(0, eventfull_spread::Starts::count)).collect();
    // a stretch of one length each, the last one too: it is counted as if it were whole
    let stretch = i64::try_from(starts.width())
        .unwrap_or(i64::MAX)
        .saturating_mul(i64::try_from(group).unwrap_or(i64::MAX));
    let seconds = seconds_of(count.clock, stretch.min(time.ticks())).get();
    let counts: Vec<u64> = columns.chunks(group).map(|c| c.iter().sum()).collect();
    let most = counts.iter().copied().max().unwrap_or(0).max(1);
    let edge = |i: usize| time.share(starts.ticks(i * group).start);
    let bars = counts.iter().enumerate();
    RateBars {
        bars: bars.map(|(i, n)| (edge(i), edge(i + 1), *n as f64 / most as f64)).collect(),
        most: Some(value_text(most as f64 / seconds, DisplayUnit::new("", None))),
    }
}

/// "all 1 211 items", or "the 40 items counted so far".
fn items_text(n: u64, count: &Count<'_>) -> String {
    match (count.whole, n) {
        (true, 1) => "the one item".into(),
        (false, 1) => "the one item counted so far".into(),
        (true, n) => format!("all {} items", group_digits(n)),
        (false, n) => format!("the {} items counted so far", group_digits(n)),
    }
}

/// How the values of `spread` are shown, which `texts` writes: values and the one that sets the prefix.
fn shown(
    spread: &Spread,
    worth: f64,
    one: impl Fn(f64) -> String,
    texts: impl Fn([f64; 4], f64) -> ([String; 4], String),
) -> Option<FieldShown> {
    let (least, most) = (spread.least()? * worth, spread.most()? * worth);
    let (middle, high) = (spread.middle()?.value() * worth, spread.quantile(950)?.value() * worth);
    let Some(bars) = Bars::new(spread, scale_of(spread), ROW_BARS_MAX, worth) else {
        return Some(FieldShown::Said(one(least)));
    };
    let usual = if middle == 0.0 { least.abs().max(most.abs()) } else { middle };
    let (texts, unit) = texts([least, middle, high, most], usual);
    Some(FieldShown::Spread {
        middle: bars.mark(middle),
        high: bars.mark(high),
        bars,
        texts,
        unit,
    })
}

fn time_row(name: &str, spread: &Spread, per_tick: f64, count: &Count<'_>) -> FieldRow {
    let always = |v: f64| format!("always {}", super::numbers::time_text(FloatSecs::of(v)));
    let shown = shown(spread, per_tick, always, time_texts);
    FieldRow {
        name: name.into(),
        held_by: None,
        shown: shown.unwrap_or_else(|| FieldShown::Said(if count.whole { "none" } else { "none so far" }.into())),
    }
}

fn field_row(number: &NumberAt, spread: &Spread, count: &Count<'_>) -> FieldRow {
    let n = spread.count();
    let unit = display(number.unit.as_ref());
    let one = |v: f64| format!("{} in {}", value_text(v, unit), items_text(n, count));
    let said = if n == 0 {
        let left_out = [spread.unread(), spread.nan(), spread.below(), spread.above()];
        let what = if left_out == [0; 4] { "in no item" } else { "no number" };
        Some(format!("{what}{}", if count.whole { "" } else { " so far" }))
    } else if number.is_bool {
        Some(bool_text(spread, count))
    } else {
        None
    };
    let shown = said.map(FieldShown::Said).or_else(|| shown(spread, 1.0, one, |v, usual| row_texts(v, usual, unit)));
    let absent = spread.absent();
    FieldRow {
        name: number.path.clone(),
        held_by: (absent > 0 && n > 0).then(|| format!("in {} of {} items", group_digits(n), group_digits(n.saturating_add(absent)))),
        shown: shown.unwrap_or_else(|| FieldShown::Said("no number".into())),
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the mean of ones and zeros times their count is the count of ones"
)]
fn bool_text(spread: &Spread, count: &Count<'_>) -> String {
    let n = spread.count();
    let on = (spread.mean().unwrap_or(0.0) * n as f64).round() as u64;
    match on {
        0 => format!("false in {}", items_text(n, count)),
        on if on == n => format!("true in {}", items_text(n, count)),
        on => format!("true in {} of {}", group_digits(on), items_text(n, count).trim_start_matches("all ")),
    }
}
