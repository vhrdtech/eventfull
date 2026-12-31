//! The packet lane's layout (E14, frame v02): with time down, an events track's items as rows of decoded fields.
//!
//! A row is one line [ROW_PX] along: a tick at the item's exact time on the column's edge, Δ to the previous item, the
//! direction, the id, the length, the decoded line (the message name, then `field=value unit` pairs) and the raw bytes
//! at the far edge. A column drops parts as it narrows ([Parts::for_width]). Where the next item starts lines further
//! on, the decoded line wraps over them, fields included ([WRAP_LINES_MAX]), and is cut only on its last line. Rows nearer than one line merge into a
//! group (S8, [RowRule]), counted from each row's start: a band over the group's extent with a density bar per
//! [BIN_PX](crate::events::BIN_PX), its count, its ids with their counts and its warnings. Errors never merge into it
//! (TL-42): they are rows of their own on top, merging only with errors, and a group's line steps past them. Items on
//! one tick form a group "on one tick", never spread apart.
//!
//! The rows come from the event lane's reads, cells and bins with the row rule in place of the glyph rule, so a
//! packet lane costs what an event lane does, and panning never changes what merges. The layout answers along and
//! across; a painter maps both by [Orientation]. Texts never turn.

mod card;
mod moved;
mod text;

use std::ops::Range;

use eventfull_store::JoinedReads;
use eventfull_time::Clock;
use shrink_wrap::prelude::*;

use crate::axis::{Orientation, TimeAxis};
use crate::decode::{Direction, LayerDecoders, Packet, TrackDecoder};
use crate::digits::Grouped;
use crate::events::{
    BinCache, CountScale, EventLane, EventLaneError, EventLaneInput, EventLayer, EventLayers, FlagTable, Glyph, GroupGlyph, Mark, Severity,
    merge,
};
use crate::texts::{Text, TextList, Texts};
use crate::time_text::duration_on;

pub use card::{BitCell, Card, CardField, Placed};
pub use text::{ELLIPSIS, ROW_BYTES_MAX};

/// How an events track's lane draws its items, saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum LaneLook {
    /// Packet rows with time down where the track's decoder gives packets, else glyphs.
    #[default]
    Auto,
    /// Glyphs, merged by the glyph rule (E3).
    Glyphs,
    /// Packet rows with time down; glyphs with time across, where a row has no room.
    Packets,
}

/// Where a packet lane's rows merge into groups (S8), saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum RowRule {
    /// Rows starting less than one line ([ROW_PX]) apart merge (the pick).
    #[default]
    Line,
    /// The glyph rule's 3 point gap: rows stay apart down to 3 points, a row's texts drawn only where the next row is
    /// a line away.
    Glyph,
}

/// One packet row along the axis, in points.
pub const ROW_PX: f64 = 16.0;

/// What one row drops first as its column narrows: below this many points across, the raw bytes go.
pub const RAW_FROM_PX: f64 = 520.0;
/// ... below this, the decoded fields (the message name stays).
pub const FIELDS_FROM_PX: f64 = 240.0;
/// ... below this, Δ to the previous item.
pub const DELTA_FROM_PX: f64 = 200.0;
/// ... below this, the length.
pub const LEN_FROM_PX: f64 = 160.0;
/// The tick at a row's exact time on the column's edge, across, in points.
pub const TICK_PX: f64 = 5.0;
/// Where a row's first text starts across, in points.
pub const TEXT_FROM_PX: f64 = 8.0;
/// Room for Δ across, right-aligned in it, in points: nine characters, "~+1.05 ms".
pub const DELTA_PX: f64 = 54.0;
/// Room for the direction's arrow across, in points.
pub const DIR_PX: f64 = 12.0;
/// The least room an id takes across, in points.
pub const ID_MIN_PX: f64 = 36.0;
/// Room for the length across, in points.
pub const LEN_PX: f64 = 30.0;
/// Between parts of a row across, in points.
pub const PART_GAP_PX: f64 = 6.0;
/// The least room a decoded line is drawn in, in points.
pub const LINE_MIN_PX: f64 = 20.0;
/// Lines a row's decoded line wraps over at most past its first, where the next item leaves them free.
pub const WRAP_LINES_MAX: usize = 8;
/// A group's density bars reach at most this far across, in points.
pub const BARS_PX: f64 = 44.0;
/// Where a group's count starts across, in points: past its bars.
pub const GROUP_TEXT_FROM_PX: f64 = 56.0;
/// The least room a group's ids are drawn in, in points.
pub const IDS_MIN_PX: f64 = 40.0;
/// A group taller than this along says how long it lasts under its line, in points.
pub const OVER_FROM_PX: f64 = 30.0;
/// Items of a group read for its ids and warnings; a larger group names those of its first items and says so.
pub const IDS_SAMPLE_MAX: u64 = 32;
/// Ids a group names with their counts; the rest are counted (`+3`).
pub const IDS_NAMED_MAX: usize = 3;
/// Ids a group names with its fields dropped.
pub const IDS_NAMED_NARROW: usize = 1;

/// Which parts of a packet row a column shows, from its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Parts {
    /// Δ to the previous item.
    pub delta: bool,
    /// The length.
    pub len: bool,
    /// The decoded fields after the message name.
    pub fields: bool,
    /// The raw bytes at the far edge.
    pub raw: bool,
}

impl Parts {
    /// The parts a column `across_px` wide shows: raw bytes go first, then fields, then Δ, then the length.
    pub fn for_width(across_px: f64) -> Self {
        Self {
            delta: across_px >= DELTA_FROM_PX,
            len: across_px >= LEN_FROM_PX,
            fields: across_px >= FIELDS_FROM_PX,
            raw: across_px >= RAW_FROM_PX,
        }
    }
}

/// One packet row: an item drawn alone on its own line.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The middle of its line along the axis, held a half line inside the lane: a row at the edge is drawn whole.
    pub line: f64,
    /// Where its item starts along the axis, held to the lane: its tick.
    pub at: f64,
    /// Its item's ordinal.
    pub ordinal: u64,
    /// Its item's flags.
    pub flags: u32,
    /// How bad it is.
    pub severity: Severity,
    /// Its id's colour category, from its flags or its payload (TL-40).
    pub category: Option<u8>,
    /// In the errors' pass, drawn over everything else.
    pub error: bool,
    /// The selected item: drawn outlined, its card under it.
    pub selected: bool,
    /// Its texts are drawn: false for a row an error row covers, or one the next row crowds under the glyph rule.
    pub shown: bool,
    /// Δ to the previous item, right-aligned to [TEXT_FROM_PX] + [DELTA_PX]; empty when not shown.
    pub delta: Text,
    /// Which way it went.
    pub direction: Option<Direction>,
    /// Where its direction's arrow starts across.
    pub direction_at: f64,
    /// Its id, and where it starts across.
    pub id: Text,
    /// ... where its id starts across.
    pub id_at: f64,
    /// Its length, `[8]`, and where it starts across.
    pub len: Text,
    /// ... where its length starts across.
    pub len_at: f64,
    /// Its decoded line's first line, cut to its room where it does not wrap, and where it starts across.
    pub text: Text,
    /// ... its further lines, each [ROW_PX] past the one before, from [Self::more_at] across.
    pub more: TextList,
    /// ... where its further lines start across: under its id, past Δ and the direction.
    pub more_at: f64,
    /// ... where its decoded line starts across.
    pub text_at: f64,
    /// Its raw bytes, right-aligned to the column's far edge less [TEXT_FROM_PX].
    pub raw: Text,
}

impl Row {
    /// The middle of its last line along: [Self::line] unless its decoded line wraps.
    #[expect(clippy::cast_precision_loss, reason = "at most WRAP_LINES_MAX lines")]
    pub fn last_line(&self) -> f64 {
        self.line + self.more.len() as f64 * ROW_PX
    }
}

/// Rows merged into one band: their items started less than a line apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The band along the axis, from: at least its own line, held to the lane.
    pub along0: f64,
    /// ... to.
    pub along1: f64,
    /// Where its items lie along the axis, from its first start to its latest end, held to the lane: its bracket.
    pub at0: f64,
    /// ... to.
    pub at1: f64,
    /// The middle of its first line along: under the lane's start when the edge cuts it, past any error row.
    pub line: f64,
    /// The middle of the line saying how long it lasts, when it is tall enough to have one.
    pub over_line: Option<f64>,
    /// Its items.
    pub ordinals: Range<u64>,
    /// Items it stands for; an error group counts only the errors it knows of.
    pub count: u64,
    /// Whether the count is known.
    pub exact: bool,
    /// Its items' flags, ORed.
    pub flags: u32,
    /// The worst of them.
    pub severity: Severity,
    /// In the errors' pass: errors merged only with errors, drawn over everything else.
    pub error: bool,
    /// Drawn as unknown: some items' flags unread where flags change what is drawn ([Mark::unknown]).
    pub unknown: bool,
    /// Its density bars in the lane's ([PacketLane::bars]), one per `bar_px` from `bars_from`,
    /// each a share of [BARS_PX].
    pub bars: Range<usize>,
    /// Where the first bar starts along the axis.
    pub bars_from: f64,
    /// A bar's points along.
    pub bar_px: f64,
    /// Its count: `×20`, `2 errors`; at [GROUP_TEXT_FROM_PX] across.
    pub count_text: Text,
    /// Its ids with their counts, `0x2A0 ×6 · 0x123 ×5 · +3`, cut to its room; where they start across.
    pub ids: Text,
    /// ... where its ids start across.
    pub ids_at: f64,
    /// Its warnings, `⚠ 3`, right-aligned to the far edge less [TEXT_FROM_PX]; empty for none.
    pub warnings: Text,
    /// How long it lasts, `over 10.85 ms`, on [Self::over_line].
    pub over: Text,
}

/// What a packet lane is laid out from, besides the track's reads and decoder.
pub struct PacketLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// The column's width across the axis, in points.
    pub across_px: f64,
    /// What the track's flag bits mean.
    pub flags: &'a FlagTable,
    /// The count a group's density bars draw full at.
    pub scale: CountScale,
    /// Where rows merge (S8).
    pub rows: RowRule,
    /// A text's width in points, in the row font.
    pub width: &'a dyn Fn(&str) -> f64,
    /// The selected item's ordinal: its row is outlined and its card laid out.
    pub selected: Option<u64>,
}

/// The bars of the groups laid out so far, and the items of each.
type Bars<'a> = (&'a mut Vec<f64>, &'a mut Vec<Range<u64>>);

/// A packet lane laid out. Laid out again into the same value ([layout_into]), it keeps its room: a warm frame
/// allocates nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PacketLane {
    /// The column's width across.
    pub across_px: f64,
    /// The parts its rows show.
    pub parts: Option<Parts>,
    /// The rows: the normal pass in along order, then the errors' rows.
    pub rows: Vec<Row>,
    /// The groups: the normal pass in along order, then the errors' groups.
    pub groups: Vec<Group>,
    /// The selected item's card, its room kept; [Self::card] says whether it is laid out.
    card: Card,
    has_card: bool,
    /// The groups' density bars.
    pub bars: Vec<f64>,
    /// The items of each of [Self::bars], as [EventLane] names its bars'.
    bar_items: Vec<Range<u64>>,
    events: EventLane,
    texts: Texts,
    scratch: Scratch,
}

/// What a layout fills anew, kept for its room.
#[derive(Debug, Clone, Default)]
struct Scratch {
    packet: Packet,
    /// The ids a group's sampled items carry, each with its count.
    ids: Texts,
    tally: Vec<(Text, u32)>,
    /// The middles of the lines with texts so far: the errors', then each shown row's and group's.
    taken: Vec<f64>,
}

impl PartialEq for Scratch {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl PacketLane {
    /// The text `t` of a row, group or card of this lane; empty for one of another lane.
    pub fn text(&self, t: Text) -> &str {
        self.texts.get(t)
    }

    /// The texts of list `l` of a row of this lane: its wrapped lines ([Row::more]).
    pub fn text_list(&self, l: TextList) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.texts.list(l)
    }

    /// The items of each of [Self::bars], in the lane's numbering; no items for a bar that only shares those of the bars
    /// beside it.
    pub(crate) fn bar_items(&self) -> &[Range<u64>] {
        &self.bar_items
    }

    /// The bars of `group`, a group of this lane.
    pub fn bars(&self, group: &Group) -> &[f64] {
        self.bars.get(group.bars.clone()).unwrap_or_default()
    }

    /// The selected item's card, when its row is in view.
    pub fn card(&self) -> Option<&Card> {
        self.has_card.then_some(&self.card)
    }

    /// The event lane the rows were merged in: its dropped stretch and where it stopped reading.
    pub fn events(&self) -> &EventLane {
        &self.events
    }

    /// The items under `along`: an error row's or group's first, then a row's, then a group's band.
    pub fn at(&self, along: f64) -> Option<Range<u64>> {
        let half = ROW_PX / 2.0;
        let row = |r: &&Row| along >= r.line - half && along <= r.last_line() + half;
        let group = |g: &&Group| along >= g.along0 && along <= g.along1;
        let one = |o: u64| o..o + 1;
        self.rows
            .iter()
            .filter(|r| r.error)
            .find(row)
            .map(|r| one(r.ordinal))
            .or_else(|| self.groups.iter().filter(|g| g.error).find(group).map(|g| g.ordinals.clone()))
            .or_else(|| self.rows.iter().filter(|r| !r.error).find(row).map(|r| one(r.ordinal)))
            .or_else(|| self.groups.iter().filter(|g| !g.error).find(group).map(|g| g.ordinals.clone()))
    }

    fn clear(&mut self, across_px: f64) {
        self.across_px = across_px;
        self.parts = None;
        self.rows.clear();
        self.groups.clear();
        self.has_card = false;
        self.bars.clear();
        self.bar_items.clear();
        self.texts.clear();
        self.scratch.taken.clear();
    }
}

/// Lays out the packet lane of the events track `reads` over `input.axis` into `lane`, its items decoded by
/// `decoder`, keeping its room.
///
/// Given the track's `bins`, a dense window reads from them, as an event lane does. On an error the lane is left
/// empty.
pub fn layout_into(
    reads: &JoinedReads<'_>,
    input: &PacketLaneInput<'_>,
    decoder: &TrackDecoder,
    bins: Option<&mut BinCache>,
    lane: &mut PacketLane,
) -> Result<(), EventLaneError> {
    let bins = bins.map_or(&mut [][..], core::slice::from_mut);
    layout_by(EventLayers::One(reads), input, LayerDecoders::One(decoder), bins, lane)
}

/// Lays out the packet lane of an events track over its `layers` into `lane`, as [layout_into] does for one run, each
/// layer's items decoded by its decoder of `decoders`: one for all, or each run's (TL-90).
///
/// The lane shows the items each layer shows, numbered on from one layer to the next ([EventLayers]); `bins` holds a
/// cache per layer, as [crate::events::layout_layers_into] takes them.
pub fn layout_layers_into<'d>(
    layers: &[EventLayer<'_>],
    input: &PacketLaneInput<'_>,
    decoders: impl Into<LayerDecoders<'d>>,
    bins: &mut [BinCache],
    lane: &mut PacketLane,
) -> Result<(), EventLaneError> {
    layout_by(EventLayers::Many(layers), input, decoders.into(), bins, lane)
}

/// Builds the bins [layout_layers_into] reads for this lane into `bins` and lays nothing out, as
/// [crate::events::build_bins] does for a glyph lane: whether their budget ran out first.
pub fn build_bins(layers: &[EventLayer<'_>], input: &PacketLaneInput<'_>, bins: &mut [BinCache]) -> Result<bool, EventLaneError> {
    let mut events = EventLane::default();
    merged(EventLayers::Many(layers), input, bins, &mut events)?;
    Ok(events.bins_pending)
}

/// Lays out the packet lane of `layers` into `lane`.
fn layout_by(
    layers: EventLayers<'_, '_>,
    input: &PacketLaneInput<'_>,
    decoder: LayerDecoders<'_>,
    bins: &mut [BinCache],
    lane: &mut PacketLane,
) -> Result<(), EventLaneError> {
    lane.clear(input.across_px);
    merged(layers, input, bins, &mut lane.events)?;
    input.axis.anchor().same_clock(input.clock).ok_or(EventLaneError::OtherClock)?;
    let parts = Parts::for_width(input.across_px);
    lane.parts = Some(parts);
    let at = Placing { len: input.axis.len_px(), input, parts, decoder, reads: layers };
    at.place(lane)?;
    let PacketLane { rows, texts, scratch, card, has_card, .. } = lane;
    if let Some(sel) = input.selected
        && let Some(row) = rows.iter().find(|r| r.ordinal == sel)
    {
        let lines = (row.line, row.last_line());
        *has_card = card::layout(layers, decoder, (input, at.len), (sel, lines), (texts, &mut scratch.packet, card))?;
    }
    Ok(())
}

/// The items of `input`'s window merged into `events` by the rule of `input.rows`.
fn merged(
    layers: EventLayers<'_, '_>,
    input: &PacketLaneInput<'_>,
    bins: &mut [BinCache],
    events: &mut EventLane,
) -> Result<(), EventLaneError> {
    let no_look = |_: u64, _: u32, _: &mut Texts| {};
    let glyphs = EventLaneInput {
        axis: input.axis,
        clock: input.clock,
        map: None,
        orientation: Orientation::Vertical,
        across_px: input.across_px,
        flags: input.flags,
        glyph: GroupGlyph::Histogram,
        scale: input.scale,
        labels: false,
        width: input.width,
        line_px: ROW_PX,
        look: &no_look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let rule = match input.rows {
        RowRule::Line | RowRule::Unknown(_) => merge::Rule::Rows(ROW_PX),
        RowRule::Glyph => merge::Rule::Glyphs,
    };
    crate::events::layout_by(layers, &glyphs, (bins, rule), events)
}

/// Whether lines at `a` and `b` are nearer than a row: a line stepped a row past another is clear of it, whatever the
/// rounding of the step.
fn crowds(a: f64, b: f64) -> bool {
    (a - b).abs() < ROW_PX - LINE_SLACK_PX
}

/// What two lines a row apart may be off by in rounding, in points.
const LINE_SLACK_PX: f64 = 1e-6;

/// Whether mark `m` is one item: a row.
fn is_row(m: &Mark) -> bool {
    m.ordinals.end - m.ordinals.start == 1
}

/// Where mark `m`'s first item starts along the axis, past the lane's edges too.
fn start_along(m: &Mark) -> f64 {
    match m.glyph {
        Glyph::Instant { .. } => f64::midpoint(m.reach.0, m.reach.1),
        Glyph::Span | Glyph::Group(_) | Glyph::State { .. } => m.reach.0,
    }
}

/// What every row and group of a layout is placed with.
struct Placing<'a, 'r> {
    /// The lane's length along.
    len: f64,
    input: &'a PacketLaneInput<'a>,
    parts: Parts,
    decoder: LayerDecoders<'a>,
    reads: EventLayers<'a, 'r>,
}

impl Placing<'_, '_> {
    /// Places the rows and groups of `lane`'s merged marks: the errors' lines taken first, then each normal mark in
    /// order, then the errors over them.
    fn place(&self, lane: &mut PacketLane) -> Result<(), EventLaneError> {
        let PacketLane { rows, groups, bars, bar_items, events, texts, scratch, .. } = lane;
        let (normal, errors) = events.marks.split_at(events.errors_from.min(events.marks.len()));
        for m in errors {
            scratch.taken.push(self.inside(start_along(m)));
        }
        let crowded = matches!(self.input.rows, RowRule::Glyph);
        for (k, m) in normal.iter().enumerate() {
            let next = normal.get(k + 1).map_or(f64::INFINITY, start_along);
            if is_row(m) {
                let line = self.inside(start_along(m));
                let covered = scratch.taken.iter().any(|e| crowds(line, *e));
                let shown = !(covered || crowded && next - start_along(m) < ROW_PX);
                let more = if shown { self.free_lines(line, next, &scratch.taken) } else { 0 };
                if shown {
                    scratch.taken.push(line);
                }
                rows.push(self.row(m, (line, shown, false), more, texts, &mut scratch.packet)?);
            } else {
                groups.push(self.group(m, (events, next), false, (texts, scratch, (bars, bar_items)))?);
            }
        }
        for (k, m) in errors.iter().enumerate() {
            if is_row(m) {
                let at = start_along(m);
                let line = self.inside(at);
                // the next mark of either pass
                let next_error = errors.get(k + 1).map_or(f64::INFINITY, start_along);
                let next_normal = normal.get(normal.partition_point(|n| start_along(n) <= at)).map_or(f64::INFINITY, start_along);
                let more = self.free_lines(line, next_error.min(next_normal), &scratch.taken);
                rows.push(self.row(m, (line, true, true), more, texts, &mut scratch.packet)?);
            } else {
                groups.push(self.group(m, (events, f64::INFINITY), true, (texts, scratch, (bars, bar_items)))?);
            }
        }
        Ok(())
    }

    /// `along` held a half line inside the lane.
    fn inside(&self, along: f64) -> f64 {
        let half = ROW_PX / 2.0;
        along.clamp(half, (self.len - half).max(half))
    }

    /// Lines free past a row's line at `line` before the next mark, which starts at `next` along: inside the lane,
    /// clear of the lines `taken` and of the next mark's line, at most [WRAP_LINES_MAX].
    fn free_lines(&self, line: f64, next: f64, taken: &[f64]) -> usize {
        let half = ROW_PX / 2.0;
        let next_line = if next.is_finite() { self.inside(next) } else { f64::INFINITY };
        (1..=WRAP_LINES_MAX)
            .take_while(|k| {
                #[expect(clippy::cast_precision_loss, reason = "at most WRAP_LINES_MAX lines")]
                let y = line + *k as f64 * ROW_PX;
                y + half <= self.len + LINE_SLACK_PX && y < next_line && !crowds(y, next_line) && !taken.iter().any(|e| crowds(y, *e))
            })
            .count()
    }

    /// The row of `m`, its line at `line`, its texts laid out when `shown`, its decoded line wrapped over `more` lines
    /// past its first.
    fn row(
        &self,
        m: &Mark,
        (line, shown, error): (f64, bool, bool),
        more: usize,
        texts: &mut Texts,
        packet: &mut Packet,
    ) -> Result<Row, EventLaneError> {
        let (input, parts) = (self.input, self.parts);
        let ordinal = m.ordinals.start;
        let mut row = Row {
            line,
            at: start_along(m).clamp(0.0, self.len),
            ordinal,
            flags: m.flags,
            severity: m.severity,
            category: m.category,
            error,
            selected: input.selected == Some(ordinal),
            shown,
            delta: Text::EMPTY,
            direction: None,
            direction_at: 0.0,
            id: Text::EMPTY,
            id_at: 0.0,
            len: Text::EMPTY,
            len_at: 0.0,
            text: Text::EMPTY,
            more: TextList::EMPTY,
            more_at: 0.0,
            text_at: 0.0,
            raw: Text::EMPTY,
        };
        if !shown {
            return Ok(row);
        }
        let mut cx = TEXT_FROM_PX;
        if parts.delta {
            row.delta = self.delta(ordinal, m.start.0, texts)?;
            cx += DELTA_PX + PART_GAP_PX;
        }
        let w = input.width;
        let mut raw_room = 0.0;
        let mut line_text = Text::EMPTY;
        let decoder = self.decoder;
        self.reads.with_layer_payload(ordinal, |layer, p| {
            decoder.of(layer).packet(p, m.flags, packet);
            let data = packet.data(p);
            row.direction = packet.direction();
            row.id = texts.push(packet.id());
            let len = packet.len().map_or(data.len(), |n| usize::try_from(n).unwrap_or(usize::MAX));
            if parts.len {
                row.len = texts.push_fmt(format_args!("[{len}]"));
            }
            if parts.raw && !data.is_empty() {
                row.raw = texts.push_fmt(format_args!("{}", text::RowBytes(data)));
                raw_room = w(texts.get(row.raw)) + 2.0 * TEXT_FROM_PX;
            }
            let fields = parts.fields || more > 0;
            line_text = texts.push_fmt(format_args!("{}", text::Line { packet, fields }));
        })?;
        row.direction_at = cx;
        cx += DIR_PX;
        row.id_at = cx;
        cx += w(texts.get(row.id)).max(ID_MIN_PX) + PART_GAP_PX;
        if parts.len {
            row.len_at = cx;
            cx += LEN_PX;
        }
        let room = input.across_px - TEXT_FROM_PX - raw_room - cx;
        if room > LINE_MIN_PX {
            let rest = input.across_px - TEXT_FROM_PX - row.id_at;
            (row.text, row.more) = text::wrap(texts, line_text, (room, rest), more, w);
            row.text_at = cx;
            row.more_at = row.id_at;
        }
        Ok(row)
    }

    /// Δ from the item before `ordinal`, which starts at `start`: `+310 µs`, `=` on the same tick, `—` for the first.
    fn delta(&self, ordinal: u64, start: i64, texts: &mut Texts) -> Result<Text, EventLaneError> {
        let before = match ordinal.checked_sub(1) {
            Some(o) if self.reads.first_ordinal().is_some_and(|f| o >= f) => self.reads.times(o)?,
            _ => None,
        };
        Ok(match before {
            None => texts.push("\u{2014}"),
            Some(b) if b.start == start => texts.push("="),
            Some(b) => {
                let ticks = i128::from(start) - i128::from(b.start);
                texts.push_fmt(format_args!("{}", duration_on(self.input.clock, ticks).distance().brief()))
            }
        })
    }

    /// The group of `m`, whose next mark starts at `next` along; its line stepped past the lines taken, its ids read
    /// from its first items.
    fn group(
        &self,
        m: &Mark,
        (events, next): (&EventLane, f64),
        error: bool,
        (texts, scratch, (bars, bar_items)): (&mut Texts, &mut Scratch, Bars<'_>),
    ) -> Result<Group, EventLaneError> {
        let half = ROW_PX / 2.0;
        let taken = &mut scratch.taken;
        let step_past = |mut y: f64, taken: &[f64]| {
            if error {
                return y;
            }
            while let Some(e) = taken.iter().find(|e| crowds(y, **e)) {
                y = e + ROW_PX;
            }
            y
        };
        let a0 = start_along(m);
        let line = step_past(a0.max(half), taken);
        if !error {
            taken.push(line);
        }
        let along0 = (a0 - half + 1.0).max(0.0).min(line - half + 1.0);
        let along1 = (m.reach.1 + half - 1.0).max(line + half - 1.0).min(self.len.max(line + half - 1.0));
        // how long it lasts, on a line of its own that leaves the next mark's line free
        let over_line = (along1 - along0 >= OVER_FROM_PX && m.end.0 > m.start.0)
            .then(|| step_past(line + ROW_PX - 2.0, taken))
            .filter(|y| y + ROW_PX <= self.inside(next));
        if let Some(y) = over_line.filter(|_| !error) {
            taken.push(y);
        }
        let (bars_range, (bars_from, bar_px)) = match &m.glyph {
            Glyph::Group(g) => {
                let from = bars.len();
                bars.extend_from_slice(events.bins(g));
                bar_items.extend_from_slice(events.bin_items().get(g.bins.clone()).unwrap_or_default());
                (from..bars.len(), (g.bins_from, g.bin_px))
            }
            Glyph::Instant { .. } | Glyph::Span | Glyph::State { .. } => (0..0, (a0, crate::events::BIN_PX)),
        };
        let mut g = Group {
            along0,
            along1,
            at0: m.along0,
            at1: m.along1,
            line,
            over_line,
            ordinals: m.ordinals.clone(),
            count: m.count,
            exact: match &m.glyph {
                Glyph::Group(g) => g.exact,
                Glyph::Instant { .. } | Glyph::Span | Glyph::State { .. } => true,
            },
            flags: m.flags,
            severity: m.severity,
            error,
            unknown: m.unknown,
            bars: bars_range,
            bars_from,
            bar_px,
            count_text: Text::EMPTY,
            ids: Text::EMPTY,
            ids_at: 0.0,
            warnings: Text::EMPTY,
            over: Text::EMPTY,
        };
        self.group_texts(m, &mut g, (texts, scratch))?;
        Ok(g)
    }

    /// The count, ids, warnings and length of group `g` of mark `m`.
    fn group_texts(&self, m: &Mark, g: &mut Group, (texts, scratch): (&mut Texts, &mut Scratch)) -> Result<(), EventLaneError> {
        let (input, w) = (self.input, self.input.width);
        g.count_text = match (g.error, g.exact) {
            (true, true) => texts.push_fmt(format_args!("{} errors", Grouped(g.count))),
            (true, false) => texts.push("errors"),
            (false, _) => texts.push_fmt(format_args!("\u{d7}{}", Grouped(g.count))),
        };
        let Sampled { warned, one_tick, first_note, whole } = self.sample(m, g.error, scratch)?;
        scratch.tally.sort_by_key(|t| std::cmp::Reverse(t.1));
        let named = if self.parts.fields { IDS_NAMED_MAX } else { IDS_NAMED_NARROW };
        let ids_text = ids_text(g, (input.flags, named), (&Sampled { warned, one_tick, first_note, whole }, scratch), texts);
        if g.severity == Severity::Warning || (warned > 0 && !g.error) {
            g.warnings = if whole {
                texts.push_fmt(format_args!("\u{26a0} {warned}"))
            } else {
                texts.push("\u{26a0}")
            };
        }
        let warn_room = if g.warnings.is_empty() {
            0.0
        } else {
            w(texts.get(g.warnings)) + 10.0
        };
        g.ids_at = GROUP_TEXT_FROM_PX + w(texts.get(g.count_text)) + 8.0;
        let room = input.across_px - TEXT_FROM_PX - warn_room - g.ids_at;
        if room > IDS_MIN_PX {
            g.ids = text::fit(texts, ids_text, room, w);
        }
        if g.over_line.is_some() {
            let ticks = i128::from(m.end.0) - i128::from(m.start.0);
            g.over = texts.push_fmt(format_args!("over {}", duration_on(self.input.clock, ticks)));
        }
        Ok(())
    }

    /// Reads the first items of mark `m`, its errors alone in an error group: their ids counted into the scratch's
    /// tally, their warnings, whether they start on one tick, the first error's id and note.
    fn sample(&self, m: &Mark, error: bool, scratch: &mut Scratch) -> Result<Sampled, EventLaneError> {
        let masks = self.input.flags.masks();
        let sampled = m.ordinals.start..m.ordinals.end.min(m.ordinals.start.saturating_add(IDS_SAMPLE_MAX));
        let whole = sampled.end == m.ordinals.end;
        scratch.ids.clear();
        scratch.tally.clear();
        let (mut warned, mut first_start, mut one_tick) = (0u64, None, m.ordinals.end - m.ordinals.start >= 2);
        let mut first_note = Text::EMPTY;
        for o in sampled {
            let Some(t) = self.reads.times(o)? else { continue };
            if error && t.flags & masks.error == 0 {
                continue;
            }
            warned += u64::from(t.flags & masks.warning != 0);
            one_tick &= first_start.is_none_or(|s| s == t.start);
            first_start = Some(t.start);
            let (ids, tally, packet) = (&mut scratch.ids, &mut scratch.tally, &mut scratch.packet);
            self.reads.with_layer_payload(o, |layer, p| {
                self.decoder.of(layer).packet(p, t.flags, packet);
                if first_note.is_empty() && error {
                    first_note = ids.push_fmt(format_args!("{} {}", packet.id(), packet.note()));
                }
                let id = packet.id();
                if let Some((_, n)) = tally.iter_mut().find(|(t, _)| ids.get(*t) == id) {
                    *n += 1;
                } else {
                    let t = ids.push(id);
                    tally.push((t, 1));
                }
            })?;
        }
        Ok(Sampled { warned, one_tick, first_note, whole })
    }
}

/// The text naming group `g`'s items: an error group's first error, else the kinds its flags name; a normal group's
/// ids, `named` of them with their counts.
fn ids_text(g: &Group, (flags, named): (&FlagTable, usize), (sampled, scratch): (&Sampled, &Scratch), texts: &mut Texts) -> Text {
    if g.error && sampled.first_note.is_empty() {
        // none of its first items read as an error: the kinds its flags name
        return texts.push_fmt(format_args!("{}", ErrorNames { table: flags, flags: g.flags }));
    }
    if g.error {
        return texts.push(scratch.ids.get(sampled.first_note).trim());
    }
    let summary = IdSummary {
        ids: &scratch.ids,
        tally: &scratch.tally,
        named,
        one_tick: sampled.one_tick && sampled.whole,
        whole: sampled.whole,
    };
    texts.push_fmt(format_args!("{summary}"))
}

/// What the first items of a group said.
struct Sampled {
    /// How many warn.
    warned: u64,
    /// Every one starts on one tick, and there are two at least.
    one_tick: bool,
    /// The first error's id and note, in the scratch's ids.
    first_note: Text,
    /// They are all of the group's items.
    whole: bool,
}

/// The names of the error bits `flags` holds, ` · ` between them.
struct ErrorNames<'a> {
    table: &'a FlagTable,
    flags: u32,
}

impl std::fmt::Display for ErrorNames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (k, name) in self.table.error_names(self.flags).enumerate() {
            if k > 0 {
                f.write_str(" \u{b7} ")?;
            }
            f.write_str(name)?;
        }
        Ok(())
    }
}

/// A group's ids with their counts, most first: `0x2A0 ×6 · 0x123 ×5 · +3`; `on one tick · ` before them when every
/// item starts on one tick; `first 32: ` when only its first items were read.
struct IdSummary<'a> {
    ids: &'a Texts,
    tally: &'a [(Text, u32)],
    named: usize,
    one_tick: bool,
    whole: bool,
}

impl std::fmt::Display for IdSummary<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.one_tick {
            f.write_str("on one tick \u{b7} ")?;
        }
        if !self.whole {
            write!(f, "first {IDS_SAMPLE_MAX}: ")?;
        }
        let shown = self.tally.iter().filter(|(t, _)| !self.ids.get(*t).is_empty());
        for (k, (t, n)) in shown.clone().take(self.named).enumerate() {
            if k > 0 {
                f.write_str(" \u{b7} ")?;
            }
            write!(f, "{} \u{d7}{n}", self.ids.get(*t))?;
        }
        let rest = shown.count().saturating_sub(self.named);
        if rest > 0 {
            write!(f, " \u{b7} +{rest}")?;
        }
        Ok(())
    }
}
