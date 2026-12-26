//! Items and samples found by what they hold: a level passed, a value, a text.

use std::ops::ControlFlow;

use eventfull_time::{Tick, TickSpan};
use eventfull_view::decode::CellValue;
use serde::{Deserialize, Serialize};

use crate::compare::ticks_of;
use crate::error::QueryError;
use crate::items::{Field, FieldValue, field};
use crate::names::TrackName;
use crate::page::{Rows, limit};
use crate::pick::{CellRead, ItemCells, Picked, channel, number};
use crate::range::Span;
use crate::read::{Holding, Tail, events_within, not_sealed, samples};
use crate::source::{Chosen, View};
use crate::text;
use crate::times::Times;

/// A fraction and a value this close, relative to their size, are the same one typed: an f32 holds 0.3 no better.
const SAME_FRACTION: f64 = 1e-7;
/// The same of a whole number typed, which an f32 holds as it is: only the scale of a sample rounds.
const SAME_WHOLE: f64 = 1e-12;

/// What is looked for, and where. Every condition given has to hold.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// The field or channel. Any field unless given; samples give their first channel.
    pub field: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// Values above this.
    pub above: Option<f64>,
    /// Values below this.
    pub below: Option<f64>,
    /// This value: a number, `0x1f`, `true`, or a whole text.
    pub equals: Option<String>,
    /// Texts with this in them, in either case.
    pub contains: Option<String>,
    /// Only the first of the items that match one after another. Samples always come so.
    pub edges: bool,
    /// The least time between two rows: `5ms`. Matches nearer to each other are one row, so a click that rings around
    /// the level is found once.
    pub gap: Option<String>,
    /// The most rows.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// The answer to the question `search`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchAnswer {
    /// The track.
    pub track: TrackName,
    /// The clock its times are on.
    pub clock: String,
    /// What was searched: `items` or `samples`.
    pub of: &'static str,
    /// Items or samples read for this page.
    pub read: u64,
    /// The items, or the stretches of samples, that match, in order of time.
    pub found: Rows<FoundRow>,
    /// Where reading stopped at its limit; `next` goes on from there.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// An item that matches, or samples in a row that do; with [SearchArgs::gap] those near to each other.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FoundRow {
    /// When it is.
    pub at: Span,
    /// The run it is from, as short as it can be typed.
    pub run: String,
    /// Its number in its run, the first one of samples; none while it is not in the file yet.
    pub number: Option<u64>,
    /// How many match: samples in a row, 1 for an item; with [SearchArgs::gap] all those of the row.
    pub count: u64,
    /// The field or channel that matches.
    pub field: String,
    /// Its value; of several the one furthest above or below the level, else the first.
    pub value: FieldValue,
    /// Its unit; empty for none.
    pub unit: String,
    /// All the fields of an item, the first one of several.
    pub fields: Vec<Field>,
    /// Fields not shown.
    pub fields_left: u64,
    /// Samples match from the first one read, or from a break: the stretch may start earlier. With [SearchArgs::gap] the
    /// row may go on that of the page before.
    pub open_start: bool,
    /// Samples match up to the last one read, or to a break: the stretch may end later. With [SearchArgs::gap] the row
    /// may go on on the next page.
    pub open_end: bool,
}

/// The value looked for, as typed and as each kind of value has it.
struct Exactly {
    text: String,
    whole: Option<i64>,
    number: Option<f64>,
    flag: Option<bool>,
}

impl Exactly {
    fn read(typed: &str) -> Self {
        let typed = typed.trim();
        let hex = typed.strip_prefix("0x").or_else(|| typed.strip_prefix("0X"));
        let whole = hex.map_or_else(|| typed.parse().ok(), |h| i64::from_str_radix(h, 16).ok());
        Self {
            text: typed.to_owned(),
            whole,
            number: whole.map(CellValue::Int).and_then(number).or_else(|| typed.parse().ok()),
            flag: typed.parse().ok(),
        }
    }

    fn is(&self, value: CellValue<'_>) -> bool {
        match value {
            CellValue::Int(x) if self.whole.is_some() => self.whole == Some(x),
            CellValue::Int(_) | CellValue::Number(_) => number(value).is_some_and(|x| self.is_number(x)),
            CellValue::Flag(b) => self.flag == Some(b),
            CellValue::Text(t) => t.trim() == self.text,
        }
    }

    #[expect(clippy::float_cmp, reason = "the same number, infinity too")]
    fn is_number(&self, x: f64) -> bool {
        let near = if self.whole.is_some() { SAME_WHOLE } else { SAME_FRACTION };
        self.number.is_some_and(|n| n == x || (n - x).abs() <= near * n.abs().max(x.abs()))
    }
}

/// The conditions.
struct Want {
    above: Option<f64>,
    below: Option<f64>,
    equals: Option<Exactly>,
    /// In lower case
    contains: Option<String>,
}

impl Want {
    fn new(args: &SearchArgs) -> Result<Self, QueryError> {
        let wrong = |name, why: &str| Err(QueryError::Argument { name, why: why.to_owned() });
        if args.above.is_some_and(f64::is_nan) || args.below.is_some_and(f64::is_nan) {
            return wrong("above", "a level is a number");
        }
        if args.above.zip(args.below).is_some_and(|(a, b)| a >= b) {
            return wrong("above", "it is under \"below\": both have to hold");
        }
        if args.contains.as_ref().is_some_and(|c| c.trim().is_empty()) {
            return wrong("contains", "it is empty");
        }
        let want = Self {
            above: args.above,
            below: args.below,
            equals: args.equals.as_deref().map(Exactly::read),
            contains: args.contains.as_ref().map(|c| c.trim().to_lowercase()),
        };
        if !want.is_level() && want.equals.is_none() && want.contains.is_none() {
            return Err(QueryError::Nothing(
                "say what to look for: \"above\", \"below\", \"equals\" or \"contains\"".to_owned(),
            ));
        }
        Ok(want)
    }

    fn is_level(&self) -> bool {
        self.above.is_some() || self.below.is_some()
    }

    fn is_between(&self, x: f64) -> bool {
        self.above.is_none_or(|a| x > a) && self.below.is_none_or(|b| x < b)
    }

    fn holds(&self, value: CellValue<'_>) -> bool {
        (!self.is_level() || number(value).is_some_and(|x| self.is_between(x)))
            && self.equals.as_ref().is_none_or(|e| e.is(value))
            && self
                .contains
                .as_ref()
                .is_none_or(|c| matches!(value, CellValue::Text(t) if t.to_lowercase().contains(c)))
    }

    /// The same of a sample.
    fn holds_number(&self, x: f64) -> bool {
        self.is_between(x) && !(self.is_level() && x.is_nan()) && self.equals.as_ref().is_none_or(|e| e.is_number(x))
    }

    /// Whether `x` says more of a stretch than `kept`: it is further past the one level given.
    fn is_further(&self, x: f64, kept: f64) -> bool {
        match (self.above, self.below) {
            (Some(_), None) => x > kept,
            (None, Some(_)) => x < kept,
            _ => false,
        }
    }
}

/// Where a page starts: `1200+3` after 3 items at tick 1200; `h` where the one before matched; `@1100` where it starts;
/// `~1150` where the last match ends, when a match that is near enough goes on its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    tick: i64,
    skip: u64,
    /// Whether what comes before matches too
    held: bool,
    previous: Option<i64>,
    matched: Option<i64>,
}

impl Mark {
    fn read(cursor: &str) -> Option<Self> {
        let (tick, rest) = cursor.split_once('+')?;
        let (rest, matched) = match rest.split_once('~') {
            Some((rest, matched)) => (rest, Some(matched.parse().ok()?)),
            None => (rest, None),
        };
        let (rest, previous) = match rest.split_once('@') {
            Some((rest, previous)) => (rest, Some(previous.parse().ok()?)),
            None => (rest, None),
        };
        let (skip, held) = rest.strip_suffix('h').map_or((rest, false), |skip| (skip, true));
        Some(Self {
            tick: tick.parse().ok()?,
            skip: skip.parse().ok()?,
            held,
            previous,
            matched,
        })
    }

    fn text(self) -> String {
        let held = if self.held { "h" } else { "" };
        let previous = self.previous.map(|p| format!("@{p}")).unwrap_or_default();
        let matched = self.matched.map(|m| format!("~{m}")).unwrap_or_default();
        format!("{}+{}{held}{previous}{matched}", self.tick, self.skip)
    }
}

/// What a page found.
#[derive(Default)]
struct Page {
    rows: Vec<FoundRow>,
    read: u64,
    next: Option<Mark>,
    cut: Option<i64>,
}

pub(crate) fn answer(view: &View<'_>, args: &SearchArgs) -> Result<SearchAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let holding = Holding::of(&chosen)?;
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;
    let want = Want::new(args)?;
    let limit = limit(args.limit)?;
    let gap = args.gap.as_deref().map(|typed| gap_of(&chosen, typed)).transpose()?;
    let wrong = || QueryError::Argument { name: "cursor", why: "not one of an answer".to_owned() };
    let mark = args.cursor.as_deref().map(|c| Mark::read(c).ok_or_else(wrong)).transpose()?;
    let span = match mark {
        Some(m) => TickSpan::new(Tick(m.tick.max(asked.start().0)), asked.end()).ok_or_else(wrong)?,
        None => asked,
    };
    let place = Place { view, chosen: &chosen, times: &times, span, mark, limit, gap };
    let page = match holding {
        Holding::Items => place.items(&want, args)?,
        Holding::Samples => place.samples(&want, args)?,
    };
    Ok(SearchAnswer {
        clock: times.name(),
        of: holding.text(),
        read: page.read,
        found: Rows {
            rows: page.rows,
            left: page.next.is_none().then_some(0),
            next: page.next.map(Mark::text),
        },
        cut_at: page.cut.and_then(|t| times.tick(t)),
        trouble: not_sealed(view, &chosen).into_iter().collect(),
        track: chosen.name,
    })
}

/// The least gap `typed`, in ticks of `chosen`.
fn gap_of(chosen: &Chosen, typed: &str) -> Result<i64, QueryError> {
    match ticks_of(chosen, "gap", typed)? {
        gap if gap > 0 => Ok(gap),
        _ => Err(QueryError::Argument { name: "gap", why: "it is longer than nothing: 5ms".to_owned() }),
    }
}

/// Where a page is searched.
struct Place<'p> {
    view: &'p View<'p>,
    chosen: &'p Chosen,
    times: &'p Times,
    span: TickSpan,
    mark: Option<Mark>,
    limit: usize,
    /// Matches nearer to each other than this are one row, in ticks
    gap: Option<i64>,
}

/// The items of the row being filled.
#[derive(Clone, Copy)]
struct Joined {
    first: i64,
    /// The end of the last match
    end: i64,
}

/// The field of an item that is looked at: one, or any.
enum Look<'a> {
    One(Picked<'a>),
    Any(ItemCells<'a>),
}

impl Look<'_> {
    /// The field of the item read last that matches.
    fn found(&self, want: &Want) -> Option<Field> {
        match self {
            Self::One(p) => p.value().filter(|v| want.holds(*v)).map(|v| field(&p.name(), v, p.unit())),
            Self::Any(cells) => {
                let holds = |c: &CellRead<'_>| want.holds(c.1);
                cells.iter().find(holds).map(|(name, value, unit)| field(name, value, unit))
            }
        }
    }
}

impl Place<'_> {
    /// Whether a match at `tick` goes on the row whose last match ends at `matched`.
    fn is_near(&self, matched: i64, tick: i64) -> bool {
        self.gap.is_some_and(|gap| tick.saturating_sub(matched) < gap)
    }

    /// Adds a match to `row`, the items of `joined` with it.
    fn join(&self, row: &mut FoundRow, joined: Joined, found: &Field, want: &Want) {
        row.count += 1;
        row.at = self
            .times
            .span(TickSpan::new(Tick(joined.first), Tick(joined.end)).unwrap_or(TickSpan::instant(Tick(joined.first))));
        let further = real(&found.value).zip(real(&row.value)).is_some_and(|(x, kept)| want.is_further(x, kept));
        if further {
            row.value = found.value.clone();
        }
    }

    fn items(&self, want: &Want, args: &SearchArgs) -> Result<Page, QueryError> {
        if want.is_level() && args.field.is_none() {
            return Err(QueryError::Argument {
                name: "field",
                why: "say which field is above or below".to_owned(),
            });
        }
        let mark = self.mark;
        let mut look = match &args.field {
            Some(name) => Look::One(Picked::new(self.view, self.chosen, name)),
            None => Look::Any(ItemCells::new(self.view, self.chosen)),
        };
        if let Look::One(p) = &mut look {
            p.previous = mark.and_then(|m| m.previous);
        }
        let skip = mark.filter(|m| m.tick == self.span.start().0).map_or(0, |m| m.skip);
        let mut held = mark.is_some_and(|m| m.held);
        let mut page = Page::default();
        // the end of the last match of the page before; then the items of the row being filled
        let carried = mark.and_then(|m| m.matched);
        let mut joined: Option<Joined> = None;
        // the tick of the last item seen and how many were seen there
        let mut seen = (i64::MIN, 0_u64);
        page.cut = events_within(self.view, self.chosen, self.span, &mut |e| {
            seen = if e.start == seen.0 { (seen.0, seen.1 + 1) } else { (e.start, 1) };
            if e.start == self.span.start().0 && seen.1 <= skip {
                return ControlFlow::Continue(());
            }
            let previous = match &mut look {
                Look::One(p) => {
                    let previous = p.previous.filter(|_| p.is_interval());
                    p.read(e);
                    previous
                }
                Look::Any(cells) => {
                    cells.read(e);
                    None
                }
            };
            let found = look.found(want);
            let before = std::mem::replace(&mut held, found.is_some());
            if let (Some(found), Some(j)) = (&found, &mut joined) {
                let is_near = self.is_near(j.end, e.start);
                if let Some(row) = page.rows.last_mut().filter(|_| is_near) {
                    j.end = j.end.max(e.end);
                    self.join(row, *j, found, want);
                    page.read += 1;
                    return ControlFlow::Continue(());
                }
            }
            if let Some(found) = found.filter(|_| !(args.edges && before)) {
                if page.rows.len() == self.limit {
                    page.next = Some(Mark {
                        tick: e.start,
                        skip: seen.1 - 1,
                        held: before,
                        previous,
                        matched: None,
                    });
                    return ControlFlow::Break(());
                }
                let cells = match &mut look {
                    Look::One(p) => &mut p.items,
                    Look::Any(cells) => cells,
                };
                // a length or an interval is known without the fields
                cells.read(e);
                let (fields, fields_left) = cells.fields();
                joined = Some(Joined { first: e.start, end: e.end });
                page.rows.push(FoundRow {
                    at: self.times.span(e.span()),
                    run: self.view.runs().of(e.run).short,
                    number: e.number,
                    count: 1,
                    field: found.name,
                    value: found.value,
                    unit: found.unit,
                    fields,
                    fields_left,
                    open_start: carried.is_some_and(|matched| self.is_near(matched, e.start)),
                    open_end: false,
                });
            }
            page.read += 1;
            ControlFlow::Continue(())
        })?;
        if let Some(cut) = page.cut {
            let previous = match &look {
                Look::One(p) if p.is_interval() => p.previous,
                _ => None,
            };
            let matched = joined.map(|j| j.end).or(carried).filter(|end| self.is_near(*end, cut));
            if let Some(row) = page.rows.last_mut().filter(|_| matched.is_some()) {
                row.open_end = true;
            }
            page.next = Some(Mark { tick: cut, skip: 0, held, previous, matched });
        }
        if let (Look::One(p), None) = (&look, mark) {
            if want.is_level() {
                p.has_numbers(page.read)
            } else {
                p.is_there(page.read)
            }?;
        }
        Ok(page)
    }

    fn samples(&self, want: &Want, args: &SearchArgs) -> Result<Page, QueryError> {
        let refused = |name, why: &str| Err(QueryError::Argument { name, why: why.to_owned() });
        if want.contains.is_some() {
            return refused("contains", "samples hold no texts");
        }
        if want.equals.as_ref().is_some_and(|e| e.number.is_none()) {
            return refused("equals", "samples hold numbers");
        }
        let channel = channel(self.chosen, args.field.as_deref())?;
        let mut page = Page::default();
        let mut open: Option<Stretch> = None;
        let mut before: Option<Tail> = None;
        // whether the sample before is known not to match: a page starts where a stretch does, unless it says it went on
        let mut known = self.mark.is_some_and(|m| !m.held);
        let carried = self.mark.and_then(|m| m.matched);
        let named = (channel.name.as_str(), channel.unit.as_str());
        let max = self.view.budget().samples(channel.width);
        page.cut = samples(self.view, self.chosen, (self.span, max), &mut |part, first, numbers| {
            if first == part.samples.start {
                if before.as_ref().is_some_and(|b| !part.follows(b)) {
                    page.rows.extend(open.take().map(|s| self.row(s, named)));
                    known = false;
                }
                before = Some(part.tail());
            }
            for (i, v) in (first..).zip(channel.of(numbers)) {
                let x = part.value(v);
                page.read += 1;
                if !want.holds_number(x) {
                    known = true;
                    if let Some(s) = &mut open {
                        s.goes_on = false;
                        if !part.tick(i).is_some_and(|tick| self.is_near(s.last, tick)) {
                            page.rows.extend(open.take().map(|s| self.row(s, named)));
                        }
                    }
                    continue;
                }
                let Some(tick) = part.tick(i) else { continue };
                // the sample before was near enough, this one may not be
                if open.as_ref().is_some_and(|s| !s.goes_on && !self.is_near(s.last, tick)) {
                    page.rows.extend(open.take().map(|s| self.row(s, named)));
                }
                if let Some(s) = &mut open {
                    (s.count, s.last, s.step, s.goes_on) = (s.count + 1, tick, part.step(), true);
                    if want.is_further(x, s.value) {
                        s.value = x;
                    }
                    continue;
                }
                if page.rows.len() == self.limit {
                    page.next = Some(Mark { tick, skip: 0, held: !known, previous: None, matched: None });
                    return ControlFlow::Break(());
                }
                open = Some(Stretch {
                    run: self.view.runs().of(part.run).short,
                    number: i,
                    first: tick,
                    last: tick,
                    step: part.step(),
                    count: 1,
                    value: x,
                    open_start: !known || carried.is_some_and(|matched| self.is_near(matched, tick)),
                    goes_on: true,
                });
            }
            ControlFlow::Continue(())
        })?;
        if let Some(cut) = page.cut {
            let held = open.as_ref().is_some_and(|s| s.goes_on);
            let matched = open.as_ref().map(|s| s.last).or(carried).filter(|last| self.is_near(*last, cut));
            page.next = Some(Mark { tick: cut, skip: 0, held, previous: None, matched });
            if let Some(s) = &mut open {
                s.goes_on = held || matched.is_some();
            }
        }
        page.rows.extend(open.map(|s| self.row(s, named)));
        Ok(page)
    }

    fn row(&self, s: Stretch, (field, unit): (&str, &str)) -> FoundRow {
        #[expect(clippy::cast_possible_truncation, reason = "the ticks of one step")]
        let end = s.last.saturating_add((s.step.round() as i64).max(1));
        let span = TickSpan::new(Tick(s.first), Tick(end)).unwrap_or(TickSpan::instant(Tick(s.first)));
        FoundRow {
            at: self.times.span(span),
            run: s.run,
            number: Some(s.number),
            count: s.count,
            field: text::name(field),
            value: FieldValue::Number(s.value),
            unit: unit.to_owned(),
            fields: Vec::new(),
            fields_left: 0,
            open_start: s.open_start,
            open_end: s.goes_on,
        }
    }
}

/// Samples in a row that match, or that are near enough to each other.
struct Stretch {
    run: String,
    number: u64,
    first: i64,
    last: i64,
    step: f64,
    count: u64,
    value: f64,
    open_start: bool,
    /// Whether the last sample read matches
    goes_on: bool,
}

/// A value as a number; none for a text or a flag.
fn real(value: &FieldValue) -> Option<f64> {
    match value {
        FieldValue::Int(x) => number(CellValue::Int(*x)),
        FieldValue::Number(x) => Some(*x),
        FieldValue::Flag(_) | FieldValue::Text(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_reads_as_it_is_written() {
        for (tick, skip, held, previous, matched) in [
            (5, 0, false, None, None),
            (-3, 7, true, None, None),
            (9, 1, true, Some(-8), None),
            (0, 0, false, Some(2), Some(-1)),
            (0, 0, true, None, Some(3)),
        ] {
            let mark = Mark { tick, skip, held, previous, matched };
            assert_eq!(Mark::read(&mark.text()), Some(mark));
        }
        for bad in ["", "5", "5+", "5+h", "x+1", "5+1@", "5+1@x", "5+1~", "5+1~2@3"] {
            assert_eq!(Mark::read(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_value_is_found_as_it_is_typed() {
        let is = |typed: &str, value| Exactly::read(typed).is(value);
        assert!(is("0x1F", CellValue::Int(31)) && is("31", CellValue::Int(31)) && is("31", CellValue::Number(31.0)));
        assert!(is("0.1", CellValue::Number(f64::from(0.1_f32))) && !is("0.1", CellValue::Number(0.1001)));
        assert!(!is("10000001", CellValue::Number(10_000_000.0)));
        assert!(is("true", CellValue::Flag(true)) && !is("1", CellValue::Flag(true)));
        assert!(is(" Idle ", CellValue::Text("Idle")) && !is("idle", CellValue::Text("Idle")));
        assert!(!is("9007199254740993", CellValue::Int(9_007_199_254_740_992)), "whole numbers to the last digit");
    }
}
