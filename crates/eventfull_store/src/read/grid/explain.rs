//! What a grid track's blocks take over a range of time steps, from its index alone (CORE-214): the chunks of its
//! cells, its space overviews and its tiles' summary blocks, as `read/explain.rs` tells them of the other kinds.
//!
//! Its ordinals are time steps. Every tile has chunks of the same steps, so chunks and bytes count each tile's while
//! items count a step once, by the first tile. Grid reads keep no verdict of a block: a chunk counts as unread in a
//! file, as held in a run kept in memory.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::TrackId;

use super::{ByTile, TileRef};
use crate::error::StoreError;
use crate::read::explain::{self, Listed};
use crate::read::residency::column_spans;
use crate::read::{
    BlockFacts, ChainReader, ChunkFacts, ChunkGroup, ChunkRef, ChunksExplain, EXPLAIN_COLUMNS_MAX, LevelBlocks, Residency, ResidencyColumn,
    Rung, Stretch, StretchKind,
};
use crate::sources::PieceSources;

/// The columns of an explain over time steps.
struct StepColumns {
    range: Range<u64>,
    /// The first step of each column, ascending
    starts: Vec<u64>,
}

impl StepColumns {
    fn new(range: Range<u64>, columns: usize) -> Self {
        let span = i128::from(range.start)..i128::from(range.end);
        let starts = column_spans(span, columns)
            .map(|s| u64::try_from(s.start).expect("a column starts inside a range of u64 steps"))
            .collect();
        Self { range, starts }
    }

    /// The column step `item` is in: the first for one before the range.
    fn of(&self, item: u64) -> usize {
        self.starts.partition_point(|s| *s <= item).saturating_sub(1)
    }

    /// The blocks of a tile's `list` reaching into the range.
    fn meeting<'a>(&'a self, list: &'a super::Segmented<TileRef>) -> impl Iterator<Item = &'a ChunkRef> + 'a {
        let from = list.partition_point(|b| b.chunk.end_item() <= self.range.start);
        list.iter_from(from).map(|b| &b.chunk).take_while(|c| c.first_item < self.range.end)
    }

    /// Those of every tile of `blocks`, in order of their first step.
    fn all<'a>(&'a self, blocks: &'a ByTile) -> Vec<&'a ChunkRef> {
        let mut all: Vec<&ChunkRef> = blocks.values().flat_map(|list| self.meeting(list)).collect();
        all.sort_by_key(|c| c.first_item);
        all
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The blocks of grid track `track` over its time steps `steps`, at the resolution of `columns` columns of equal
    /// steps: reads no block, from the grid's index ([Self::grid_index]).
    ///
    /// [ChunksExplain::items] counts time steps; the levels are the space overviews ([Rung::Overview]) and the tiles'
    /// summary blocks ([Rung::Series]). A block is in the column its first step is in, one starting before the range
    /// in the first. Its work: a look per chunk of the track and per summary block of the range.
    ///
    /// # Errors
    ///
    /// Those of [Self::grid_index].
    pub fn explain_grid(&self, track: TrackId, steps: Range<u64>, columns: usize) -> Result<ChunksExplain, StoreError> {
        let index = self.grid_index(track)?;
        let columns = columns.clamp(1, EXPLAIN_COLUMNS_MAX);
        let in_memory = self.sources.in_memory();
        let source = |c: &ChunkRef| self.source_of(c);
        let cols = StepColumns::new(steps.clone(), columns);
        let mut out = ChunksExplain {
            span: (i128::from(steps.start), i128::from(steps.end)),
            columns,
            ..ChunksExplain::default()
        };
        if let Some(cells) = index.chunks.first() {
            explain_cells(cells, &cols, (&source, in_memory), &mut out);
        }
        let first = index.items().start;
        if self.pieces.first() > 0 && steps.start < first {
            out.dropped = first;
        }
        out.open = index
            .open_stretch()
            .filter(|s| s.first_item < steps.end && s.first_item.saturating_add(s.count) > steps.start)
            .map(|s| (s.count, s.first_tick, s.last_tick));
        let overviews = (0u8..).zip(&index.chunks).skip(1).map(|(l, blocks)| (Rung::Overview(l), blocks));
        let nodes = index.summaries.iter().map(|(l, blocks)| (Rung::Series(*l), blocks));
        out.levels = overviews
            .chain(nodes)
            .filter_map(|(rung, blocks)| level(rung, &cols.all(blocks), &cols, in_memory))
            .collect();
        explain::count_memory(&mut out);
        if in_memory {
            out.track_held_bytes = index.bytes.cells + index.bytes.summaries;
        }
        Ok(out)
    }

    /// The source chunk `c` of this reader is in.
    fn source_of(&self, c: &ChunkRef) -> usize {
        self.pieces.get(c.piece).expect("chunk refs name pieces of this reader").source
    }
}

/// The chunks `cells` of the cells as written over `cols` into `out`, `source` the source of a chunk, `in_memory`
/// whether the sources are held in memory.
fn explain_cells(cells: &ByTile, cols: &StepColumns, (source, in_memory): (&dyn Fn(&ChunkRef) -> usize, bool), out: &mut ChunksExplain) {
    out.largest = cells.values().flat_map(|l| l.iter_from(0)).map(|b| u64::from(b.chunk.len)).max().unwrap_or(0);
    let mut groups: BTreeMap<usize, ChunkGroup> = BTreeMap::new();
    for c in cols.all(cells) {
        let one = facts(c, source(c), in_memory);
        let column = cols.of(c.first_item);
        groups.entry(column).and_modify(|g| join(g, &one)).or_insert_with(|| group(column, one, in_memory));
    }
    // the steps once: those of the first tile
    if let Some(list) = cells.values().next() {
        for c in cols.meeting(list) {
            if let Some(g) = groups.get_mut(&cols.of(c.first_item)) {
                g.items += c.count;
            }
        }
        (out.unread_stretches, out.lost_stretches, out.lost) = stretches(cols.meeting(list), &mut out.stretches);
    }
    out.groups = groups.into_values().collect();
    for g in &out.groups {
        out.total += g.chunks;
        out.items += g.items;
        out.bytes += g.bytes;
        out.states.ram = out.states.ram.saturating_add(g.states.ram);
        out.states.unread = out.states.unread.saturating_add(g.states.unread);
    }
    out.unread = out.total;
}

/// Chunk `c` of source `source` alone.
fn facts(c: &ChunkRef, source: usize, in_memory: bool) -> ChunkFacts {
    let bytes = u64::from(c.len);
    ChunkFacts {
        ordinals: (c.first_item, c.end_item()),
        ticks: (c.first_tick, c.last_tick),
        latest_end: c.latest_end,
        source,
        offset: c.offset,
        bytes,
        state: if in_memory { Residency::Ram } else { Residency::Unread },
        codec: None,
        held_bytes: if in_memory { bytes } else { 0 },
        sums_bytes: 0,
    }
}

/// The group of column `column` of chunk `one`, its steps not counted yet.
fn group(column: usize, one: ChunkFacts, in_memory: bool) -> ChunkGroup {
    ChunkGroup {
        column,
        chunks: 1,
        ordinals: one.ordinals,
        ticks: one.ticks,
        items: 0,
        bytes: one.bytes,
        sources: (one.source, one.source),
        states: ResidencyColumn {
            ram: u32::from(in_memory),
            unread: u32::from(!in_memory),
            ..ResidencyColumn::default()
        },
        held_bytes: one.held_bytes,
        sums_bytes: 0,
        one: Some(one),
    }
}

/// Take chunk `c` into `g`, its steps not counted.
fn join(g: &mut ChunkGroup, c: &ChunkFacts) {
    g.chunks += 1;
    g.ordinals = (g.ordinals.0.min(c.ordinals.0), g.ordinals.1.max(c.ordinals.1));
    g.ticks = (g.ticks.0.min(c.ticks.0), g.ticks.1.max(c.ticks.1));
    g.bytes += c.bytes;
    g.sources = (g.sources.0.min(c.source), g.sources.1.max(c.source));
    match c.state {
        Residency::Ram => g.states.ram = g.states.ram.saturating_add(1),
        _ => g.states.unread = g.states.unread.saturating_add(1),
    }
    g.held_bytes += c.held_bytes;
    g.one = None;
}

/// The blocks `blocks` of level `rung`, in order of their first step: one by one while they are no more than the
/// columns, else joined per column. None for no block.
fn level(rung: Rung, blocks: &[&ChunkRef], cols: &StepColumns, in_memory: bool) -> Option<LevelBlocks> {
    let listed = blocks.len() <= cols.starts.len();
    let mut out: Vec<BlockFacts> = Vec::new();
    for c in blocks {
        let column = cols.of(c.first_item);
        let bytes = u64::from(c.len);
        let (held, held_bytes) = if in_memory { (1, bytes) } else { (0, 0) };
        match out.last_mut().filter(|b| !listed && b.column == column) {
            Some(b) => {
                b.ordinals.1 = b.ordinals.1.max(c.end_item());
                b.ticks = b.ticks.map(|(a, z)| (a.min(c.first_tick), z.max(c.last_tick)));
                b.joined += 1;
                b.held += held;
                b.held_bytes += held_bytes;
                b.stored = None;
            }
            None => out.push(BlockFacts {
                column,
                ordinals: (c.first_item, c.end_item()),
                ticks: Some((c.first_tick, c.last_tick)),
                joined: 1,
                held,
                held_bytes,
                stored: Some(bytes),
                stamp: 0,
            }),
        }
    }
    LevelBlocks::of(rung, out)
}

/// The stretches of steps `chunks`, one tile's in order, hold, none of them checked, and those lost between them, into
/// `out` in order: how many of each, and the steps lost.
fn stretches<'a>(chunks: impl Iterator<Item = &'a ChunkRef>, out: &mut Vec<Stretch>) -> (usize, usize, u64) {
    let stretch = |kind, ordinals: Range<u64>, ticks| Stretch { kind, ordinals, ticks, place: None, stretches: 1 };
    let (mut unread, mut lost) = (Listed::default(), Listed::default());
    let (mut unread_out, mut lost_out) = (Vec::new(), Vec::new());
    let mut steps = 0;
    let mut run: Option<Stretch> = None;
    for c in chunks {
        match &mut run {
            Some(r) if c.first_item <= r.ordinals.end => {
                r.ordinals.end = r.ordinals.end.max(c.end_item());
                r.ticks.1 = r.ticks.1.max(c.last_tick);
            }
            _ => {
                let next = stretch(StretchKind::Unread, c.first_item..c.end_item(), (c.first_tick, c.last_tick));
                if let Some(done) = run.replace(next) {
                    steps += c.first_item - done.ordinals.end;
                    lost.add(
                        &mut lost_out,
                        stretch(StretchKind::Lost, done.ordinals.end..c.first_item, (done.ticks.1, c.first_tick)),
                    );
                    unread.add(&mut unread_out, done);
                }
            }
        }
    }
    if let Some(done) = run {
        unread.add(&mut unread_out, done);
    }
    let counts = (unread.finish(&mut unread_out), lost.finish(&mut lost_out), steps);
    out.extend(unread_out.into_iter().chain(lost_out));
    out.sort_by_key(|s| (s.ordinals.start, s.kind as u8));
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` steps from `first`, 10 ticks each.
    fn chunk(first: u64, count: u64) -> ChunkRef {
        let tick = |step: u64| i64::try_from(step * 10).expect("a small step");
        ChunkRef {
            piece: 0,
            offset: first,
            len: 100,
            first_item: first,
            count,
            first_tick: tick(first),
            last_tick: tick(first + count - 1),
            latest_end: tick(first + count),
            range: None,
            relation_break: false,
            grid_start: false,
        }
    }

    /// Steps no chunk holds cut the stretch in two and are counted as lost, with the ticks around them.
    #[test]
    fn steps_no_chunk_holds_are_a_lost_stretch() {
        let chunks = [chunk(0, 10), chunk(10, 10), chunk(25, 5)];
        let mut out = Vec::new();
        assert_eq!(stretches(chunks.iter(), &mut out), (2, 1, 5), "unread, lost, steps lost");
        let found: Vec<_> = out.iter().map(|s| (s.kind, s.ordinals.clone(), s.ticks)).collect();
        assert_eq!(
            found,
            [
                (StretchKind::Unread, 0..20, (0, 190)),
                (StretchKind::Lost, 20..25, (190, 250)),
                (StretchKind::Unread, 25..30, (250, 290)),
            ],
            "in order"
        );
    }
}
