//! A graph of one number of an events track's items (TRK-9): the lane of a series, laid out from the items themselves.
//!
//! [layout_items_into] takes the items of an events track, the decoders of its layers and the path of a number in
//! them ([TrackDecoder::graphs](crate::decode::TrackDecoder::graphs) lists the paths), and fills a [SeriesLane]: the
//! painters, the cursor's readout and the card are those of a series lane. Items come when they come, so there is no
//! grid of samples: a line goes through each item where a point holds one at most, else columns a point wide fold
//! what lies in them.
//!
//! Between two items a line either holds the last number or goes straight to the next ([Between]). A property told on
//! change holds: its value is the last one told, up to the live edge or to where its source was lost.

mod blocks;
mod fold_hash;
mod pen;

use eventfull_store::StoreError;
use eventfull_time::{FloatSecs, Tick, TickSpan};
use exact_units::Magnitude;

use super::cursor::{self, CursorReadout, CursorSample, CursorValue, HeldSample};
use super::range::RangeRule;
use super::read::Chan;
use super::{
    Answered, DOTS_FROM_PX, ENVELOPE_FROM_SAMPLES_PER_PX, Extents, SeriesLane, SeriesLaneError, SeriesLaneInput, ValueAxis, along_ext,
    card, lanes, through, value_maps, value_ticks,
};
use crate::decode::{LayerDecoders, NumberField};
use crate::events::{EventLayers, Part, known_from};
use blocks::{BLOCK_ITEMS, placed};
use pen::{At, Folded, Pen};

pub use blocks::NumberBlocks;

/// The widest block of items, in points, drawn from its summary: a wider one from its items.
const BLOCK_PX_MAX: f64 = 1.0;

/// What a graph draws between two items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Between {
    /// The number holds until the next item, the last one up to the live edge: a property told on change, a state.
    #[default]
    Held,
    /// A straight line from item to item: a stream of samples.
    Line,
}

/// The number of an events track's items a graph draws.
#[derive(Clone, Copy)]
pub struct ItemNumbers<'a, 'r> {
    /// The items: one run's reads, or a track's layers.
    pub items: EventLayers<'a, 'r>,
    /// What decodes them, a decoder per layer.
    pub decoders: LayerDecoders<'a>,
    /// The number's path in an item ([crate::decode::GraphFields::paths]).
    pub path: &'a str,
    /// What is drawn between two items.
    pub between: Between,
    /// Where the number is unknown, on the track's clock, in order and apart: its gaps. Nothing is drawn over them. After
    /// one that ends before the next item a number held goes on: it was told again and had not changed.
    pub unknown: &'a [TickSpan],
    /// How the value range follows the numbers. Without bounds given it is the one around every number read so far.
    pub rule: RangeRule,
}

impl<'a> ItemNumbers<'a, '_> {
    fn what(&self) -> (LayerDecoders<'a>, &'a str) {
        (self.decoders, self.path)
    }

    /// Ends `pen`'s line at each gap between its last number and tick `to`, where the next item starts or nothing more is
    /// known, and goes on after it. `along` places a tick; gaps that end within a point of each other are one.
    fn cut(&self, pen: &mut Pen<'_>, (to, drawn): (i64, &through::Drawn), along: impl Fn(i64) -> f64) {
        while let Some(from) = pen.last_tick() {
            let first = self.unknown.partition_point(|g| g.start().0 <= from);
            let before = |g: &TickSpan| g.start().0 < to;
            let Some(gap) = self.unknown.get(first).filter(|g| before(g)) else {
                return;
            };
            // those before the window are passed by a search, never one by one
            let ends = |g: &TickSpan| before(g) && g.end().0 < to;
            let near = if ends(gap) { along(gap.end().0) + 1.0 } else { f64::NEG_INFINITY };
            let past = self.unknown.partition_point(|g| ends(g) && (g.end().0 <= drawn.lo || along(g.end().0) < near));
            let last = self.unknown.get(first.max(past.saturating_sub(1))).unwrap_or(gap);
            let end = last.end().0;
            pen.gap(along(gap.start().0), (end < to && end <= drawn.hi).then(|| (along(end), end)));
        }
    }
}

/// The items one part shows in one range of the track's ticks.
struct Shown<'a, 'r> {
    part: Part<'a, 'r>,
    /// The run's ordinals drawn: those in the window, the one before it and the one after.
    ordinals: std::ops::Range<u64>,
    /// How many start in the window.
    inside: u64,
    drawn: through::Drawn,
}

/// Lays out the graph of `numbers` over `input`'s axis into `out`, refilling its lists in place, the numbers read kept
/// in `kept` from one layout to the next.
///
/// The unit is the number's own; [SeriesLaneInput::unit] stands in until an item held one. [SeriesLaneInput::end] is
/// the live edge of a growing track, up to which the last number holds. The budget, the channels and the wrap of the
/// input say nothing here. A layout decodes [NumberBlocks::READ_ITEMS_MAX] items at most;
/// [NumberBlocks::pending] says whether another would read on.
///
/// # Errors
///
/// The store failed a read, or the track is on another clock than the axis with no map between them.
pub fn layout_items_into(
    numbers: &ItemNumbers<'_, '_>,
    input: &SeriesLaneInput<'_>,
    kept: &mut NumberBlocks,
    out: &mut SeriesLane,
) -> Result<(), SeriesLaneError> {
    out.clear();
    kept.begin();
    let (axis, len) = (input.axis, input.axis.len_px());
    out.pan_anchor = axis.pan_anchor();
    through::drawn(input, &mut out.scratch.drawn)?;
    lanes(&mut out.lanes, &mut out.texts, input.across_px, (1, 1, &[]), false);
    crate::colour::axes_into(input.names, &mut out.axes);
    out.dropped = crate::dropped::mark_by(numbers.items.dropped(), axis, through::seconds_of(input));

    let shown = shown(numbers, &out.scratch.drawn)?;
    #[expect(clippy::cast_precision_loss, reason = "a drawn scale")]
    let per_px = shown.iter().map(|s| s.inside).sum::<u64>() as f64 / len.max(1.0);
    let envelope = per_px > ENVELOPE_FROM_SAMPLES_PER_PX;
    out.samples_per_px = per_px;
    out.dots = !envelope && per_px * DOTS_FROM_PX <= 1.0;
    out.answered = Some(Answered::Samples);
    let given = given_axis(numbers.rule, input);
    let fit = given.map_or((f64::NEG_INFINITY, f64::INFINITY), |a| a.fit_bounds());

    Chan::reset(&mut out.scratch.chans, 1);
    if let Some(chan) = out.scratch.chans.first_mut() {
        let mut pen = Pen::new(chan, (numbers.between, envelope), (len, fit, out.pan_anchor));
        for s in &shown {
            draw(numbers, (s, input), kept, &mut pen)?;
        }
    }

    let field = kept.field().cloned();
    let input = SeriesLaneInput {
        unit: field.as_ref().map_or(input.unit, NumberField::unit),
        ..*input
    };
    let follows = given.is_none() && input.value.auto.follows();
    let whole = given.unwrap_or_else(|| known_axis(numbers.rule, &input, kept));
    value_maps(out, |_| whole, &input);
    out.scratch.shown.clear();
    out.scratch.shown.resize(out.lanes.len(), None);
    out.add_chans(Magnitude::ONE, (envelope, None), len);
    let axis = if follows {
        out.follow_shown(&input).unwrap_or(whole)
    } else {
        whole
    };
    out.axis = Some(axis);
    value_ticks(out, &input);
    out.cursor = value_at(numbers, (&input, axis), (input.cursor, false), (kept, out))?;
    out.hover = value_at(numbers, (&input, axis), (input.hover, true), (kept, out))?;
    out.pointed = card::pointed_item(&input, envelope, out);
    Ok(())
}

/// The axis a person gave or fitted; None where it is the numbers'.
fn given_axis(rule: RangeRule, input: &SeriesLaneInput<'_>) -> Option<ValueAxis> {
    match (&input.value.fitted, rule) {
        (Some(e), _) if e.whole().is_some() => Some(input.value.axis_around(e)),
        (_, RangeRule::Bounds(b)) if !input.value.auto.follows() => Some(b.axis(input.value.scale)),
        _ => None,
    }
}

/// The axis around every number read so far, or, as [RangeRule::Fixed] says, around the first ones read whole.
fn known_axis(rule: RangeRule, input: &SeriesLaneInput<'_>, kept: &mut NumberBlocks) -> ValueAxis {
    if kept.first_range.is_none() && !kept.pending() {
        kept.first_range = kept.known();
    }
    let range = match rule {
        RangeRule::Fixed => kept.first_range.or(kept.known()),
        _ => kept.known(),
    };
    let mut data = Extents::default();
    if let Some((lo, hi)) = range {
        data.add(Magnitude::ONE, lo, hi);
    }
    input.value.axis_around(&data)
}

/// The items to draw in the ranges `drawn` of the track's ticks, a part of a layer each.
fn shown<'a, 'r>(numbers: &ItemNumbers<'a, 'r>, drawn: &[through::Drawn]) -> Result<Vec<Shown<'a, 'r>>, StoreError> {
    let mut out = Vec::new();
    for &d in drawn {
        for part in numbers.items.parts() {
            // it holds nothing on into the window
            if part.to.is_some_and(|to| to <= d.lo) {
                continue;
            }
            let from = part.lower_bound(d.lo)?;
            let to = part.lower_bound(d.hi.saturating_add(1))?.max(from);
            let ordinals = from.saturating_sub(1).max(part.own.start)..to.saturating_add(1).min(part.own.end);
            // it starts after the window
            if from == part.own.start && to == from {
                continue;
            }
            out.push(Shown { ordinals, inside: to - from, drawn: d, part });
        }
    }
    Ok(out)
}

/// Draws the items `s` with `pen`, and what holds after them.
fn draw(
    numbers: &ItemNumbers<'_, '_>,
    (s, input): (&Shown<'_, '_>, &SeriesLaneInput<'_>),
    kept: &mut NumberBlocks,
    pen: &mut Pen<'_>,
) -> Result<(), StoreError> {
    let (part, reads) = (&s.part, s.part.reads);
    let along = |t: i64| along_ext(input.axis, s.drawn.aff.x(Tick(t)));
    let at = |o: u64, start: i64| placed(reads, start).map(|tick| At { along: along(tick), index: part.lane(o), tick });
    let cut = |pen: &mut Pen<'_>, to: i64| numbers.cut(pen, (to, &s.drawn), along);
    let sealed = kept.settled_end(part.index, reads)?;
    let mut o = s.ordinals.start;
    while o < s.ordinals.end {
        let k = o / BLOCK_ITEMS;
        let block = k * BLOCK_ITEMS..(k + 1) * BLOCK_ITEMS;
        let next = block.end.min(s.ordinals.end);
        // a block of sealed items of this part alone is kept; the others change or are cut
        let whole = block.end <= sealed && part.own.start <= block.start && block.end <= part.own.end;
        if !whole {
            for o in o..next {
                match kept.item(numbers.what(), (part.index, reads), o)? {
                    Some(item) => {
                        if let Some(at) = at(o, item.start) {
                            cut(pen, at.tick);
                            pen.item(item.value, at);
                        }
                    }
                    None => pen.lift(None),
                }
            }
            o = next;
            continue;
        }
        let Some(sum) = kept.summary(numbers.what(), part, k)? else {
            // not read yet: a gap, never a line over it
            pen.lift(None);
            o = next;
            continue;
        };
        let ends = at(block.start, sum.starts.0).zip(at(block.end - 1, sum.starts.1));
        if pen.envelope
            && block == (o..next)
            && let Some((a, b)) = ends
            && b.along - a.along <= BLOCK_PX_MAX
        {
            let folded = Folded { min: sum.min, max: sum.max, sum: sum.sum, count: sum.count };
            cut(pen, a.tick);
            pen.block(folded, (a.along, b.along), (a.index, b.index), sum.last.map(|v| (v, b)));
            o = next;
            continue;
        }
        match kept.items(numbers.what(), part, k)? {
            Some(items) => {
                for (o, item) in block.zip(items.iter()).filter(|(i, _)| (o..next).contains(i)) {
                    if let Some(item) = item
                        && let Some(at) = at(o, item.start)
                    {
                        cut(pen, at.tick);
                        pen.item(item.value, at);
                    }
                }
            }
            None => pen.lift(None),
        }
        o = next;
    }
    // the last item of the part drawn: its number holds to where the part ends, or to the live edge
    let until = (s.ordinals.end == part.own.end).then(|| part.to.or(input.end.map(|e| e.0))).flatten();
    if let Some(until) = until {
        // the live edge is known too, the end of a part is not its own
        cut(pen, if part.to.is_some() { until } else { until.saturating_add(1) });
    }
    pen.lift(until.map(along));
    Ok(())
}

/// The item a tick falls on: the last at or before it, and the one after.
struct Found {
    index: u64,
    /// Its start, or where its number was known again after a gap.
    tick: i64,
    value: Option<f64>,
    next: Option<(i64, Option<f64>)>,
}

/// The item of `numbers` whose number holds at the track's tick `t`; None before the first, past what the last covers and
/// in a gap.
fn found(numbers: &ItemNumbers<'_, '_>, (t, end): (i64, Option<i64>), kept: &mut NumberBlocks) -> Result<Option<Found>, StoreError> {
    let mut out = None;
    for part in numbers.items.parts() {
        let past = part.lower_bound(t.saturating_add(1))?;
        if past == part.own.start {
            break;
        }
        let covered = part.to.is_none_or(|to| t < to);
        let mut read = |o: u64| -> Result<Option<(i64, Option<f64>)>, StoreError> {
            let item = kept.item(numbers.what(), (part.index, part.reads), o)?;
            Ok(item.and_then(|i| Some((placed(part.reads, i.start)?, i.value))))
        };
        let next = if past < part.own.end { read(past)? } else { None };
        let holds = match (next, part.to) {
            (Some(_), _) | (None, Some(_)) => covered,
            (None, None) => end.is_some_and(|e| t <= e),
        };
        // a number held is known again after a gap, a line is not
        let known = |tick: i64| known_from(numbers.unknown, tick, t).filter(|from| *from == tick || numbers.between == Between::Held);
        out = read(past - 1)?.and_then(|(start, value)| {
            let tick = if start == t { Some(t) } else { known(start).filter(|_| holds) }?;
            Some(Found { index: part.lane(past - 1), tick, value, next })
        });
    }
    Ok(out)
}

/// The number at the axis' tick `shown`, the pointer's or the cursor's, as the lane writes it.
fn value_at(
    numbers: &ItemNumbers<'_, '_>,
    (input, axis): (&SeriesLaneInput<'_>, ValueAxis),
    (shown, pointer): (Option<Tick>, bool),
    (kept, out): (&mut NumberBlocks, &mut SeriesLane),
) -> Result<Option<CursorValue>, StoreError> {
    let Some((shown, t)) = shown.and_then(|s| Some((s, through::track_tick(input, s)?))) else {
        return Ok(None);
    };
    let seconds = through::seconds_of(input);
    let along = |t: i64| along_ext(input.axis, seconds(t));
    let a = along(t.0);
    if !(0.0..=input.axis.len_px()).contains(&a) {
        return Ok(None);
    }
    let found = found(numbers, (t.0, input.end.map(|e| e.0)), kept)?;
    let straight = numbers.between == Between::Line && input.readout == CursorReadout::Interpolated;
    let value = found.as_ref().and_then(|f| {
        let v = f.value?;
        match f.next {
            Some((tick, Some(w))) if straight && tick > f.tick => {
                #[expect(clippy::cast_precision_loss, reason = "a share of the ticks between two items")]
                let share = (t.0 - f.tick) as f64 / (tick - f.tick) as f64;
                Some(v + (w - v) * share)
            }
            _ => Some(v),
        }
    });
    let at = match &found {
        Some(f) if value.is_some() && f.tick == t.0 => CursorSample::Exact(f.index),
        Some(f) if value.is_some() && f.next.is_some() => CursorSample::Between(f.index, f.index + 1),
        Some(f) if value.is_some() => CursorSample::Past(f.index),
        _ => CursorSample::NoData,
    };
    let super::Scratch { steady, at_cursor, at_pointer, .. } = &mut out.scratch;
    let axis_of = |_: usize| (0, axis);
    let mut forms = cursor::Forms {
        unit: input.unit,
        digits: input.digits,
        from: input.digits_from,
        width: input.width,
        axis_of: &axis_of,
        rows: &mut steady.rows,
        channels: if pointer { &mut steady.pointer } else { &mut steady.cursor },
        made: &mut steady.made,
    };
    let reads = if pointer { at_pointer } else { at_cursor };
    let texts = cursor::one_text(value, &mut forms, (&mut out.texts, reads));
    let held = found.filter(|_| value.is_some() && !straight).map(|f| {
        let age = input.clock.ticks_per_second().filter(|_| t.0 > f.tick).map(|rate| {
            let (per_s, den) = rate.parts();
            #[expect(clippy::cast_precision_loss, reason = "an item's age, shown to two digits")]
            let age = (t.0 - f.tick) as f64 * den as f64 / per_s as f64;
            let kept = if pointer { &mut steady.pointer_age } else { &mut steady.cursor_age };
            out.texts.push_fmt(format_args!("{}", cursor::age_shown(kept, FloatSecs::of(age))))
        });
        HeldSample { index: f.index, tick: Tick(f.tick), along: along(f.tick), age }
    });
    Ok(Some(CursorValue { tick: shown, along: a, at, texts, held }))
}
