//! An [EventReads]' explain (`read/explain.rs`): what its reads stand on, reading nothing.

use std::ops::Range;
use std::sync::atomic::Ordering;

use eventfull_time::TickSpan;
use ww_tape::bitpack::GROUP;
use ww_tape::chunk::EndMode;

use super::{EventReads, FINE_SHIFT, Ram};
use crate::read::bytes::TrackBytes;
use crate::read::explain::{
    self, BlockFacts, ChunkCodec, ChunkGroup, ChunksExplain, Columns, EXPLAIN_COLUMNS_MAX, Holding, LevelBlocks, Rung,
};
use crate::read::paged_dir::ChunkDir;
use crate::read::pyramid::{Block, level_shift};
use crate::read::residency::column_spans;

impl EventReads<'_> {
    /// The chunks whose starts reach ticks `range` and what is wrong with them, at the resolution of `columns` columns
    /// of equal ticks ([ChunksExplain]): reads nothing, counts nothing, from the directory, the
    /// verdicts and what is held. A chunk is in the column its first start is in, one starting before the range in
    /// the first.
    pub fn explain(&self, range: TickSpan, columns: usize) -> ChunksExplain {
        let cols = self.columns(range, columns);
        let held = |r: Range<usize>| {
            let mut all = self.held_in(r.clone());
            if let Ram::Cache { held, .. } = &self.ram {
                held(r, &mut |i| all.push(i));
                all.sort_unstable();
                all.dedup();
            }
            all
        };
        let codec = |i: usize| {
            let p = self.peek_parsed(i)?;
            let head = p.head()?;
            Some(ChunkCodec {
                time_mode: head.time_mode,
                ends: head.end_mode != EndMode::Absent,
                lz4_bytes: p.lz4_bytes() as u64,
                held_bytes: p.held_bytes() as u64,
            })
        };
        let sums = |r: Range<usize>| self.sums.held_in(r).map(|i| (i, self.sums.peek(i).map_or(0, |k| k.bytes() as u64))).collect();
        let holding = Holding {
            all: matches!(self.ram, Ram::All),
            held: &held,
            codec: &codec,
            sums: &sums,
        };
        let mut out = explain::chunks(&self.dir, &cols, &holding);
        out.span = (i128::from(range.start().0), i128::from(range.end().0));
        out.levels = self.explain_levels(&cols, &out.groups);
        explain::count_memory(&mut out);
        let c = self.counters();
        let tree = (self.dir.nodes().pyramid().blocks_total() * size_of::<Block>()) as u64;
        out.track_held_bytes = c.sums_bytes as u64 + tree + self.cached_bytes();
        let o = &self.open;
        if let (Some(a), Some(b)) = (o.starts.first(), o.starts.last())
            && *a < range.end().0
            && *b >= range.start().0
        {
            out.open = Some((o.len() as u64, *a, *b));
        }
        out
    }

    /// What its track takes ([TrackBytes]): the chunks its cache keeps of the track, its open items, the pieces when
    /// they are in memory, the only copy; the item tree and the sums these reads keep; the chunk blocks in the file.
    /// Its summary blocks and a stream file's other blocks are the chain's ([RunReader::track_bytes](crate::RunReader::track_bytes)).
    /// O(log): counters, no look at the chunks. Reads with neither cache nor pieces in memory count no chunk they hold.
    pub fn bytes(&self) -> TrackBytes {
        let blocks = self.dir.bytes_before(self.dir.len());
        let memory = match &self.ram {
            Ram::All => true,
            Ram::Own => false,
            Ram::Cache { memory, .. } => *memory,
        };
        // a group of the directory that doesn't open counts as holding nothing
        let first_key = || self.dir.locate(0).ok().flatten().and_then(|c| c.key());
        let cache = match (&self.kept, &self.ram) {
            (Some(k), _) => Some((k, first_key())),
            (None, Ram::Cache { cache, .. }) => Some((cache, None)),
            (None, Ram::Own | Ram::All) => None,
        };
        // the cache counts a track's chunks per run: these reads' run is that of their first chunk, none without one
        let cached = cache.and_then(|(c, key)| key.map(|k| c.track_bytes(k.0, self.track))).unwrap_or(0);
        let tree = (self.dir.nodes().pyramid().blocks_total() * size_of::<Block>()) as u64;
        TrackBytes {
            data_ram: if memory { blocks } else { 0 } + cached + self.open.held_bytes(),
            summaries_ram: tree + self.sums_bytes.load(Ordering::Relaxed) as u64,
            disk: (!memory).then_some(blocks),
        }
    }

    /// Bytes of the chunks a cache or pieces in memory hold: a chunk the reads' cache keeps parsed counts as it is held,
    /// another its block's bytes. One look per chunk.
    fn cached_bytes(&self) -> u64 {
        let all = 0..self.dir.len();
        let bytes = |i: usize| match self.peek_parsed(i) {
            Some(p) => p.held_bytes() as u64,
            None => ChunkDir::entry(&self.dir, i).map_or(0, |e| e.at.len),
        };
        match &self.ram {
            Ram::Own => self.held_in(all).into_iter().map(bytes).sum(),
            Ram::All => self.dir.bytes_before(all.end),
            Ram::Cache { held, .. } => {
                let mut n = 0;
                held(all, &mut |i| n += bytes(i));
                n
            }
        }
    }

    /// Where `columns` columns of equal ticks over `range` start: in chunks, by their first starts, and in ordinals.
    fn columns(&self, range: TickSpan, columns: usize) -> Columns {
        let n = columns.clamp(1, EXPLAIN_COLUMNS_MAX);
        // a group of the directory that doesn't open counts as holding nothing
        let a = self.dir.reaching_start(range.start().0).unwrap_or(0);
        let b = self.dir.starting_from(range.end().0).unwrap_or(0).max(a);
        let tick = |t: i128| i64::try_from(t).unwrap_or(if t < 0 { i64::MIN } else { i64::MAX });
        let span = i128::from(range.start().0)..i128::from(range.end().0);
        let mut chunks = Vec::with_capacity(n + 1);
        chunks.push(a);
        chunks.extend(
            column_spans(span, n)
                .skip(1)
                .map(|s| self.dir.starting_from(tick(s.start)).unwrap_or(a).clamp(a, b)),
        );
        chunks.push(b);
        let end = b.checked_sub(1).and_then(|i| ChunkDir::entry(&self.dir, i)).map_or(0, |e| e.end_item());
        let ordinals = chunks
            .iter()
            .map(|i| {
                if *i < b {
                    ChunkDir::entry(&self.dir, *i).map_or(end, |e| e.first_item)
                } else {
                    end
                }
            })
            .collect();
        Columns { chunks, ordinals }
    }

    /// The summary levels over the chunks of `cols` for an explain, `groups` its chunk groups: the sums of 16 and of
    /// 128 items, an entry per group with how many of its chunks have them in memory (parsed, or kept apart from the
    /// body), and the item tree's blocks over the chunks' ordinals, made from the directory, all in memory. Reads
    /// nothing, makes no sums.
    fn explain_levels(&self, cols: &Columns, groups: &[ChunkGroup]) -> Vec<LevelBlocks> {
        let mut out = Vec::new();
        for (rung, shift) in [(Rung::Sums16, FINE_SHIFT), (Rung::Sums128, GROUP.ilog2())] {
            let blocks = groups.iter().map(|g| self.sums_of(rung, shift, cols, g)).collect();
            out.extend(LevelBlocks::of(rung, blocks));
        }
        let all = cols.ordinals(0).start..cols.ordinals(cols.len().saturating_sub(1)).end;
        let tree = self.dir.nodes().pyramid();
        for j in 0..tree.levels() {
            let rung = Rung::Tree(u8::try_from(j).expect("at most 64 levels: a level's shift is below 64"));
            let shift = level_shift(j);
            // a block reaching in from before the range counts in the first column
            let from = |c: usize| match c {
                0 => (all.start >> shift) << shift,
                _ => cols.ordinals(c).start,
            };
            let total = tree.count_in(j, &(from(0)..all.end)).map_or(0, |b| b.count);
            let blocks = if total <= cols.len() {
                tree.blocks_in(j, &(from(0)..all.end))
                    .map(|(at, b)| tree_block(cols.of(at), at, b, b, shift, 1))
                    .collect()
            } else {
                (0..cols.len())
                    .filter_map(|c| {
                        let b = tree.count_in(j, &(from(c)..cols.ordinals(c).end))?;
                        Some(tree_block(c, b.first.0, b.first.1, b.last.1, shift, b.count))
                    })
                    .collect()
            };
            out.extend(LevelBlocks::of(rung, blocks));
        }
        out
    }

    /// The sums of `rung` of group `g`'s chunks as one entry: how many of them have them in memory, their bytes.
    fn sums_of(&self, rung: Rung, shift: u32, cols: &Columns, g: &ChunkGroup) -> BlockFacts {
        let c = g.column;
        let chunks = cols.chunks.get(c).copied().unwrap_or(0)..cols.chunks.get(c + 1).copied().unwrap_or(0);
        let mut held: Vec<(usize, u64)> = self
            .held_in(chunks.clone())
            .into_iter()
            .filter_map(|i| Some((i, self.peek_parsed(i)?.block_sums_made()?.bytes_of(shift) as u64)))
            .collect();
        if rung == Rung::Sums128 {
            held.extend(self.sums.held_in(chunks).map(|i| (i, self.sums.peek(i).map_or(0, |k| k.bytes() as u64))));
            held.sort_unstable();
            held.dedup_by(|b, a| {
                let same = a.0 == b.0;
                if same {
                    a.1 += b.1;
                }
                same
            });
        }
        BlockFacts {
            column: c,
            ordinals: g.ordinals,
            ticks: Some(g.ticks),
            joined: g.chunks,
            held: held.len(),
            held_bytes: held.iter().map(|h| h.1).sum(),
            stored: None,
            stamp: 0,
        }
    }
}

/// `count` item tree blocks of `1 << shift` items from `first` (at ordinal `at`) to `last`, starting in column
/// `column`: all in memory.
fn tree_block(column: usize, at: u64, first: &Block, last: &Block, shift: u32, count: usize) -> BlockFacts {
    let held_bytes = (count * size_of::<Block>()) as u64;
    BlockFacts {
        column,
        ordinals: (at, (last.k << shift).saturating_add(1 << shift)),
        ticks: Some((first.summary.first_tick, last.summary.last_tick)),
        joined: count,
        held: count,
        held_bytes,
        stored: None,
        stamp: 0,
    }
}
