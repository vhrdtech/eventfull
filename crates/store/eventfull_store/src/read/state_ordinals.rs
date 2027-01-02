//! A state track's items numbered from the put counts of its index page rows (TL-194).
//!
//! Each row of a page of a state track's puts counts the puts that are not a copy of the put before them, and says
//! whether the page's first put is one ([ww_tape::index::PagePuts]). The items [ChainReader::event_reads] and
//! [ChainReader::items] give drop a put equal to the one before it, so the rows number them without a page read. The
//! pages fall in clusters, every start of one at most every start of those after it: a read reads the pages of the
//! clusters it reaches, and checks their puts against the rows' counts.
//!
//! The rows number the items only where every put of the chain is known: no put lost, by the indexes or a read, no
//! part of the chain unknown, every page of the track's puts in one list whose rows count them. Elsewhere, and from
//! the first cluster whose puts disagree with its rows' counts on, the items are ordered from all the track's puts
//! ([ChainReader::state_part]). A page of puts that doesn't read, or puts that disagree with their rows, are
//! [StoreError::Damaged] for the reads that reach them.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_time::TickSpan;
use ww_tape::ItemHash;

use super::chunk_list::page_bytes_damage;
use super::events::{self, Clustered, LoadStarts};
use super::state_puts::{PagedPuts, Put, PutList, Puts, put_of};
use super::{Access, ChainReader, Damage, Directory, EventDir, EventItem, EventReads, OpenItems, state_number};
use crate::error::StoreError;
use crate::held_bytes::of_list;
use crate::sources::PieceSources;

/// Where a segment's puts are.
#[derive(Debug, Clone)]
enum SegmentAt {
    /// Page `page` of paged piece `piece` among the track's
    Page { piece: usize, page: usize },
    /// Puts `from..to` of the track's puts listed, all of one piece
    Listed(Range<usize>),
}

/// A run of a state track's puts in chain order: a page, or a piece's puts listed.
#[derive(Debug, Clone)]
struct Segment {
    at: SegmentAt,
    /// Its puts that are not a copy of the put before them in the chain
    count: u64,
    /// Its first put is a copy of the put before it in the chain
    first_dropped: bool,
    /// The first and the last tick of its puts
    ticks: (i64, i64),
}

impl Segment {
    /// Take the puts of `listed` of its piece after its own into a segment of puts listed; the number taken.
    fn grow(&mut self, listed: &PutList) -> u64 {
        let SegmentAt::Listed(r) = &mut self.at else { return 0 };
        let last = r.end.checked_sub(1).and_then(|k| listed.get(k)).expect("a segment holds a put");
        let (piece, mut prev) = (last.piece, (last.tick, last.hash));
        let mut taken = 0;
        for p in listed.iter_from(r.end).take_while(|p| p.piece == piece) {
            self.count += u64::from(prev != (p.tick, p.hash));
            self.ticks = (self.ticks.0.min(p.tick), self.ticks.1.max(p.tick));
            prev = (p.tick, p.hash);
            taken += 1;
        }
        r.end += taken;
        taken as u64
    }
}

/// The put before the next segment, as the rows and the puts listed tell it.
enum Before {
    /// No put
    Nothing,
    /// A put listed
    Put(i64, ItemHash),
    /// The last put of page `page` of paged piece `piece`
    PageEnd(usize, usize),
}

impl Before {
    /// The put before the segment after `s`, of `listed`.
    fn after(s: &Segment, listed: &PutList) -> Self {
        match &s.at {
            SegmentAt::Page { piece, page } => Self::PageEnd(*piece, *page),
            SegmentAt::Listed(r) => {
                let last = r.end.checked_sub(1).and_then(|k| listed.get(k)).expect("a segment holds a put");
                Self::Put(last.tick, last.hash)
            }
        }
    }
}

/// A state track's items in clusters of segments, numbered by the segments' counts. A refresh that adds puts after
/// the last extends them: the clusters whose segments the puts added may join are made again, the others kept.
#[derive(Debug, Clone)]
pub(crate) struct StateClusters {
    number: u32,
    /// Each cluster's id: the clusters read are kept by it, a cluster made again takes a new one
    ids: Vec<u64>,
    pieces: Vec<Arc<PagedPuts>>,
    listed: PutList,
    segments: Vec<Segment>,
    /// Each cluster's segments
    clusters: Vec<Range<usize>>,
    /// Each cluster's first ordinal, then the number of items
    bases: Vec<u64>,
    /// Each cluster's first and last tick
    ticks: Vec<(i64, i64)>,
    /// The first and the last start of the items
    extent: Option<(i64, i64)>,
}

impl StateClusters {
    /// About how many bytes its lists take; the puts and pages are the chain's.
    pub(crate) fn held_bytes(&self) -> usize {
        let clusters = of_list(&self.ids) + of_list(&self.clusters) + of_list(&self.bases) + of_list(&self.ticks);
        clusters + of_list(&self.pieces) + of_list(&self.segments)
    }

    /// No clusters, of state track `number`.
    fn empty(number: u32) -> Self {
        Self {
            number,
            ids: Vec::new(),
            pieces: Vec::new(),
            listed: PutList::default(),
            segments: Vec::new(),
            clusters: Vec::new(),
            bases: vec![0],
            ticks: Vec::new(),
            extent: None,
        }
    }

    /// The cluster holding item `ordinal`, and its first ordinal; None past the last.
    fn holding(&self, ordinal: u64) -> Option<(usize, u64)> {
        if ordinal >= *self.bases.last()? {
            return None;
        }
        let c = self.bases.partition_point(|b| *b <= ordinal) - 1;
        Some((c, *self.bases.get(c)?))
    }

    fn counts(&self) -> Vec<u64> {
        self.bases.iter().zip(self.bases.iter().skip(1)).map(|(a, b)| b - a).collect()
    }

    /// The damage a disagreement of cluster `c`'s puts with its rows names: its first page, the piece of none.
    fn damage<P: PieceSources>(&self, chain: &ChainReader<P>, c: usize) -> Damage {
        let segments = self.clusters.get(c).and_then(|r| self.segments.get(r.clone())).unwrap_or_default();
        let first_page = segments.iter().find_map(|s| match s.at {
            SegmentAt::Page { piece, page } => Some((piece, page)),
            SegmentAt::Listed(_) => None,
        });
        let at = first_page.and_then(|(piece, page)| {
            let pp = self.pieces.get(piece)?;
            Some(page_bytes_damage(pp.source, chain.piece_info(pp.piece)?, pp.pages.get(page)?))
        });
        at.unwrap_or_else(|| Damage::new(0, 0, 0))
    }
}

/// The clusters of `segments` from `from` on, after clusters whose last tick is `reach` and whose boundary before
/// `from` holds whatever follows ([clusters_of]): their segments' ranges, each one's first tick and the last tick of
/// it and those before it.
fn clusters_on(segments: &[Segment], from: usize, reach: i64) -> (Vec<Range<usize>>, Vec<(i64, i64)>) {
    let (clusters, ticks) = clusters_of(segments.get(from..).unwrap_or_default());
    let clusters = clusters.into_iter().map(|r| r.start + from..r.end + from).collect();
    (clusters, ticks.into_iter().map(|(first, last)| (first, last.max(reach))).collect())
}

/// A cluster's items read: their starts and their puts, in order of start, then write order.
#[derive(Debug)]
pub(crate) struct ClusterItems {
    starts: Arc<[i64]>,
    puts: Vec<Put>,
}

/// Split segments into clusters: before each segment whose first tick is at least every last tick before it and at
/// most every first tick after it. The segments' ranges, each cluster's first and last tick.
fn clusters_of(segments: &[Segment]) -> (Vec<Range<usize>>, Vec<(i64, i64)>) {
    let mut after = vec![i64::MAX; segments.len() + 1];
    for (i, s) in segments.iter().enumerate().rev() {
        let next = *after.get(i + 1).expect("one past each segment");
        *after.get_mut(i).expect("a slot per segment") = s.ticks.0.min(next);
    }
    let (mut clusters, mut ticks) = (Vec::new(), Vec::new());
    let (mut from, mut reach, mut first) = (0, i64::MIN, i64::MAX);
    for (i, s) in segments.iter().enumerate() {
        if i > from && reach <= *after.get(i).expect("a slot per segment") {
            clusters.push(from..i);
            ticks.push((first, reach));
            (from, first) = (i, i64::MAX);
        }
        reach = reach.max(s.ticks.1);
        first = first.min(s.ticks.0);
    }
    if from < segments.len() {
        clusters.push(from..segments.len());
        ticks.push((first, reach));
    }
    (clusters, ticks)
}

impl<P: PieceSources> ChainReader<P> {
    /// State track `number`'s items in clusters numbered by its rows' put counts, made on first ask and extended by
    /// the puts added after them; None where the rows don't number them: the whole order of its puts does.
    ///
    /// # Errors
    ///
    /// A source failed.
    fn state_clusters(&self, number: u32) -> Result<Option<Arc<StateClusters>>, StoreError> {
        if self.unknown() || self.lost_found() > 0 {
            return Ok(None);
        }
        let pieces = self.puts.pages_of(number);
        let listed = self.puts.of(number);
        let kept = {
            let reads = self.state_reads();
            if reads.whole.contains(&number) {
                return Ok(None);
            }
            reads.clusters.get(&number).cloned()
        };
        if let Some(c) = &kept
            && (c.pieces.len(), c.listed.len()) == (pieces.len(), listed.len())
        {
            return Ok(Some(Arc::clone(c)));
        }
        let Some(key) = pieces.first().and_then(|p| p.pages.first()).map(|p| p.key) else {
            return Ok(None);
        };
        // what the kept clusters were made of passed already
        let (old_pieces, old_listed) = kept.as_ref().map_or((0, 0), |c| (c.pieces.len(), c.listed.len()));
        let new_pages = pieces.get(old_pieces..).unwrap_or_default().iter().flat_map(|p| &p.pages);
        let one_list = new_pages.clone().all(|p| p.key == key && p.row.puts.is_some());
        if !one_list || listed.iter_from(old_listed).any(|p| matches!(p.at, super::state_puts::PutAt::Lost)) {
            return Ok(None);
        }
        let mut made = kept.map_or_else(|| StateClusters::empty(number), Arc::unwrap_or_clone);
        let Some(counted) = self.extend_clusters(&mut made, pieces, listed)? else {
            return Ok(None);
        };
        self.work.state_ordered(counted);
        let made = Arc::new(made);
        self.state_reads().clusters.insert(number, Arc::clone(&made));
        Ok(Some(made))
    }

    /// Extend `cl` by the puts of `pieces` and `listed` it was not made of: the last segment, of puts listed, grown by
    /// the puts of its piece listed after it, the segments after it made, the clusters they may join made again. The
    /// pages and the puts listed counted; None when a page doesn't read.
    fn extend_clusters(&self, cl: &mut StateClusters, pieces: &[Arc<PagedPuts>], listed: PutList) -> Result<Option<u64>, StoreError> {
        let grown = cl.segments.last_mut().map_or(0, |s| s.grow(&listed));
        // the first segment that changed: the last one when it grew
        let keep = cl.segments.len() - usize::from(grown > 0);
        let kept = &cl.segments;
        let piece = kept.iter().rev().find_map(|s| match s.at {
            SegmentAt::Page { piece, .. } => Some(piece + 1),
            SegmentAt::Listed(_) => None,
        });
        let rest = kept.iter().rev().find_map(|s| match &s.at {
            SegmentAt::Listed(r) => Some(r.end),
            SegmentAt::Page { .. } => None,
        });
        let before = kept.last().map_or(Before::Nothing, |s| Before::after(s, &listed));
        let from = (piece.unwrap_or(0), rest.unwrap_or(0));
        let Some(fresh) = self.segments(cl.number, (pieces, &listed), from, before)? else {
            return Ok(None);
        };
        let counted = grown + fresh.iter().map(|s| if let SegmentAt::Listed(r) = &s.at { r.len() as u64 } else { 1 }).sum::<u64>();
        cl.segments.extend(fresh);
        let changed = cl.segments.get(keep..).unwrap_or_default();
        let low = changed.iter().map(|s| s.ticks.0).min();
        for s in changed.iter().filter(|s| s.count > 0) {
            cl.extent = Some(cl.extent.map_or(s.ticks, |(a, b)| (a.min(s.ticks.0), b.max(s.ticks.1))));
        }
        // the cluster holding the first segment made, then those before it whose bound the new segments' ticks break
        let mut c = cl.clusters.partition_point(|r| r.end <= keep);
        while c > 0 && low.is_some_and(|low| cl.ticks.get(c - 1).expect("a span per cluster").1 > low) {
            c -= 1;
        }
        let at = cl.clusters.get(c).map_or(keep, |r| r.start);
        let reach = c.checked_sub(1).map_or(i64::MIN, |p| cl.ticks.get(p).expect("a span per cluster").1);
        let (clusters, ticks) = clusters_on(&cl.segments, at, reach);
        cl.clusters.truncate(c);
        cl.ticks.truncate(c);
        cl.bases.truncate(c + 1);
        cl.ids.truncate(c);
        let mut base = *cl.bases.last().expect("a base before each cluster");
        let mut reads = self.state_reads();
        for r in &clusters {
            base += cl.segments.get(r.clone()).expect("a cluster's segments").iter().map(|s| s.count).sum::<u64>();
            cl.bases.push(base);
            cl.ids.push(reads.next_cluster);
            reads.next_cluster += 1;
        }
        drop(reads);
        cl.clusters.extend(clusters);
        cl.ticks.extend(ticks);
        cl.pieces.extend(pieces.get(cl.pieces.len()..).unwrap_or_default().iter().cloned());
        cl.listed = listed;
        Ok(Some(counted))
    }

    /// The segments of state track `number`'s puts in chain order, `pieces` paged and `listed`, each counted: a row's
    /// count, and the puts listed against the put before them; from paged piece `from.0` and put listed `from.1` on,
    /// after `before`. Reads the last page before a piece listed, and the first page after one. None when such a page
    /// doesn't read.
    fn segments(
        &self,
        number: u32,
        (pieces, listed): (&[Arc<PagedPuts>], &PutList),
        from: (usize, usize),
        mut before: Before,
    ) -> Result<Option<Vec<Segment>>, StoreError> {
        let mut out = Vec::new();
        let mut rest = from.1;
        for (pi, pp) in pieces.iter().enumerate().skip(from.0) {
            while listed.get(rest).is_some_and(|p| p.piece < pp.piece) {
                let Some(s) = self.listed_segment(number, pieces, listed, &mut rest, &mut before)? else {
                    return Ok(None);
                };
                out.push(s);
            }
            for (k, page) in pp.pages.iter().enumerate() {
                let row = page.row.puts.expect("every row counts its puts: checked before");
                let fresh = u64::from(row.fresh);
                let (count, first_dropped) = match before {
                    Before::Nothing => (fresh + u64::from(row.first_copy), false),
                    Before::PageEnd(..) => (fresh, row.first_copy),
                    Before::Put(tick, hash) => {
                        let Some(first) = self.page_put(number, pp, k, false)? else {
                            return Ok(None);
                        };
                        let dropped = (first.tick, first.hash) == (tick, hash);
                        // a row that counts too few is found when the page is read
                        ((fresh + u64::from(!dropped)).saturating_sub(u64::from(!row.first_copy)), dropped)
                    }
                };
                let ticks = (page.row.first_tick, page.row.last_tick);
                out.push(Segment {
                    at: SegmentAt::Page { piece: pi, page: k },
                    count,
                    first_dropped,
                    ticks,
                });
                before = Before::PageEnd(pi, k);
            }
        }
        while rest < listed.len() {
            let Some(s) = self.listed_segment(number, pieces, listed, &mut rest, &mut before)? else {
                return Ok(None);
            };
            out.push(s);
        }
        Ok(Some(out))
    }

    /// The segment of the puts listed from `*rest` on of one piece, counted after `before`; both moved past it. None
    /// when the page before doesn't read.
    fn listed_segment(
        &self,
        number: u32,
        pieces: &[Arc<PagedPuts>],
        listed: &PutList,
        rest: &mut usize,
        before: &mut Before,
    ) -> Result<Option<Segment>, StoreError> {
        let from = *rest;
        let piece = listed.get(from).expect("rest names a put listed").piece;
        let to = from + listed.iter_from(from).take_while(|p| p.piece == piece).count();
        let mut prev = match *before {
            Before::Nothing => None,
            Before::Put(tick, hash) => Some((tick, hash)),
            Before::PageEnd(pi, k) => {
                let pp = pieces.get(pi).expect("a page names a paged piece");
                let Some(last) = self.page_put(number, pp, k, true)? else {
                    return Ok(None);
                };
                Some((last.tick, last.hash))
            }
        };
        let puts = || listed.iter_from(from).take(to - from);
        let first = listed.get(from).expect("a segment holds a put");
        let first_dropped = prev == Some((first.tick, first.hash));
        let mut count = 0;
        for p in puts() {
            count += u64::from(prev != Some((p.tick, p.hash)));
            prev = Some((p.tick, p.hash));
        }
        let ticks = puts().fold((i64::MAX, i64::MIN), |(a, b), p| (a.min(p.tick), b.max(p.tick)));
        *rest = to;
        *before = prev.map_or(Before::Nothing, |(t, h)| Before::Put(t, h));
        Ok(Some(Segment { at: SegmentAt::Listed(from..to), count, first_dropped, ticks }))
    }

    /// The first put of page `k` of `pp`, track `number`'s, or the last with `last`; None when the page doesn't read
    /// or holds none.
    fn page_put(&self, number: u32, pp: &PagedPuts, k: usize, last: bool) -> Result<Option<Put>, StoreError> {
        let src = self.sources.open(pp.source)?;
        let Some(entries) = self.puts_page(&src, number, (pp, k), true)? else {
            return Ok(None);
        };
        let mut puts = entries.iter().filter_map(|e| put_of(e, (pp.piece, pp.source, pp.start), false));
        let put = if last {
            puts.rfind(|(n, _)| *n == number)
        } else {
            puts.find(|(n, _)| *n == number)
        };
        Ok(put.map(|(_, p)| p))
    }

    /// The items of cluster `c` of `cl`, its pages read on first ask and kept.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged]: a page of puts doesn't read, or its puts disagree with the rows' counts; a source
    /// failed.
    fn cluster_items(&self, cl: &StateClusters, c: usize) -> Result<Arc<ClusterItems>, StoreError> {
        let key = (cl.number, *cl.ids.get(c).expect("c names a cluster"));
        if let Some(items) = self.state_reads().cluster_items.get(key) {
            return Ok(items);
        }
        let range = cl.clusters.get(c).expect("c names a cluster").clone();
        let mut puts = Vec::new();
        let mut prev: Option<(i64, ItemHash)> = None;
        let mut sorted = true;
        // the last place read of each paged piece: a piece's puts are ordered by their blocks' places, as the whole
        // order takes them
        let mut placed: Vec<(usize, u64)> = Vec::new();
        for s in cl.segments.get(range).expect("a cluster's segments") {
            let read = match &s.at {
                SegmentAt::Listed(r) => cl.listed.iter_from(r.start).take(r.len()).cloned().collect(),
                SegmentAt::Page { piece, page } => {
                    let pp = cl.pieces.get(*piece).expect("a segment's paged piece");
                    let src = self.sources.open(pp.source)?;
                    let Some(entries) = self.puts_page(&src, cl.number, (pp, *page), false)? else {
                        let info = self.piece_info(pp.piece).expect("a paged piece is a piece of this reader");
                        let p = pp.pages.get(*page).expect("a segment's page");
                        return Err(StoreError::Damaged(page_bytes_damage(pp.source, info, p)));
                    };
                    let all = entries.iter().filter_map(|e| put_of(e, (pp.piece, pp.source, pp.start), false));
                    let read: Vec<Put> = all.filter(|(n, _)| *n == cl.number).map(|(_, p)| p).collect();
                    let after = placed.iter().find(|(p, _)| *p == *piece).map(|(_, o)| *o);
                    let offsets = after.into_iter().chain(read.iter().map(Put::offset));
                    sorted &= offsets.clone().is_sorted();
                    if let Some(last) = offsets.last() {
                        placed.retain(|(p, _)| *p != *piece);
                        placed.push((*piece, last));
                    }
                    read
                }
            };
            for (j, p) in read.into_iter().enumerate() {
                let key = (p.tick, p.hash);
                let copy = prev.map_or(j == 0 && s.first_dropped, |k| k == key);
                prev = Some(key);
                if !copy {
                    puts.push(p);
                }
            }
        }
        let want = cl.bases.get(c + 1).zip(cl.bases.get(c)).map(|(b, a)| b - a);
        if !sorted || want != Some(puts.len() as u64) {
            let mut reads = self.state_reads();
            reads.whole.insert(cl.number);
            reads.clusters.remove(&cl.number);
            drop(reads);
            return Err(StoreError::Damaged(cl.damage(self, c)));
        }
        puts.sort_by_key(|p| p.tick);
        let starts: Arc<[i64]> = puts.iter().map(|p| p.tick).collect();
        let bytes = puts.len() * (size_of::<Put>() + size_of::<i64>());
        let items = Arc::new(ClusterItems { starts, puts });
        self.state_reads().cluster_items.keep(key, Arc::clone(&items), bytes);
        Ok(items)
    }

    /// The payload of item `ordinal` of `cl`; None for no such item.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged]: its cluster doesn't read, or the block of its put doesn't; a source failed.
    fn cluster_payload(&self, cl: &StateClusters, ordinal: u64) -> Result<Option<Arc<[u8]>>, StoreError> {
        let Some((c, base)) = cl.holding(ordinal) else { return Ok(None) };
        let items = self.cluster_items(cl, c)?;
        // the cluster holds the ordinal: below its count, which a usize holds
        let k = usize::try_from(ordinal - base).expect("a cluster's puts are in memory");
        self.put_payload(cl.number, items.puts.nth(k)).map(Some)
    }

    /// Reads of state events track `track` whose items its rows number ([EventReads]); None where they don't.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(super) fn clustered_reads(&self, track: TrackId) -> Result<Option<EventReads<'_>>, StoreError>
    where
        P: Sync,
    {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        let Some(cl) = self.state_clusters(number)? else { return Ok(None) };
        let fetch: events::Fetch<'_, usize> = Box::new(|_, _, _| unreachable!("a state track has no chunks"));
        let open = OpenItems { chunk: Arc::default(), first: 0, suspect: Vec::new() };
        let dir = Directory::new(self.verdicts.track_in(self.run, self.generation, track));
        let dir = EventDir::Whole { dir: Arc::new(dir), access: Access::new(fetch) };
        let of = Arc::clone(&cl);
        let load: LoadStarts<'_> = Box::new(move |c| Ok(Arc::clone(&self.cluster_items(&of, c)?.starts)));
        let clustered = Clustered::new(&cl.counts(), cl.ticks.clone(), cl.extent, load);
        let payload: events::OpenFetch<'_> = Box::new(move |at| self.cluster_payload(&cl, at as u64));
        Ok(Some(EventReads::new(track, dir, open, false)?.with_clustered(clustered).with_open_fetch(payload)))
    }

    /// The items of state events track `track` starting in `range` (all for None) where its rows number them, the blocks
    /// of their puts read; None where they don't, or a read found a block or a page lost: the whole order answers.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(super) fn clustered_items(&self, track: TrackId, range: Option<TickSpan>) -> Result<Option<Vec<EventItem>>, StoreError> {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        let Some(cl) = self.state_clusters(number)? else { return Ok(None) };
        let found = self.lost_found();
        let (from, past) = range.map_or((i64::MIN, None), |r| (r.start().0, Some(r.end().0)));
        let mut out = Vec::new();
        for (c, (first, last)) in cl.ticks.iter().enumerate() {
            let base = *cl.bases.get(c).expect("a base per cluster");
            if *last < from || past.is_some_and(|p| *first >= p) || cl.bases.get(c + 1) == Some(&base) {
                continue;
            }
            let items = match self.cluster_items(&cl, c) {
                Ok(items) => items,
                // a page that doesn't read, or puts that disagree with their rows: the whole order answers
                Err(StoreError::Damaged(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            let a = items.starts.partition_point(|s| *s < from);
            let b = past.map_or(items.starts.len(), |p| items.starts.partition_point(|s| *s < p)).max(a);
            let ks: Vec<usize> = (a..b).collect();
            let read = self.read_puts(number, items.puts.as_slice(), &ks)?;
            for (k, payload) in ks.into_iter().zip(read) {
                let (Some(payload), Some(start)) = (payload, items.starts.get(k)) else {
                    continue;
                };
                out.push(EventItem {
                    ordinal: base + k as u64,
                    start: *start,
                    end: *start,
                    flags: 0,
                    payload: payload.to_vec(),
                    suspect: false,
                });
            }
        }
        Ok((self.lost_found() == found).then_some(out))
    }
}
