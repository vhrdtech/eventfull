//! The bands under a lane (TL-76): how the store holds the lane's data, laid out along the lane's own time axis, for
//! the overlay's layout and memory styles ([OverlayStyle](super::OverlayStyle)).
//!
//! From the store's explain ([ChunksExplain]) alone, which reads nothing and answers at the lane's resolution, a
//! column a point: a chunk band, a box per chunk or per chunks merged in a column, filled by its bytes against the
//! track's largest chunk and coloured by its state, with a thinner band of the pieces the chunks lie in; a pyramid
//! band, a lane per summary level, coarsest on top, with a box per block that level has, held or not, outlined when
//! a read of this frame took it, the stretches its level answered marked; and the running total of the bytes held
//! in memory along the lane, against the bytes the reads hold for the whole track. Every box lies on whole points;
//! boxes that share a point are merged into one that counts them, never dropped, and a block the lane cannot place
//! is counted in its level's caption. Heights do not move with pan and zoom: their scales are of the track, not of
//! the window.

use eventfull_store::{BlockFacts, ChunkCodec, ChunkGroup, ChunksExplain, LevelBlocks, Residency, ResidencyColumn, Rung};
use eventfull_time::push_fmt;

use super::{Answered, bytes};
use crate::amount::{Size, SizeText};
use crate::digits::group_digits;

/// A box's least length along the axis, in points: boxes closer than this are merged.
pub const BOX_MIN_PX: f64 = 1.0;

/// The bands under a lane, each present as its part is on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneBands {
    /// The chunk band.
    pub chunks: Option<ChunkBand>,
    /// The pieces the chunks lie in, over the chunk band.
    pub pieces: Vec<PieceBox>,
    /// The summary levels, coarsest first: the top lane first.
    pub pyramid: Vec<PyramidLane>,
    /// The bytes held in memory along the lane.
    pub memory: Option<MemoryArea>,
}

impl LaneBands {
    /// Whether no band is laid out.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_none() && self.pieces.is_empty() && self.pyramid.is_empty() && self.memory.is_none()
    }
}

/// The chunks of the window as boxes.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkBand {
    /// The boxes in order.
    pub boxes: Vec<ChunkBox>,
    /// The fill's scale: the block bytes of the track's largest chunk, in the window or not.
    pub scale: u64,
    /// Chunks of the window: the boxes' counts add up to it.
    pub total: usize,
    /// Their block bytes.
    pub bytes: u64,
}

impl ChunkBand {
    /// Its name and scale, for the lane's head: "chunks 1 024 · full 1.2 kB".
    pub fn caption(&self) -> String {
        format!("chunks {} \u{b7} full {}", group_digits(self.total as u64), bytes(self.scale))
    }
}

/// One chunk, or the chunks of a column or of neighbouring columns sharing a point merged.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends, a whole point past the start.
    pub along1: f64,
    /// Its fill across the band, 0 to 1: its chunks' mean block bytes over [ChunkBand::scale].
    pub fill: f64,
    /// Its chunks by state.
    pub states: ResidencyColumn,
    /// Chunks it stands for.
    pub chunks: usize,
    /// Their items.
    pub items: u64,
    /// Their stored bytes.
    pub bytes: u64,
    /// Their bytes held in memory, sums kept apart included.
    pub held_bytes: u64,
    /// Of them, the sums kept apart.
    pub sums_bytes: u64,
    /// The codec of its one chunk, when the reads hold it parsed.
    pub codec: Option<ChunkCodec>,
    /// The source (piece) and offset of its one chunk.
    pub place: Option<(usize, u64)>,
}

impl ChunkBox {
    /// Its state, the worst of its chunks'.
    pub fn state(&self) -> Residency {
        self.states.state()
    }

    /// Whether it stands for more than one chunk.
    pub fn merged(&self) -> bool {
        self.chunks > 1
    }

    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        #[expect(clippy::cast_precision_loss, reason = "a ratio shown")]
        let ratio = (self.items * eventfull_store::RAW_ITEM_BYTES) as f64 / self.bytes.max(1) as f64;
        let s = self.states;
        let mut out = vec![
            match (self.chunks, self.place) {
                (1, Some((source, offset))) => format!("chunk at source {source} +{}", group_digits(offset)),
                (n, _) => format!("{} chunks merged", group_digits(n as u64)),
            },
            format!("{} items \u{b7} {} stored \u{b7} \u{d7}{ratio:.1}", group_digits(self.items), bytes(self.bytes)),
            format!("{} in memory, of it {} sums kept apart", bytes(self.held_bytes), bytes(self.sums_bytes)),
            format!(
                "RAM {} \u{b7} disk {} \u{b7} unread {} \u{b7} pruned {} \u{b7} damaged {}",
                s.ram, s.disk, s.unread, s.pruned, s.damaged
            ),
        ];
        if let Some(k) = self.codec {
            out.push(format!(
                "codec t{}{} \u{b7} lz4 {}",
                k.time_mode,
                if k.ends { "+ends" } else { "" },
                bytes(k.lz4_bytes)
            ));
        }
        out
    }
}

/// A stretch of chunks lying in one piece, or in pieces that change inside a merged box.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends.
    pub along1: f64,
    /// The first and last source (piece) index; equal for one piece.
    pub sources: (usize, usize),
    /// Chunks of it in the window.
    pub chunks: usize,
}

impl PieceBox {
    /// Its name: "piece 2", "pieces 2–4".
    pub fn name(&self) -> String {
        match self.sources {
            (a, b) if a == b => format!("piece {a}"),
            (a, b) => format!("pieces {a}\u{2013}{b}"),
        }
    }

    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        vec![self.name(), format!("{} chunks in the window", group_digits(self.chunks as u64))]
    }
}

/// One summary level's lane, or the tree levels that have one block in the window folded into one lane.
#[derive(Debug, Clone, PartialEq)]
pub struct PyramidLane {
    /// The level, the finest of those folded.
    pub rung: Rung,
    /// The coarsest level folded into the lane; [Self::rung] when it holds one.
    pub up_to: Rung,
    /// Its blocks as boxes, in order: of [Self::rung].
    pub boxes: Vec<BlockBox>,
    /// The stretches along the axis this level answered this frame, whole points.
    pub answered: Vec<(f64, f64)>,
    /// The level's blocks over the window, the explain's count; of every level folded.
    pub total: usize,
    /// Of them, those held in memory.
    pub held: usize,
    /// Their bytes held in memory.
    pub held_bytes: u64,
    /// Blocks the lane could not place along the axis: counted, not drawn.
    pub unplaced: usize,
}

impl PyramidLane {
    /// Its name, for the lane's head: "tree L0", "tree L6–L10", "sum16".
    pub fn name(&self) -> String {
        match (self.rung, self.up_to) {
            (Rung::Tree(a), Rung::Tree(b)) if a != b => format!("tree L{a}\u{2013}L{b}"),
            (r, _) => r.short(),
        }
    }

    /// Its short name, for a narrow head: "L0", "L6–L10", "s16", "s128", "o1".
    pub fn short(&self) -> String {
        match (self.rung, self.up_to) {
            (Rung::Tree(a), Rung::Tree(b)) if a != b => format!("L{a}\u{2013}L{b}"),
            (Rung::Tree(a) | Rung::Series(a), _) => format!("L{a}"),
            (Rung::Sums16, _) => "s16".to_owned(),
            (Rung::Sums128, _) => "s128".to_owned(),
            (Rung::Overview(l), _) => format!("o{l}"),
        }
    }

    /// Its name and counts: "tree L0 · 12 blocks · 4 held".
    pub fn caption(&self) -> String {
        let mut out = format!(
            "{} \u{b7} {} blocks \u{b7} {} held",
            self.name(),
            group_digits(self.total as u64),
            group_digits(self.held as u64)
        );
        if self.up_to != self.rung {
            out.push_str(" \u{b7} one block each");
        }
        if self.unplaced > 0 {
            push_fmt!(out, " \u{b7} {} not placed", group_digits(self.unplaced as u64));
        }
        out
    }

    /// Whether this level answered somewhere along the lane this frame.
    pub fn answers(&self) -> bool {
        !self.answered.is_empty()
    }
}

/// One block of a level, or blocks of a column or sharing a point merged.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends.
    pub along1: f64,
    /// The level.
    pub rung: Rung,
    /// Blocks it stands for: for the sums levels, chunks.
    pub blocks: usize,
    /// Of them, those held in memory.
    pub held: usize,
    /// Whether a read of this frame took one of them.
    pub read: bool,
    /// The items (samples) they cover.
    pub ordinals: (u64, u64),
    /// Their bytes held in memory.
    pub held_bytes: u64,
    /// A series block's stored bytes, for one block.
    pub stored: Option<u64>,
}

impl BlockBox {
    /// Whether it stands for more than one block.
    pub fn merged(&self) -> bool {
        self.blocks > 1
    }

    /// The share of its blocks held in memory, 0 to 1.
    pub fn held_share(&self) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a share drawn")]
        let share = self.held as f64 / self.blocks.max(1) as f64;
        share
    }

    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        let unit = if self.rung.in_chunks() { "chunks' sums" } else { "blocks" };
        let what = match self.blocks {
            1 => format!("{} block", self.rung.short()),
            n => format!("{} {} {unit} merged", self.rung.short(), group_digits(n as u64)),
        };
        let mut items = format!("items {}..{}", group_digits(self.ordinals.0), group_digits(self.ordinals.1));
        if let Some(s) = self.stored {
            push_fmt!(items, " \u{b7} {} stored", bytes(s));
        }
        let mut held = format!(
            "held {} of {} \u{b7} {} in memory{}",
            group_digits(self.held as u64),
            group_digits(self.blocks as u64),
            bytes(self.held_bytes),
            if self.read { " \u{b7} read this frame" } else { "" }
        );
        if self.rung.in_chunks() {
            held.push_str(", counted with the chunks");
        }
        vec![what, items, held]
    }
}

/// The bytes held in memory along the lane, summed from the window's start.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryArea {
    /// The running total from each whole point along the axis on, in order: steps up at each column holding memory.
    pub steps: Vec<(f64, u64)>,
    /// The total at the window's end.
    pub total: u64,
    /// Bytes the reads hold for the whole track.
    pub track: u64,
    /// The band's full height in bytes: [Self::track] rounded up to 1, 2 or 5 times a power of ten, so the height of
    /// a total does not move with pan and zoom.
    pub scale: u64,
}

impl MemoryArea {
    /// The running total at `along`.
    pub fn at(&self, along: f64) -> u64 {
        let i = self.steps.partition_point(|(a, _)| *a <= along);
        i.checked_sub(1).and_then(|i| self.steps.get(i)).map_or(0, |(_, t)| *t)
    }

    /// Its name and scale, for the lane's head: "memory 1.2 MB · full 2.0 MB".
    pub fn caption(&self) -> String {
        format!("memory {} \u{b7} full {}", self.held(self.total), bytes(self.scale))
    }

    /// `n` bytes held, at the width of the band's scale.
    pub fn held(&self, n: u64) -> SizeText {
        Size(n).within(Size(self.scale))
    }

    /// Its readout at `along`, a line each.
    pub fn readout(&self, along: f64) -> Vec<String> {
        vec![
            format!("held from the window's start to here: {}", self.held(self.at(along))),
            format!("in the window {} \u{b7} for the track {}", self.held(self.total), self.held(self.track)),
            format!("the band's full height: {}", bytes(self.scale)),
        ]
    }
}

/// `n` rounded up to 1, 2 or 5 times a power of ten; 1 for 0.
pub fn nice_scale(n: u64) -> u64 {
    let mut p: u64 = 1;
    loop {
        for m in [1, 2, 5] {
            let s = p.saturating_mul(m);
            if s >= n || s == u64::MAX {
                return s;
            }
        }
        p = p.saturating_mul(10);
    }
}

/// What a read of this frame took, for the pyramid band: from an events lane's segments ([EventLane::read]) or a
/// series lane's read stamp.
///
/// [EventLane::read]: crate::events::EventLane::read
#[derive(Debug, Clone, Copy)]
pub enum Taken<'a> {
    /// The segments an events lane read, each with the level that answered it.
    Segments(&'a [crate::events::ReadSpan]),
    /// The series reader's stamp before the frame, and the level that answered the lane.
    Stamp(u64, Option<Answered>),
    /// Unknown: no block is marked read.
    Unknown,
}

/// The parts to lay out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Parts {
    pub chunks: bool,
    pub pieces: bool,
    pub pyramid: bool,
    pub memory: bool,
}

/// Where things lie along the lane: ticks of the lane's clock, samples of a series track to ticks, and a place in
/// the explained span ([ChunksExplain::span]) along the lane.
pub(super) struct Along<'a> {
    pub tick: &'a dyn Fn(i64) -> f64,
    pub sample: Option<&'a dyn Fn(u64) -> Option<i64>>,
    pub span: &'a dyn Fn(i128) -> Option<f64>,
    pub len: f64,
}

/// The bands of `e` under a lane.
pub(super) fn bands(e: &ChunksExplain, at: &Along<'_>, taken: Taken<'_>, parts: Parts) -> LaneBands {
    let shown: Vec<&ChunkGroup> = e.groups.iter().filter(|g| meets((at.tick)(g.ticks.0), (at.tick)(g.ticks.1), at.len)).collect();
    let mut out = LaneBands::default();
    if parts.chunks {
        out.chunks = Some(chunk_band(e, &shown, at));
    }
    if parts.pieces {
        out.pieces = pieces(&shown, at);
    }
    if parts.pyramid {
        out.pyramid = pyramid(&e.levels, at, taken);
    }
    if parts.memory {
        out.memory = Some(memory(e, at));
    }
    out
}

fn meets(a: f64, b: f64, len: f64) -> bool {
    b >= 0.0 && a <= len
}

/// `a..b` held to the lane and rounded to whole points, at least [BOX_MIN_PX] long: neighbours that tile stay apart,
/// a box under a point long reaches into the next one's point and is merged with it.
fn snap(a: f64, b: f64, len: f64) -> (f64, f64) {
    let last = (len - BOX_MIN_PX).max(0.0).floor();
    let a0 = a.max(0.0).min(len).round().min(last);
    let b0 = b.max(0.0).min(len).round().max(a0 + BOX_MIN_PX);
    (a0, b0)
}

fn chunk_band(e: &ChunksExplain, shown: &[&ChunkGroup], at: &Along<'_>) -> ChunkBand {
    let mut boxes: Vec<ChunkBox> = Vec::new();
    for g in shown {
        let (a, b) = snap((at.tick)(g.ticks.0), (at.tick)(g.ticks.1), at.len);
        match boxes.last_mut() {
            Some(m) if a < m.along1 => {
                m.along1 = m.along1.max(b);
                m.states.ram += g.states.ram;
                m.states.disk += g.states.disk;
                m.states.unread += g.states.unread;
                m.states.pruned += g.states.pruned;
                m.states.damaged += g.states.damaged;
                m.chunks += g.chunks;
                m.items += g.items;
                m.bytes += g.bytes;
                m.held_bytes += g.held_bytes;
                m.sums_bytes += g.sums_bytes;
                m.codec = None;
                m.place = None;
            }
            _ => boxes.push(ChunkBox {
                along0: a,
                along1: b,
                fill: 0.0,
                states: g.states,
                chunks: g.chunks,
                items: g.items,
                bytes: g.bytes,
                held_bytes: g.held_bytes,
                sums_bytes: g.sums_bytes,
                codec: g.one.and_then(|c| c.codec),
                place: g.one.map(|c| (c.source, c.offset)),
            }),
        }
    }
    for b in &mut boxes {
        #[expect(clippy::cast_precision_loss, reason = "a fill drawn")]
        let fill = b.bytes as f64 / b.chunks.max(1) as f64 / e.largest.max(1) as f64;
        b.fill = fill.min(1.0);
    }
    ChunkBand { boxes, scale: e.largest, total: e.total, bytes: e.bytes }
}

fn pieces(shown: &[&ChunkGroup], at: &Along<'_>) -> Vec<PieceBox> {
    let mut out: Vec<PieceBox> = Vec::new();
    for g in shown {
        let (a, b) = snap((at.tick)(g.ticks.0), (at.tick)(g.ticks.1), at.len);
        match out.last_mut() {
            // the same piece goes on; a group whose pieces change inside joins the box it starts in
            Some(p) if p.sources.1 == g.sources.0 || a < p.along1 => {
                p.along1 = p.along1.max(b);
                p.sources.1 = p.sources.1.max(g.sources.1);
                p.chunks += g.chunks;
            }
            _ => out.push(PieceBox { along0: a, along1: b, sources: g.sources, chunks: g.chunks }),
        }
    }
    out
}

/// Where block `b` lies along the axis; None when its ticks are not known.
fn block_along(b: &BlockFacts, at: &Along<'_>) -> Option<(f64, f64)> {
    let (t0, t1) = match (b.ticks, at.sample) {
        (Some(t), _) => t,
        (None, Some(f)) => (f(b.ordinals.0)?, f(b.ordinals.1.saturating_sub(1).max(b.ordinals.0))?),
        (None, None) => return None,
    };
    Some(((at.tick)(t0), (at.tick)(t1)))
}

/// The level of the block a segment was answered from, for an events level.
fn rung_of(span: &crate::events::ReadSpan) -> Option<Rung> {
    match span.answered {
        Answered::Sums16 => Some(Rung::Sums16),
        Answered::Sums128 => Some(Rung::Sums128),
        Answered::Tree => {
            let j = span.block.checked_ilog2()?.checked_sub(eventfull_store::LEAF_ITEMS.ilog2())?;
            Some(Rung::Tree(u8::try_from(j).ok()?))
        }
        _ => None,
    }
}

/// The levels' lanes, coarsest first, the coarse tree levels with one block in the window folded into one lane.
fn pyramid(levels: &[LevelBlocks], at: &Along<'_>, taken: Taken<'_>) -> Vec<PyramidLane> {
    let mut out: Vec<PyramidLane> = Vec::new();
    for l in levels {
        let lane = pyramid_lane(l, at, taken);
        match out.last_mut() {
            // a coarser tree level with one block, after a finer one with one block: one lane for both
            Some(m) if l.total == 1 && one_block_each(m) && matches!(l.rung, Rung::Tree(_)) => {
                m.up_to = l.rung;
                m.total += lane.total;
                m.held += lane.held;
                m.held_bytes += lane.held_bytes;
                m.unplaced += lane.unplaced;
                m.answered.extend(lane.answered);
            }
            _ => out.push(lane),
        }
    }
    out.reverse();
    out
}

/// Whether `m` is a tree lane whose levels, one or folded, have one block each in the window.
fn one_block_each(m: &PyramidLane) -> bool {
    match (m.rung, m.up_to) {
        (Rung::Tree(a), Rung::Tree(b)) => m.total == usize::from(b - a) + 1,
        _ => false,
    }
}

fn pyramid_lane(l: &LevelBlocks, at: &Along<'_>, taken: Taken<'_>) -> PyramidLane {
    let read = |b: &BlockFacts| match taken {
        Taken::Segments(spans) => spans
            .iter()
            .any(|s| rung_of(s) == Some(l.rung) && s.ordinals.start < b.ordinals.1 && b.ordinals.0 < s.ordinals.end),
        Taken::Stamp(before, _) => b.stamp > before,
        Taken::Unknown => false,
    };
    let mut boxes: Vec<BlockBox> = Vec::new();
    let mut unplaced = 0;
    for b in &l.blocks {
        let Some((a, z)) = block_along(b, at).filter(|(a, z)| meets(*a, *z, at.len)) else {
            unplaced += b.joined;
            continue;
        };
        let (a, z) = snap(a, z, at.len);
        let r = read(b);
        match boxes.last_mut() {
            Some(m) if a < m.along1 => {
                m.along1 = m.along1.max(z);
                m.blocks += b.joined;
                m.held += b.held;
                m.read |= r;
                m.ordinals.1 = b.ordinals.1;
                m.held_bytes += b.held_bytes;
                m.stored = None;
            }
            _ => boxes.push(BlockBox {
                along0: a,
                along1: z,
                rung: l.rung,
                blocks: b.joined,
                held: b.held,
                read: r,
                ordinals: b.ordinals,
                held_bytes: b.held_bytes,
                stored: b.stored,
            }),
        }
    }
    let answered = match taken {
        Taken::Segments(spans) => joined(
            spans
                .iter()
                .filter(|s| rung_of(s) == Some(l.rung) && meets(s.along0, s.along1, at.len))
                .map(|s| snap(s.along0, s.along1, at.len)),
        ),
        // a series lane is answered by one level: where it has blocks, not over the gaps
        Taken::Stamp(_, Some(Answered::Nodes { level, .. })) if Rung::Series(level) == l.rung => {
            joined(boxes.iter().map(|b| (b.along0, b.along1)))
        }
        _ => Vec::new(),
    };
    PyramidLane {
        rung: l.rung,
        up_to: l.rung,
        boxes,
        answered,
        total: l.total,
        held: l.held,
        held_bytes: l.held_bytes,
        unplaced,
    }
}

/// Stretches `s` in order, those touching joined.
fn joined(s: impl Iterator<Item = (f64, f64)>) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, z) in s {
        match out.last_mut() {
            Some(m) if a <= m.1 => m.1 = m.1.max(z),
            _ => out.push((a, z)),
        }
    }
    out
}

/// The running total of the explain's memory per column, each column's bytes from where it starts.
fn memory(e: &ChunksExplain, at: &Along<'_>) -> MemoryArea {
    let mut steps: Vec<(f64, u64)> = Vec::new();
    let mut total = 0;
    for (c, n) in e.memory.iter().enumerate().filter(|(_, n)| **n > 0) {
        let Some(a) = (at.span)(e.column_start(c)) else { continue };
        total += n;
        let a = a.max(0.0).min(at.len).round();
        match steps.last_mut() {
            Some(s) if s.0 >= a => s.1 = total,
            _ => steps.push((a, total)),
        }
    }
    MemoryArea {
        steps,
        total,
        track: e.track_held_bytes,
        scale: nice_scale(e.track_held_bytes.max(total)),
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;

    fn group(column: usize, at: i64, states: ResidencyColumn) -> ChunkGroup {
        ChunkGroup {
            column,
            chunks: states.chunks() as usize,
            ordinals: (0, 1),
            ticks: (at, at + 1),
            items: 1,
            bytes: 100,
            sources: (0, 0),
            states,
            held_bytes: 0,
            sums_bytes: 0,
            one: None,
        }
    }

    /// A pruned chunk's box is pruned, never damaged; merged with a damaged one it is damaged, the worst.
    #[test]
    fn a_pruned_chunk_is_drawn_pruned() {
        let pruned = ResidencyColumn { pruned: 2, ..ResidencyColumn::default() };
        let damaged = ResidencyColumn { damaged: 1, ..ResidencyColumn::default() };
        let e = ChunksExplain::default();
        let tick = |t: i64| t as f64;
        let at = Along { tick: &tick, sample: None, span: &|_| None, len: 100.0 };
        let (a, b, c) = (group(0, 10, pruned), group(1, 50, pruned), group(2, 50, damaged));
        let band = chunk_band(&e, &[&a, &b, &c], &at);
        assert_eq!(band.boxes.len(), 2, "{band:?}");
        assert_eq!(band.boxes[0].state(), Residency::Pruned);
        assert!(
            band.boxes[0].readout().iter().any(|l| l.contains("pruned 2 \u{b7} damaged 0")),
            "{:?}",
            band.boxes[0].readout()
        );
        assert_eq!(band.boxes[1].state(), Residency::Damaged, "the worst of a merged box");
    }

    #[test]
    fn scales_round_up_to_one_two_five() {
        assert_eq!(
            [0, 1, 2, 3, 6, 10, 11, 4_500, 2_000_001].map(nice_scale),
            [1, 1, 2, 5, 10, 10, 20, 5_000, 5_000_000]
        );
    }
}
