//! The bands under a lane (TL-76): how the store holds the lane's data, laid out along the lane's own time axis, for
//! the overlay's layout and memory styles ([OverlayStyle](super::OverlayStyle)).
//!
//! From the store's explain ([ChunksExplain]) alone, which reads nothing: a chunk band, a box per chunk filled in
//! proportion to its bytes against the largest chunk shown and coloured by its state, with a thinner band of the
//! pieces the chunks lie in; a pyramid band, a lane per summary level with a box per block that level has, held or
//! not, outlined when a read of this frame took it, the stretches its level answered marked; and the running total of
//! the bytes held in memory along the lane. Every box lies on whole points; boxes that share a point are merged into
//! one that counts them, never dropped.

use eventfull_store::{BlockFacts, ChunkCodec, ChunkFacts, ChunksExplain, LevelBlocks, Residency, ResidencyColumn, Rung};

use super::{Answered, bytes};
use crate::digits::group_digits;

/// A box's least length along the axis, in points: boxes closer than this are merged.
pub const BOX_MIN_PX: f64 = 1.0;

/// The bands under a lane, each present as its part is on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneBands {
    /// The chunk band.
    pub chunks: Option<ChunkBand>,
    /// The pieces the chunks shown lie in, over the chunk band.
    pub pieces: Vec<PieceBox>,
    /// The summary levels, finest first.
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
    /// The bytes of the largest chunk shown: a box's fill is its largest chunk's bytes over these.
    pub bytes_max: u64,
    /// Chunks of the window, the explain's full count.
    pub total: usize,
    /// Of them, those the explain listed and the band shows.
    pub listed: usize,
}

/// One chunk, or neighbours sharing a point merged.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends, a whole point past the start.
    pub along1: f64,
    /// Its fill across the band, 0 to 1: the largest of its chunks' bytes over [ChunkBand::bytes_max].
    pub fill: f64,
    /// Its chunks by state.
    pub states: ResidencyColumn,
    /// Chunks it stands for.
    pub chunks: usize,
    /// Their items.
    pub items: u64,
    /// Their stored bytes.
    pub bytes: u64,
    /// The largest of their stored bytes.
    pub bytes_largest: u64,
    /// Their bytes held in memory, sums kept apart included.
    pub held_bytes: u64,
    /// The codec of its one chunk, when the reads hold it parsed.
    pub codec: Option<ChunkCodec>,
    /// The source (piece) and offset of its first chunk.
    pub place: (usize, u64),
}

impl ChunkBox {
    /// Its state, the worst of its chunks'.
    pub fn state(&self) -> Residency {
        self.states.state()
    }

    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        #[expect(clippy::cast_precision_loss, reason = "a ratio shown")]
        let ratio = (self.items * eventfull_store::RAW_ITEM_BYTES) as f64 / self.bytes.max(1) as f64;
        let s = self.states;
        let mut out = vec![
            match self.chunks {
                1 => format!("chunk at source {} +{}", self.place.0, group_digits(self.place.1)),
                n => format!(
                    "{} chunks merged, from source {} +{}",
                    group_digits(n as u64),
                    self.place.0,
                    group_digits(self.place.1)
                ),
            },
            format!("{} items \u{b7} {} stored \u{b7} \u{d7}{ratio:.1}", group_digits(self.items), bytes(self.bytes)),
            format!("{} in memory", bytes(self.held_bytes)),
            format!("RAM {} \u{b7} disk {} \u{b7} unread {} \u{b7} damaged {}", s.ram, s.disk, s.unread, s.damaged),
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

/// A stretch of chunks lying in one piece.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends.
    pub along1: f64,
    /// The source (piece) index.
    pub source: usize,
    /// Chunks of it shown.
    pub chunks: usize,
}

impl PieceBox {
    /// Its name: "piece 2".
    pub fn name(&self) -> String {
        format!("piece {}", self.source)
    }

    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        vec![self.name(), format!("{} chunks shown", group_digits(self.chunks as u64))]
    }
}

/// One summary level's lane.
#[derive(Debug, Clone, PartialEq)]
pub struct PyramidLane {
    /// The level.
    pub rung: Rung,
    /// Its blocks as boxes, in order.
    pub boxes: Vec<BlockBox>,
    /// The stretches along the axis this level answered this frame, whole points.
    pub answered: Vec<(f64, f64)>,
    /// The level's blocks over the window, the explain's full count.
    pub total: usize,
    /// Of them, those held in memory.
    pub held: usize,
    /// Their bytes.
    pub bytes: u64,
    /// Their bytes held in memory.
    pub held_bytes: u64,
}

impl PyramidLane {
    /// Its name and counts, for its head: "L0 · 12 blocks · 4 held".
    pub fn caption(&self) -> String {
        format!(
            "{} \u{b7} {} blocks \u{b7} {} held",
            self.rung.short(),
            group_digits(self.total as u64),
            group_digits(self.held as u64)
        )
    }
}

/// One block of a level, or neighbours sharing a point merged.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockBox {
    /// Where it starts along the axis, a whole point.
    pub along0: f64,
    /// ... and ends.
    pub along1: f64,
    /// The level.
    pub rung: Rung,
    /// Blocks it stands for.
    pub blocks: u32,
    /// Of them, those held in memory.
    pub held: u32,
    /// Whether a read of this frame took one of them.
    pub read: bool,
    /// The items (samples) they cover.
    pub ordinals: (u64, u64),
    /// Their bytes: stored for series blocks, in memory for the others.
    pub bytes: u64,
    /// Their bytes held in memory.
    pub held_bytes: u64,
}

impl BlockBox {
    /// Its readout, a line each.
    pub fn readout(&self) -> Vec<String> {
        let what = match self.blocks {
            1 => format!("{} block", self.rung.short()),
            n => format!("{} {} blocks merged", self.rung.short(), group_digits(u64::from(n))),
        };
        vec![
            what,
            format!(
                "items {}..{} \u{b7} {}",
                group_digits(self.ordinals.0),
                group_digits(self.ordinals.1),
                bytes(self.bytes)
            ),
            format!(
                "held {} of {} \u{b7} {} in memory{}",
                self.held,
                self.blocks,
                bytes(self.held_bytes),
                if self.read { " \u{b7} read this frame" } else { "" }
            ),
        ]
    }
}

/// The bytes held in memory along the lane, summed from the window's start.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryArea {
    /// The running total from each whole point along the axis on, in order: steps up at each chunk or block held.
    pub steps: Vec<(f64, u64)>,
    /// The total at the window's end.
    pub total: u64,
    /// Of it, bytes of chunks, with their sums kept apart.
    pub chunks: u64,
    /// Of it, bytes of summary blocks.
    pub summaries: u64,
}

impl MemoryArea {
    /// The running total at `along`.
    pub fn at(&self, along: f64) -> u64 {
        let i = self.steps.partition_point(|(a, _)| *a <= along);
        i.checked_sub(1).and_then(|i| self.steps.get(i)).map_or(0, |(_, t)| *t)
    }

    /// Its readout at `along`, a line each.
    pub fn readout(&self, along: f64) -> Vec<String> {
        vec![
            format!("held from the window's start to here: {}", bytes(self.at(along))),
            format!(
                "in the window: {} \u{b7} chunks {} \u{b7} summaries {}",
                bytes(self.total),
                bytes(self.chunks),
                bytes(self.summaries)
            ),
        ]
    }
}

/// What a read of this frame took, for the pyramid band: from an events lane's segments ([EventRow::read]) or a
/// series lane's read stamp.
///
/// [EventRow::read]: crate::events::EventRow::read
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

/// Where things lie along the lane: ticks of the lane's clock, and samples of a series track to ticks.
pub(super) struct Along<'a> {
    pub tick: &'a dyn Fn(i64) -> f64,
    pub sample: Option<&'a dyn Fn(u64) -> Option<i64>>,
    pub len: f64,
}

/// The bands of `e` under a lane.
pub(super) fn bands(e: &ChunksExplain, at: &Along<'_>, taken: Taken<'_>, parts: Parts) -> LaneBands {
    let shown: Vec<&ChunkFacts> = e.chunks.iter().filter(|c| meets((at.tick)(c.ticks.0), (at.tick)(c.ticks.1), at.len)).collect();
    let mut out = LaneBands::default();
    if parts.chunks {
        out.chunks = Some(chunk_band(e, &shown, at));
    }
    if parts.pieces {
        out.pieces = pieces(&shown, at);
    }
    if parts.pyramid {
        out.pyramid = e.levels.iter().map(|l| pyramid_lane(l, at, taken)).collect();
    }
    if parts.memory {
        out.memory = Some(memory(&shown, &e.levels, at));
    }
    out
}

fn meets(a: f64, b: f64, len: f64) -> bool {
    b >= 0.0 && a <= len
}

/// `a..b` held to the lane and rounded to whole points, at least [BOX_MIN_PX] long: neighbours that tile stay apart,
/// a box under a point long reaches into the next one's point and is merged with it.
fn snap(a: f64, b: f64, len: f64) -> (f64, f64) {
    let a0 = a.max(0.0).min(len).round();
    let b0 = b.max(0.0).min(len).round().max(a0 + BOX_MIN_PX);
    (a0, b0)
}

fn chunk_band(e: &ChunksExplain, shown: &[&ChunkFacts], at: &Along<'_>) -> ChunkBand {
    let bytes_max = shown.iter().map(|c| c.bytes).max().unwrap_or(0);
    let mut boxes: Vec<ChunkBox> = Vec::new();
    for c in shown {
        let (a, b) = snap((at.tick)(c.ticks.0), (at.tick)(c.ticks.1), at.len);
        let mut states = ResidencyColumn::default();
        match c.state {
            Residency::Ram => states.ram = 1,
            Residency::Disk => states.disk = 1,
            Residency::Unread => states.unread = 1,
            Residency::Damaged => states.damaged = 1,
            Residency::NoData => {}
        }
        let held = c.held_bytes + c.sums_bytes;
        match boxes.last_mut() {
            Some(m) if a < m.along1 => {
                m.along1 = m.along1.max(b);
                m.states.ram += states.ram;
                m.states.disk += states.disk;
                m.states.unread += states.unread;
                m.states.damaged += states.damaged;
                m.chunks += 1;
                m.items += c.items();
                m.bytes += c.bytes;
                m.bytes_largest = m.bytes_largest.max(c.bytes);
                m.held_bytes += held;
                m.codec = None;
            }
            _ => boxes.push(ChunkBox {
                along0: a,
                along1: b,
                fill: 0.0,
                states,
                chunks: 1,
                items: c.items(),
                bytes: c.bytes,
                bytes_largest: c.bytes,
                held_bytes: held,
                codec: c.codec,
                place: (c.source, c.offset),
            }),
        }
    }
    for b in &mut boxes {
        #[expect(clippy::cast_precision_loss, reason = "a fill drawn")]
        let fill = b.bytes_largest as f64 / bytes_max.max(1) as f64;
        b.fill = fill;
    }
    ChunkBand { boxes, bytes_max, total: e.total, listed: e.chunks.len() }
}

fn pieces(shown: &[&ChunkFacts], at: &Along<'_>) -> Vec<PieceBox> {
    let mut out: Vec<PieceBox> = Vec::new();
    for c in shown {
        let (a, b) = snap((at.tick)(c.ticks.0), (at.tick)(c.ticks.1), at.len);
        match out.last_mut() {
            Some(p) if p.source == c.source => {
                p.along1 = p.along1.max(b);
                p.chunks += 1;
            }
            _ => out.push(PieceBox { along0: a, along1: b, source: c.source, chunks: 1 }),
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

/// The items of a block of `rung`, for an events level: what a segment answered from it spans.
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

fn pyramid_lane(l: &LevelBlocks, at: &Along<'_>, taken: Taken<'_>) -> PyramidLane {
    let read = |b: &BlockFacts| match taken {
        Taken::Segments(spans) => spans
            .iter()
            .any(|s| rung_of(s) == Some(l.rung) && s.ordinals.start < b.ordinals.1 && b.ordinals.0 < s.ordinals.end),
        Taken::Stamp(before, _) => b.stamp > before,
        Taken::Unknown => false,
    };
    let mut boxes: Vec<BlockBox> = Vec::new();
    for b in &l.blocks {
        let Some((a, z)) = block_along(b, at).filter(|(a, z)| meets(*a, *z, at.len)) else {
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
                m.bytes += b.bytes;
                m.held_bytes += b.held_bytes;
            }
            _ => boxes.push(BlockBox {
                along0: a,
                along1: z,
                rung: l.rung,
                blocks: b.joined,
                held: b.held,
                read: r,
                ordinals: b.ordinals,
                bytes: b.bytes,
                held_bytes: b.held_bytes,
            }),
        }
    }
    let answered = match taken {
        Taken::Segments(spans) => {
            let mut out: Vec<(f64, f64)> = Vec::new();
            for s in spans.iter().filter(|s| rung_of(s) == Some(l.rung)) {
                if !meets(s.along0, s.along1, at.len) {
                    continue;
                }
                let (a, z) = snap(s.along0, s.along1, at.len);
                match out.last_mut() {
                    Some(m) if a <= m.1 => m.1 = m.1.max(z),
                    _ => out.push((a, z)),
                }
            }
            out
        }
        Taken::Stamp(_, Some(Answered::Nodes { level, .. })) if Rung::Series(level) == l.rung => vec![(0.0, at.len.floor())],
        _ => Vec::new(),
    };
    PyramidLane {
        rung: l.rung,
        boxes,
        answered,
        total: l.total,
        held: l.held,
        bytes: l.bytes,
        held_bytes: l.held_bytes,
    }
}

fn memory(shown: &[&ChunkFacts], levels: &[LevelBlocks], at: &Along<'_>) -> MemoryArea {
    let mut adds: Vec<(f64, u64)> = Vec::new();
    let mut chunks = 0;
    for c in shown {
        let held = c.held_bytes + c.sums_bytes;
        if held > 0 {
            adds.push((snap((at.tick)(c.ticks.0), (at.tick)(c.ticks.1), at.len).0, held));
            chunks += held;
        }
    }
    let mut summaries = 0;
    for b in levels.iter().flat_map(|l| &l.blocks).filter(|b| b.held_bytes > 0) {
        let Some((a, z)) = block_along(b, at).filter(|(a, z)| meets(*a, *z, at.len)) else {
            continue;
        };
        adds.push((snap(a, z, at.len).0, b.held_bytes));
        summaries += b.held_bytes;
    }
    adds.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut steps: Vec<(f64, u64)> = Vec::new();
    let mut total = 0;
    for (a, n) in adds {
        total += n;
        match steps.last_mut() {
            Some(s) if s.0 == a => s.1 = total,
            _ => steps.push((a, total)),
        }
    }
    MemoryArea { steps, total, chunks, summaries }
}
