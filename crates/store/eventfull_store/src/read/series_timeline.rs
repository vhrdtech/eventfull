//! A series track's timeline built from its pieces' stretch lists, and from the chunks of pieces without one (TL-98).
//!
//! A closed piece's final index states each series track's stretches: its runs of samples on one grid
//! ([ww_tape::StretchRow]). A paged piece's stretches go into the timeline whole, no index entry or chunk head read, so
//! the first timeline of a track costs its pieces times its grids. A piece that states none, or whose stretches the
//! timeline refuses, gives its chunks one at a time, as do the chunks held by an open: those of a piece a scan read,
//! the piece being written and those a salvage walks. Such a chunk goes on from the grid of the one before it by its
//! index entry ([GridFollow]), a head read only where the entry doesn't say the grid.
//!
//! A closed run's describe item may state a track's whole timeline ([Described::stated_end], CORE-251): a first read
//! takes it where every index entry of the track agrees with it, and reads no chunk head then.
//!
//! Stretches taken whole are no check of the chunks they hold: the one check holds each chunk's parsed head to the grid
//! the timeline took it on ([ChainReader::taken_grid]), and fails the chunk where they differ.
//!
//! [Described::stated_end]: crate::describe::Described::stated_end

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_tape::{ChunkHead, GridFollow, ItemNum, SeriesGrid, SeriesTimeline, StretchRow};

use super::{ChainReader, ChunkParsed, ChunkRef, Damage};
use crate::error::StoreError;
use crate::sources::PieceSources;

/// A series track's timeline as a reader built it so far, see [ChainReader::series_timeline]: of its first samples, as
/// far as a read needed.
#[derive(Debug, Clone)]
pub(super) struct SeriesRead {
    pub timeline: SeriesTimeline,
    /// The chunks whose head doesn't read or that the timeline refused, in order found
    pub damage: Vec<Damage>,
    /// The same chunks by (source, offset)
    pub refused: BTreeSet<(usize, u64)>,
    /// The chunks held by the open whose first item is below it were taken
    pub held_to: u64,
    /// The paged pieces taken whole, by their number in the reader ([ChunkRef::piece]): no chunk of theirs is taken
    /// again
    pub pieces: BTreeSet<usize>,
    /// The open frames were taken after every chunk
    pub open: bool,
    /// The timeline before the open frames were taken: what it goes back to when they are let go
    sealed: Option<SeriesTimeline>,
    /// The grid followed through the entries of the last chunk's piece, and that piece
    follow: Option<(usize, GridFollow)>,
    /// Taken as the run's describe item states it ([ChainReader::stated_read]), no chunk head read
    pub stated: bool,
}

impl SeriesRead {
    /// About how many bytes the stretches take.
    pub(super) fn held_bytes(&self) -> usize {
        let of = |t: &SeriesTimeline| size_of_val(t.stretches());
        of(&self.timeline) + self.sealed.as_ref().map_or(0, of) + crate::held_bytes::of_list(&self.damage)
    }

    /// A timeline of nothing yet, of `period` ticks per sample.
    fn new(period: ww_tape::Ratio64) -> Self {
        Self {
            timeline: SeriesTimeline::new(period),
            damage: Vec::new(),
            refused: BTreeSet::new(),
            held_to: 0,
            pieces: BTreeSet::new(),
            open: false,
            sealed: None,
            follow: None,
            stated: false,
        }
    }

    /// Whether it holds more than `other`: each read of a track builds on in the same order, so the one that took
    /// more chunks, pieces or the open frames is the one further on.
    fn further_than(&self, other: &Self) -> bool {
        (self.held_to, self.pieces.len(), self.open) > (other.held_to, other.pieces.len(), other.open)
    }
}

/// Lift the open frames off `read`, the timeline kept as the chunks left it; one shared with a read in flight is
/// copied first.
pub(super) fn lift_open(read: &mut Arc<SeriesRead>) {
    if !read.open {
        return;
    }
    let r = Arc::make_mut(read);
    r.open = false;
    if let Some(sealed) = r.sealed.take() {
        r.timeline = sealed;
    }
}

/// The ticks from `first` to `last`, both held; None where they are not in order.
fn ticks_of(first: i64, last: i64) -> Option<TickSpan> {
    TickSpan::new(Tick(first), Tick(last.saturating_add(1)))
}

/// Push `rows`, stretches of a piece in sample order, into `timeline`: all of them, or none when the timeline refuses
/// one or a row's ticks are not those its grid gives its first and last sample.
fn push_stretches(timeline: &mut SeriesTimeline, rows: &[StretchRow]) -> bool {
    let period = timeline.period();
    let mut t = timeline.clone();
    for r in rows {
        let (first, end) = (r.first_item.get(), r.end_item.get());
        let Some(last) = end.checked_sub(1).filter(|l| *l >= first) else {
            return false;
        };
        if r.grid.tick(period, r.first_item) != Some(r.first_tick) || r.grid.tick(period, ItemNum::new(last)) != Some(r.last_tick) {
            return false;
        }
        let mut at = first;
        while at < end {
            let count = u32::try_from(end - at).unwrap_or(u32::MAX);
            if t.push(ItemNum::new(at), count, r.grid).is_err() {
                return false;
            }
            at += u64::from(count);
        }
    }
    *timeline = t;
    true
}

impl<P: PieceSources> ChainReader<P> {
    /// The ticks the samples of series track `track` take, by its index entries, where its timeline is yet to read chunk
    /// heads: all its chunks lie in closed pieces, one of which states no stretches. None elsewhere, as the timeline
    /// then costs no more. A chunk whose head turns out not to read counts by its entry.
    pub(crate) fn series_ticks_before_heads(&self, track: TrackId) -> Result<Option<TickSpan>, StoreError> {
        let held = self.chunks.get(&track.0).is_some_and(|c| c.last().is_some()) || self.open.contains_key(&track);
        let Some(list) = self.paged.get(&track.0).filter(|_| !held) else {
            return Ok(None);
        };
        let is_built = self.timelines.held("no panic holds the timelines").contains_key(&track);
        if is_built || list.pieces().iter().all(|p| p.stretches.is_some()) {
            return Ok(None);
        }
        self.series_ticks_by_entries(track)
    }

    /// The ticks from the first to the last sample of series track `track`, no chunk head read: by the stretches of the
    /// closed pieces that state them, by the index entries of the other chunks, one whose head doesn't read among them.
    /// None without a chunk.
    pub(crate) fn series_ticks_by_entries(&self, track: TrackId) -> Result<Option<TickSpan>, StoreError> {
        let mut ends: Option<(ChunkRef, ChunkRef)> = None;
        let mut take = |c: ChunkRef| {
            let (first, last) = ends.get_or_insert((c, c));
            if c.first_item < first.first_item {
                *first = c;
            }
            if c.end_item() > last.end_item() {
                *last = c;
            }
        };
        if let Some(held) = self.chunks.get(&track.0) {
            // in order of their items
            held.first().into_iter().chain(held.last()).for_each(|c| take(*c));
        }
        let mut stated: Option<TickSpan> = None;
        if let Some(list) = self.paged.get(&track.0) {
            for (n, p) in list.pieces().iter().enumerate() {
                if let Some(rows) = p.stretches.as_deref() {
                    let span = rows.first().zip(rows.last()).and_then(|(a, b)| ticks_of(a.first_tick, b.last_tick));
                    stated = stated.into_iter().chain(span).reduce(TickSpan::hull);
                } else {
                    self.piece_chunks(track.0, list, n)?.into_iter().for_each(&mut take);
                }
            }
        }
        let listed = ends.and_then(|(a, b)| ticks_of(a.first_tick, b.last_tick));
        Ok(stated.into_iter().chain(listed).reduce(TickSpan::hull))
    }

    /// The timeline of series track `track` up to sample `end`: of every chunk starting before it, and of the paged
    /// pieces whose first chunk does. A chunk's grid is judged against the chunks before it, back to the track's first,
    /// so a read of a range takes the stretches of the pieces before the range's end, and the entries and heads of the
    /// chunks without one, never a body outside it. The reader keeps what it built and goes on from there.
    pub(super) fn series_read_to(&self, track: TrackId, end: u64) -> Result<Arc<SeriesRead>, StoreError> {
        let lock = || self.timelines.held("no panic holds the timelines");
        let held = self.chunks.get(&track.0);
        let list = self.paged.get(&track.0);
        // the open frames follow every chunk: a read reaching them takes them after the last
        let open = self.open.get(&track).filter(|o| end > o.samples().start);
        let had = lock().get(&track).cloned();
        let (held_from, taken) = had.as_ref().map_or((0, None), |r| (r.held_to, Some(&r.pieces)));
        let held_new = held.map_or(0..0, |h| h.partition_point(|c| c.first_item < held_from)..h.partition_point(|c| c.first_item < end));
        // paged pieces in order of their first chunk
        let mut pieces: Vec<(u64, usize)> = list
            .map(|l| l.pieces())
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, p)| taken.is_none_or(|t| !t.contains(&p.piece)))
            .filter_map(|(n, p)| Some((p.least_first().filter(|f| *f < end)?, n)))
            .collect();
        pieces.sort_unstable();
        if let Some(read) = had.as_ref().filter(|r| held_new.is_empty() && pieces.is_empty() && (r.open || open.is_none())) {
            return Ok(Arc::clone(read));
        }
        // built on without the lock: two threads may build at once, the one built furthest kept
        let mut read = if let Some(r) = had {
            (*r).clone()
        } else {
            let sealed = held.is_none_or(|h| h.last().is_none()) && !self.open.contains_key(&track);
            let stated = list.filter(|_| sealed).map_or(Ok(None), |l| self.stated_read(track, l))?;
            if let Some(read) = stated {
                let read = Arc::new(read);
                return Ok(Arc::clone(lock().entry(track).or_insert(read)));
            }
            SeriesRead::new(self.series_def(track)?.2)
        };
        let mut buf = Vec::new();
        let mut pieces = pieces.into_iter().peekable();
        let chunks = held.map(|h| h.iter_in(held_new.clone())).into_iter().flatten();
        for c in chunks.map(Some).chain([None]) {
            // the pieces starting before the chunk go first, as their chunks would by first item
            while let Some((_, n)) = pieces.next_if(|(first, _)| c.is_none_or(|c| *first <= c.first_item)) {
                let l = list.expect("pieces are those of the list");
                self.take_piece(track, l, n, &mut read, &mut buf)?;
            }
            let Some(c) = c else { break };
            read.held_to = read.held_to.max(c.first_item.saturating_add(1));
            if !read.pieces.contains(&c.piece) {
                self.take_chunk(track, c, &mut read, &mut buf)?;
            }
        }
        if let Some(o) = open.filter(|_| !read.open) {
            let (number, _, period) = self.series_def(track)?;
            // frames the timeline refuses (a grid too close after the last chunk) stay out, as a refused chunk does
            if let Some(h) = o.head(track.0, number, period) {
                let sealed = read.timeline.clone();
                read.open = read.timeline.push_chunk(&h).is_ok();
                read.sealed = read.open.then_some(sealed);
                self.work.series_taken(1);
            }
        }
        let read = Arc::new(read);
        let mut held = lock();
        let kept = held.entry(track).or_insert_with(|| Arc::clone(&read));
        if read.further_than(kept) {
            *kept = Arc::clone(&read);
        }
        Ok(Arc::clone(kept))
    }

    /// The whole timeline of series track `track`, whose chunks are all in the closed pieces of `list`, as the run's
    /// describe item states it in the shared chain: no chunk head read. None where it states none, for a salvaging
    /// read, and where the track's index entries don't agree: they are its samples from the first stated to the last
    /// with none twice or left out, each chunk within one stretch and on its grid by its first and last tick. So an
    /// entry older than the track (trimmed, written on) is not taken.
    /// What no entry tells, a stretch's scale, the one check holds each chunk's head to ([Self::taken_grid]).
    fn stated_read(&self, track: TrackId, list: &super::chunk_list::ChunkList) -> Result<Option<SeriesRead>, StoreError> {
        if self.mode == super::ReadMode::Salvage || self.unstated.load(Ordering::Acquire) {
            return Ok(None);
        }
        let Some(end) = self.described().stated_end(track, eventfull_core::ChainRef::Shared) else {
            return Ok(None);
        };
        let period = self.series_def(track)?.2;
        let mut read = SeriesRead::new(period);
        let mut chunks = Vec::new();
        for (n, p) in list.pieces().iter().enumerate() {
            read.pieces.insert(p.piece);
            chunks.extend(self.piece_chunks(track.0, list, n)?);
        }
        chunks.sort_unstable_by_key(|c| c.first_item);
        // before the timeline is made, which takes longer the more samples the entry states
        let mut at = end.first_item;
        for c in &chunks {
            if c.first_item != at {
                return Ok(None);
            }
            at = c.end_item();
        }
        if chunks.is_empty() || at != end.end_item {
            return Ok(None);
        }
        let Some(timeline) = crate::run_ends::stated_timeline(end, period) else {
            return Ok(None);
        };
        let stretches = timeline.stretches();
        for c in &chunks {
            let Some(s) = stretches.get(stretches.partition_point(|s| s.end_item.get() <= c.first_item)) else {
                return Ok(None);
            };
            let on_grid = u32::try_from(c.count)
                .is_ok_and(|n| s.grid.chunk_ticks(period, ItemNum::new(c.first_item), n) == Ok((c.first_tick, c.last_tick)));
            if c.end_item() > s.end_item.get() || !on_grid {
                return Ok(None);
            }
        }
        self.work.series_taken(1);
        read.timeline = timeline;
        read.stated = true;
        Ok(Some(read))
    }

    /// Let go of the timeline of series track `track` taken as stated, a chunk's head having said another grid than
    /// it: built from the chunks instead, as without a stated end. The reader takes no stated end from then on.
    pub(super) fn unstate(&self, track: TrackId) -> Result<(), StoreError> {
        self.unstated.store(true, Ordering::Release);
        {
            let mut held = self.timelines.held("no panic holds the timelines");
            if held.get(&track).is_some_and(|r| r.stated) {
                held.remove(&track);
            }
        }
        self.series_read_to(track, u64::MAX).map(drop)
    }

    /// Take paged piece `n` of `list`, of series track `track`, into `read` whole: by its stretches, else chunk by
    /// chunk.
    fn take_piece(
        &self,
        track: TrackId,
        list: &super::chunk_list::ChunkList,
        n: usize,
        read: &mut SeriesRead,
        buf: &mut Vec<u8>,
    ) -> Result<(), StoreError> {
        let pp = list.pieces().get(n).expect("n names a paged piece of the list");
        read.pieces.insert(pp.piece);
        self.work.series_taken(1);
        if pp.stretches.as_deref().is_some_and(|rows| push_stretches(&mut read.timeline, rows)) {
            return Ok(());
        }
        for c in &self.piece_chunks(track.0, list, n)? {
            self.take_chunk(track, c, read, buf)?;
        }
        Ok(())
    }

    /// Take chunk `c` of series track `track` into `read`: on the grid its entry goes on with, else its head says; a
    /// chunk whose head doesn't read or that the timeline refuses is damage beside it.
    fn take_chunk(&self, track: TrackId, c: &ChunkRef, read: &mut SeriesRead, buf: &mut Vec<u8>) -> Result<(), StoreError> {
        self.work.series_taken(1);
        let period = read.timeline.period();
        let span = c.span();
        // the grid is followed within a piece: the first chunk of each has its head read
        let follow = match &mut read.follow {
            Some((piece, f)) if *piece == c.piece => f,
            other => &mut other.insert((c.piece, GridFollow::new())).1,
        };
        let went_on = follow
            .goes_on(period, &span)
            .filter(|(grid, count)| read.timeline.push(ItemNum::new(c.first_item), *count, *grid).is_ok());
        if let Some((grid, _)) = went_on {
            follow.took(grid, &span);
            return Ok(());
        }
        let head: Option<ChunkHead> = match self.chunk_head(c, buf)? {
            Ok(h) => Some(h),
            // bytes that read and are no chunk head: the one check reads the chunk, from its backing again before it
            // records anything, so a failure that passes leaves no verdict and the head read then counts
            Err(_) => match self.parsed_chunk(track, c)? {
                ChunkParsed::Read(chunk) => chunk.head(),
                ChunkParsed::Skip | ChunkParsed::Stop(_) => None,
            },
        };
        let refused = match head {
            Some(h) => {
                let taken = SeriesGrid::of_chunk(&h, period)
                    .ok()
                    .filter(|grid| read.timeline.push(h.first_item, h.count, *grid).is_ok());
                if let Some(grid) = taken {
                    follow.took(grid, &span);
                }
                // the one check reads the chunk from its backing first: a refusal of the head there, not of one read in
                // flight, fails the chunk for every reader, so every series read gives it from then on
                if taken.is_none()
                    && let ChunkParsed::Read(chunk) = self.parsed_chunk(track, c)?
                    && chunk.head() == Some(h)
                {
                    self.chunk_failed(track, c)?;
                }
                taken.is_none()
            }
            None => true,
        };
        if refused {
            follow.lost();
            let d = self.chunk_damage(c);
            read.damage.push(d);
            read.refused.insert((d.source, d.offset));
        }
        Ok(())
    }
}
