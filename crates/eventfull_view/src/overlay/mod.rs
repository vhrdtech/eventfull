//! The debug overlay over a lane (TL-68): what the store did to draw it, laid out along the axis as lines, bands and
//! texts for a painter to draw over the lane.
//!
//! It is built from what the lane's frame already has: the store's explain of the window ([ChunksExplain], which reads
//! nothing), the lane's own layout (its cells and the levels that answered them, a series lane's level and column
//! width) and the frame's cost as the host measured it ([LaneCost]). So turning it on changes no read of the lane.
//!
//! Its parts switch separately ([OverlaySettings]): chunk and piece boundaries with each chunk's items, bytes, ratio
//! and codec; the levels that answered and the cell or column grid; the lane's timings and read counts; the unread,
//! lost and damaged stretches. The explain answers at the lane's resolution, a column a point, chunks starting in one
//! column merged and counted; lines too dense to draw are said in the texts, with their full counts: the overlay
//! never shows a smaller count than the store gave. No text is drawn over the lane's data: the
//! lane's facts make a readout line beside it, the labels of lines and bands a hover readout ([hover]).

pub use eventfull_store::{Answered, Residency, Rung, StretchKind};
use eventfull_store::{ChunkFacts, ChunkGroup, ChunksExplain, EXPLAIN_STRETCHES_MAX, EventReads, PieceSources, ReadCounters, StoreError};
use eventfull_time::push_fmt;
use eventfull_time::{Clock, FloatSecs, Rounding, Tick, TickSpan};
use exact_units::Micros;
use shrink_wrap::prelude::*;

use crate::axis::TimeAxis;
use crate::digits::group_digits;
use crate::events::EventLane;
use crate::series::{SeriesLane, SeriesTrack};

mod lane;

pub use lane::{BOX_MIN_PX, BlockBox, ChunkBand, ChunkBox, LaneBands, MemoryArea, PieceBox, PyramidLane, Taken, nice_scale};

/// Lines of one kind closer than this are not drawn, in points: the texts say how many there are.
pub const LINE_GAP_MIN_PX: f64 = 3.0;

/// How the debug overlay shows what the store did (TL-76).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum OverlayStyle {
    /// Facts over the lane: chunk and cell lines, the level and stretch strips, the facts in the readout.
    #[default]
    Facts,
    /// The store's layout under the lane, on its time axis: the chunk band with its pieces, and the pyramid band of
    /// summary levels.
    Layout,
    /// The bytes held in memory under the lane, a running total along it, with the chunk band.
    Memory,
}

impl OverlayStyle {
    /// Every style, in switch order.
    pub const ALL: [Self; 3] = [Self::Facts, Self::Layout, Self::Memory];

    /// The style itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Facts,
            s => s,
        }
    }

    /// Its name: "facts", "layout", "memory".
    pub fn name(self) -> &'static str {
        match self.known() {
            Self::Layout => "layout",
            Self::Memory => "memory",
            _ => "facts",
        }
    }
}

/// The debug overlay's switches: a setting of the view saved with its layout ([Layout::overlay]), off by default,
/// its parts on once it is. The style picks which parts are drawn; each part still switches alone.
///
/// [Layout::overlay]: crate::Layout::overlay
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct OverlaySettings {
    /// Whether the overlay is drawn at all.
    pub on: bool,
    /// Its style.
    pub style: OverlayStyle,
    /// Chunk and piece boundaries, each chunk's items, bytes, ratio and codec.
    pub boundaries: bool,
    /// The levels that answered and the cell or column grid.
    pub levels: bool,
    /// The lane's time and read counts this frame, cold or warm.
    pub timings: bool,
    /// Unread, lost and damaged stretches with their places.
    pub damage: bool,
    /// The chunk band under the lane: layout and memory styles.
    pub chunks: bool,
    /// The piece band over the chunk band: layout style.
    pub pieces: bool,
    /// The pyramid band of summary levels: layout style.
    pub pyramid: bool,
    /// The running total of bytes held: memory style.
    pub memory: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            on: false,
            boundaries: true,
            levels: true,
            timings: true,
            damage: true,
            style: OverlayStyle::Facts,
            chunks: true,
            pieces: true,
            pyramid: true,
            memory: true,
        }
    }
}

/// A lane's cost over one frame, as its host measured it around the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LaneCost {
    /// The layout's time; None when not measured.
    pub layout_time: Option<Micros<u64>>,
    /// The track's read counters' difference over the layout; None for a series track, which keeps none.
    pub reads: Option<ReadCounters>,
    /// A series track's read stamp before the layout ([SeriesReads::stamp](eventfull_store::SeriesReads::stamp)):
    /// summary blocks stamped past it were read this frame. None for an events track.
    pub stamp: Option<u64>,
}

/// What an overlay line marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// A chunk's first item.
    Chunk,
    /// A chunk in another source (piece) than the one before.
    Piece,
    /// A cell of an event lane or a column of a series lane.
    Cell,
}

/// A line across the lane at `along`, with its label for the hover readout.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLine {
    /// Where it is along the axis.
    pub along: f64,
    /// What it marks.
    pub kind: LineKind,
    /// Its label, longest first.
    pub texts: Vec<String>,
}

/// What an overlay band marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandKind {
    /// A cell or column, by the level that answered it.
    Level(Answered),
    /// An unread, lost or damaged stretch.
    Stretch(StretchKind),
    /// The open items, in no chunk yet.
    Open,
}

/// A band along the axis from `along0` to `along1`, held to the lane.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayBand {
    /// Where it starts along the axis.
    pub along0: f64,
    /// ... and ends.
    pub along1: f64,
    /// What it marks.
    pub kind: BandKind,
    /// Its label, longest first.
    pub texts: Vec<String>,
}

/// A lane's overlay laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneOverlay {
    /// Lines across the lane.
    pub lines: Vec<OverlayLine>,
    /// Bands along it: levels first, then stretches, then the open items.
    pub bands: Vec<OverlayBand>,
    /// The lane's facts, a line each, for a readout beside the lane.
    pub texts: Vec<String>,
    /// The bands under the lane, in the layout and memory styles.
    pub lane: LaneBands,
}

/// The lane the overlay explains.
#[derive(Debug, Clone, Copy)]
pub enum LaneFacts<'a> {
    /// An event lane.
    Events(&'a EventLane),
    /// A series lane.
    Series(&'a SeriesLane),
}

/// What an overlay is laid out from.
pub struct OverlayInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// Its switches.
    pub settings: OverlaySettings,
    /// The store's explain of the window.
    pub explain: &'a ChunksExplain,
    /// The lane laid out.
    pub lane: LaneFacts<'a>,
    /// The frame's cost.
    pub cost: LaneCost,
    /// A series track's tick of a sample, to place its summary blocks; None for an events track.
    pub sample_tick: Option<&'a dyn Fn(u64) -> Option<i64>>,
}

/// Lays out the overlay of `input.lane`; empty when it is off or the track's clock is not the axis'.
pub fn layout(input: &OverlayInput<'_>) -> LaneOverlay {
    let mut out = LaneOverlay::default();
    let s = input.settings;
    let axis = input.axis;
    let Some(aff) = axis.anchor().same_clock(input.clock).filter(|_| s.on) else {
        return out;
    };
    let len = axis.len_px();
    let along = |t: i64| {
        let x = aff.x(Tick(t));
        if x < axis.start().get() {
            (x - axis.start().get()) / axis.s_per_px()
        } else if x > axis.end().get() {
            len + (x - axis.end().get()) / axis.s_per_px()
        } else {
            axis.along_clamped(FloatSecs::of(x))
        }
    };
    let e = input.explain;
    if s.levels {
        levels(&mut out, input.lane, len);
    }
    if s.damage {
        stretches(&mut out, e, &along, len);
    }
    if s.boundaries {
        boundaries(&mut out, e, &along, len);
    }
    if s.timings {
        out.texts.push(timings(input.cost, input.lane));
    }
    let style = s.style.known();
    if style != OverlayStyle::Facts {
        // the facts stay in the readout; the lane carries no line or strip
        out.lines.clear();
        out.bands.clear();
        let parts = lane::Parts {
            chunks: s.chunks,
            pieces: s.pieces && style == OverlayStyle::Layout,
            pyramid: s.pyramid && style == OverlayStyle::Layout,
            memory: s.memory && style == OverlayStyle::Memory,
        };
        let taken = match (input.lane, input.cost.stamp) {
            (LaneFacts::Events(r), _) => Taken::Segments(&r.read),
            (LaneFacts::Series(r), Some(st)) => Taken::Stamp(st, r.answered),
            (LaneFacts::Series(_), None) => Taken::Unknown,
        };
        let span = |x: i128| match input.sample_tick {
            Some(f) => f(u64::try_from(x.max(0)).unwrap_or(u64::MAX)).map(&along),
            None => Some(along(i64::try_from(x).unwrap_or(if x < 0 { i64::MIN } else { i64::MAX }))),
        };
        let at = lane::Along { tick: &along, sample: input.sample_tick, span: &span, len };
        out.lane = lane::bands(e, &at, taken, parts);
    }
    out
}

/// The ticks of `axis` on `clock`; None off the clock or past i64.
fn window_ticks(axis: &TimeAxis, clock: &Clock) -> Option<(i64, i64)> {
    let a = axis.anchor();
    Some((a.tick_at(clock, axis.start(), Rounding::Floor)?.0, a.tick_at(clock, axis.end(), Rounding::Ceil)?.0))
}

/// The overlay of event lane `lane` of `reads` over `axis`: the store's explain of the window, asked only when the
/// overlay is on.
pub fn events(
    reads: &EventReads<'_>,
    lane: &EventLane,
    (axis, clock): (&TimeAxis, &Clock),
    settings: OverlaySettings,
    cost: LaneCost,
) -> LaneOverlay {
    let Some(span) = window_ticks(axis, clock)
        .filter(|_| settings.on)
        .and_then(|(lo, hi)| TickSpan::new(Tick(lo), Tick(hi)))
    else {
        return LaneOverlay::default();
    };
    let explain = reads.explain(span, columns(axis));
    layout(&OverlayInput {
        axis,
        clock,
        settings,
        explain: &explain,
        lane: LaneFacts::Events(lane),
        cost,
        sample_tick: None,
    })
}

/// The overlay of series lane `lane` of `track` read from `chains` over `axis`: the store's explain of the samples the
/// window reads of the source of its first stretch, asked only when the overlay is on.
pub fn series<P: PieceSources, C: crate::series::SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    lane: &SeriesLane,
    (axis, clock): (&TimeAxis, &Clock),
    settings: OverlaySettings,
    cost: LaneCost,
) -> Result<LaneOverlay, StoreError> {
    let Some((lo, hi)) = window_ticks(axis, clock).filter(|_| settings.on) else {
        return Ok(LaneOverlay::default());
    };
    let Some((source, samples)) = track.samples_in(lo, hi) else {
        return Ok(LaneOverlay::default());
    };
    let Some(chain) = chains.chain(source) else {
        return Ok(LaneOverlay::default());
    };
    let explain = chain.series_reads(track.track())?.explain(samples, columns(axis));
    let sample_tick = |i: u64| track.tick_of(source, i);
    Ok(layout(&OverlayInput {
        axis,
        clock,
        settings,
        explain: &explain,
        sample_tick: Some(&sample_tick),
        lane: LaneFacts::Series(lane),
        cost,
    }))
}

/// The columns an explain answers at for `axis`: a point each.
fn columns(axis: &TimeAxis) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a lane's points, held to a count"
    )]
    let n = axis.len_px().round().clamp(1.0, eventfull_store::EXPLAIN_COLUMNS_MAX as f64) as usize;
    n
}

/// Whether `a..b` meets the lane `len` long.
fn meets(a: f64, b: f64, len: f64) -> bool {
    b >= 0.0 && a <= len
}

/// The cell or column grid and the levels that answered it, and the lane's line of levels.
fn levels(out: &mut LaneOverlay, lane: LaneFacts<'_>, len: f64) {
    match lane {
        LaneFacts::Events(r) => {
            let shown: Vec<_> = r.cells.iter().filter(|c| meets(c.along0, c.along1, len)).collect();
            let dense = too_dense(shown.iter().map(|c| c.along0), len);
            for c in &shown {
                if !dense {
                    out.lines.push(OverlayLine { along: c.along0, kind: LineKind::Cell, texts: Vec::new() });
                }
                if let Some(a) = c.finest {
                    out.bands.push(OverlayBand {
                        along0: c.along0.max(0.0),
                        along1: c.along1.min(len).max(c.along0.max(0.0)),
                        kind: BandKind::Level(a),
                        texts: vec![format!("{} \u{b7} {} items", a.short(), group_digits(c.items)), a.short()],
                    });
                }
            }
            let by: Vec<String> = r.answered.iter().map(|(a, n)| format!("{} {}", a.short(), group_digits(*n as u64))).collect();
            let mut line = format!(
                "cells {} \u{b7} segments {}: {}",
                r.cells.len(),
                group_digits(r.segments_read as u64),
                by.join(" \u{b7} ")
            );
            if dense {
                push_fmt!(line, " \u{b7} cell lines hidden: {} under {LINE_GAP_MIN_PX} pt apart", shown.len());
            }
            out.texts.push(line);
        }
        LaneFacts::Series(r) => {
            let cols = r.envelopes.first().map(|e| r.columns_of(e)).unwrap_or_default();
            let edges: Vec<f64> = cols.iter().zip(cols.iter().skip(1)).map(|(a, b)| f64::midpoint(a.along, b.along)).collect();
            let dense = too_dense(edges.iter().copied(), len);
            if !dense {
                out.lines
                    .extend(edges.iter().map(|&along| OverlayLine { along, kind: LineKind::Cell, texts: Vec::new() }));
            }
            let what = r.answered.map_or_else(|| "nothing".to_owned(), |a| a.short());
            if let Some(a) = r.answered {
                out.bands.push(OverlayBand {
                    along0: 0.0,
                    along1: len,
                    kind: BandKind::Level(a),
                    texts: vec![what.clone()],
                });
            }
            let mut line = match r.column_samples {
                0 => format!("{what} \u{b7} {} samples read", group_digits(r.samples_read as u64)),
                w => format!(
                    "{what} \u{b7} {} samples a column \u{b7} {} columns \u{b7} {} nodes read",
                    group_digits(w),
                    group_digits(cols.len() as u64),
                    group_digits(r.nodes_read as u64)
                ),
            };
            if dense && !edges.is_empty() {
                push_fmt!(line, " \u{b7} column lines hidden: {} under {LINE_GAP_MIN_PX} pt apart", edges.len());
            }
            out.texts.push(line);
        }
    }
}

/// Whether lines at `at` come closer than [LINE_GAP_MIN_PX] on average over a lane `len` long.
fn too_dense(at: impl Iterator<Item = f64>, len: f64) -> bool {
    #[expect(clippy::cast_precision_loss, reason = "a count of lines against a drawn length")]
    let n = at.count() as f64;
    n > 1.0 && len / n < LINE_GAP_MIN_PX
}

/// The unread, lost and damaged stretches as bands, and the lane's line of them.
fn stretches(out: &mut LaneOverlay, e: &ChunksExplain, along: &dyn Fn(i64) -> f64, len: f64) {
    for st in &e.stretches {
        let (a, b) = (along(st.ticks.0), along(st.ticks.1));
        if !meets(a, b, len) {
            continue;
        }
        let n = st.ordinals.end - st.ordinals.start;
        let name = match st.kind {
            StretchKind::Unread => "unread",
            StretchKind::Lost => "lost",
            StretchKind::Damaged => "damaged",
        };
        // the stretches past the explain's list, joined: the band covers them and what lies between
        let mut texts = match st.stretches {
            1 => vec![format!("{name} {} items", group_digits(n)), name.to_owned()],
            k => vec![
                format!("and {} more {name} stretches", group_digits(k as u64)),
                format!("+{} {name}", group_digits(k as u64)),
            ],
        };
        if let Some(p) = &st.place {
            let head = texts.first().cloned().unwrap_or_default();
            texts.insert(0, format!("{head} at source {} +{} ({})", p.source, p.offset, bytes(p.len)));
        }
        out.bands.push(OverlayBand {
            along0: a.max(0.0),
            along1: b.min(len).max(a.max(0.0)),
            kind: BandKind::Stretch(st.kind),
            texts,
        });
    }
    let mut line = format!(
        "unread {} chunks in {} stretches \u{b7} lost {} items in {} stretches \u{b7} damaged {} chunks",
        group_digits(e.unread as u64),
        group_digits(e.unread_stretches as u64),
        group_digits(e.lost),
        group_digits(e.lost_stretches as u64),
        group_digits(e.damaged as u64)
    );
    if e.stretches.iter().any(|s| s.stretches > 1) {
        push_fmt!(line, " \u{b7} past {EXPLAIN_STRETCHES_MAX} of a kind joined in one band");
    }
    out.texts.push(line);
}

/// The chunk and piece lines with the chunks' labels, a line per chunk or per chunks merged in a column, the open
/// items' band, and the lane's line of chunks.
fn boundaries(out: &mut LaneOverlay, e: &ChunksExplain, along: &dyn Fn(i64) -> f64, len: f64) {
    let shown: Vec<&ChunkGroup> = e.groups.iter().filter(|g| meets(along(g.ticks.0), along(g.ticks.1), len)).collect();
    let dense = too_dense(shown.iter().map(|g| along(g.ticks.0)), len);
    let mut prev_source = None;
    for g in &shown {
        let a = along(g.ticks.0);
        let piece = prev_source.is_some_and(|p| p != g.sources.0);
        prev_source = Some(g.sources.1);
        if dense && !piece {
            continue;
        }
        let texts = match &g.one {
            Some(c) => chunk_texts(c),
            None => vec![format!(
                "{} chunks merged \u{b7} {} items \u{b7} {}",
                group_digits(g.chunks as u64),
                group_digits(g.items),
                bytes(g.bytes)
            )],
        };
        let kind = if piece { LineKind::Piece } else { LineKind::Chunk };
        out.lines.push(OverlayLine { along: a, kind, texts });
    }
    if let Some((n, first, last)) = e.open {
        let (a, b) = (along(first), along(last));
        if meets(a, b, len) {
            out.bands.push(OverlayBand {
                along0: a.max(0.0),
                along1: b.min(len).max(a.max(0.0)),
                kind: BandKind::Open,
                texts: vec![format!("open {} items", group_digits(n)), "open".to_owned()],
            });
        }
    }
    let st = e.states;
    let mut line = format!(
        "chunks {} \u{b7} {} items \u{b7} {} \u{b7} RAM {} disk {} unread {} pruned {} bad {}",
        group_digits(e.total as u64),
        group_digits(e.items),
        bytes(e.bytes),
        st.ram,
        st.disk,
        st.unread,
        st.pruned,
        st.damaged
    );
    let merged = shown.iter().filter(|g| g.chunks > 1).count();
    if merged > 0 {
        push_fmt!(line, " \u{b7} {} columns hold chunks merged", group_digits(merged as u64));
    }
    if dense {
        push_fmt!(line, " \u{b7} chunk lines hidden: {} under {LINE_GAP_MIN_PX} pt apart", shown.len());
    }
    for l in e.levels.iter().filter(|l| matches!(l.rung, Rung::Series(_))) {
        push_fmt!(
            line,
            " \u{b7} {} {} blocks {} held",
            l.rung.short(),
            group_digits(l.total as u64),
            bytes(l.held_bytes)
        );
    }
    out.texts.push(line);
}

/// A chunk's label, longest first.
fn chunk_texts(c: &ChunkFacts) -> Vec<String> {
    let state = match c.state {
        Residency::NoData => "",
        Residency::Ram => "RAM",
        Residency::Disk => "disk",
        Residency::Unread => "unread",
        Residency::Pruned => "pruned",
        Residency::Damaged => "bad",
    };
    let short = format!("{} items \u{b7} {} \u{b7} \u{d7}{:.1}", group_digits(c.items()), bytes(c.bytes), c.ratio());
    let codec = c.codec.map(|k| {
        let ends = if k.ends { "+ends" } else { "" };
        let lz4 = if k.lz4_bytes > 0 {
            format!(" lz4\u{2192}{}", bytes(k.lz4_bytes))
        } else {
            String::new()
        };
        format!(" \u{b7} t{}{ends}{lz4}", k.time_mode)
    });
    let long = format!("{short}{} \u{b7} {state} \u{b7} src {} +{}", codec.unwrap_or_default(), c.source, c.offset);
    vec![long, short, format!("{} items", group_digits(c.items()))]
}

/// What the overlay says at `along`: the label of each band over it, then that of the chunk or piece line at or
/// before it, each its longest text; empty off every band and before the first such line.
pub fn hover(overlay: &LaneOverlay, along: f64) -> Vec<String> {
    let bands = overlay.bands.iter().filter(|b| b.along0 <= along && along <= b.along1.max(b.along0 + 1.0));
    let chunk = overlay
        .lines
        .iter()
        .filter(|l| l.kind != LineKind::Cell && l.along <= along)
        .max_by(|a, b| a.along.total_cmp(&b.along));
    bands.map(|b| &b.texts).chain(chunk.map(|l| &l.texts)).filter_map(|t| t.first().cloned()).collect()
}

/// The lane's line of timings and reads.
fn timings(cost: LaneCost, lane: LaneFacts<'_>) -> String {
    let time = cost
        .layout_time
        .map(Micros::get)
        .map_or_else(|| "layout untimed".to_owned(), |us| format!("layout {}.{:03} ms", us / 1000, us % 1000));
    match (cost.reads, lane) {
        (Some(r), _) => format!(
            "{time} \u{b7} {} \u{b7} {} parses \u{b7} {} read \u{b7} {} pieces \u{b7} {} kept",
            if r.warm() { "warm" } else { "cold" },
            group_digits(r.parses as u64),
            bytes(r.bytes_read),
            group_digits(r.pieces as u64),
            bytes(r.kept_bytes as u64)
        ),
        (None, LaneFacts::Series(s)) => format!(
            "{time} \u{b7} {} nodes \u{b7} {} samples read",
            group_digits(s.nodes_read as u64),
            group_digits(s.samples_read as u64)
        ),
        (None, LaneFacts::Events(r)) => format!("{time} \u{b7} {} segments", group_digits(r.segments_read as u64)),
    }
}

/// `n` bytes in B, kB, MB or GB, three digits.
pub fn bytes(n: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a size shown")]
    let x = n as f64;
    match n {
        0..1_000 => format!("{n} B"),
        1_000..1_000_000 => format!("{:.1} kB", x / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", x / 1e6),
        _ => format!("{:.1} GB", x / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_in_three_digits() {
        assert_eq!(bytes(564), "564 B");
        assert_eq!(bytes(5_500), "5.5 kB");
        assert_eq!(bytes(12_300_000), "12.3 MB");
    }

    #[test]
    fn the_overlay_is_off_by_default_with_its_parts_on() {
        let s = OverlaySettings::default();
        assert!(!s.on && s.boundaries && s.levels && s.timings && s.damage);
    }

    /// Stretches past the explain's list come joined in one: its band says how many it stands for, the facts line
    /// gives the counts of all of them.
    #[test]
    fn joined_stretches_say_how_many_more() {
        let one = |a: u64, b: u64, k: usize| eventfull_store::Stretch {
            kind: StretchKind::Unread,
            ordinals: a..b,
            ticks: (i64::try_from(a).expect("small"), i64::try_from(b).expect("small")),
            place: None,
            stretches: k,
        };
        let e = ChunksExplain {
            unread: 300,
            unread_stretches: 200,
            stretches: vec![one(0, 10, 1), one(20, 1000, 136)],
            ..ChunksExplain::default()
        };
        let mut out = LaneOverlay::default();
        stretches(&mut out, &e, &|t| t as f64, 2000.0);
        let texts: Vec<_> = out.bands.iter().filter_map(|b| b.texts.first().cloned()).collect();
        assert_eq!(texts, ["unread 10 items", "and 136 more unread stretches"]);
        assert_eq!(out.bands.len(), 2);
        assert!(
            out.texts
                .first()
                .is_some_and(|l| l.starts_with("unread 300 chunks in 200 stretches") && l.contains("joined")),
            "{:?}",
            out.texts
        );
    }

    #[test]
    fn dense_lines_are_counted_not_drawn() {
        assert!(too_dense((0..400).map(f64::from), 1000.0));
        assert!(!too_dense((0..10).map(|i| f64::from(i) * 100.0), 1000.0));
    }
}
