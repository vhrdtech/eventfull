//! A track's chunk directory over the pages of its index entries (TL-98): what summaries, verify, residency, explain
//! and byte counts take of its chunks, without holding them; an events track's reads ([EventReads](super::EventReads))
//! search it too, with the leaf nodes of its item tree kept beside it ([ChainReader::event_nodes]).
//!
//! The pages of the track's closed pieces' chunk lists, and its chunks held whole (a scan's, a piece being written, a salvage's) in
//! pages of [HELD_PAGE], are joined into groups where their item ranges overlap: chunks of two groups never share an
//! item, so each group is listed alone as the whole list would list it. The first build reads every page once and
//! keeps, per group, the chunks it keeps, their items, bytes and gaps ([Facts]) ([ChainReader::paged_dir]); the
//! summary blocks are listed apart, per level from its own pages (`read/chunk_list.rs`). A lookup of a chunk then finds its group by these counts and opens it,
//! its pages read again through the reader's page cache, the last [OPENED_MAX] groups opened kept. An events track's
//! directory keeps each group it opened instead, as long as it lives ([PagedDir::keep_groups]): no more than its whole
//! list held, and a warm lookup takes no lock. A group of equal chunks one after another finds a chunk by division,
//! unopened. RAM: a few words per group, and the groups kept open.
//!
//! Lookups by ordinal answer from a group's facts where those say enough, opening nothing: a group without gaps holds
//! every ordinal from its first to its end, so the items before an ordinal, the next and previous held ordinal and the
//! chunks over a range need no entry; a group of equal chunks gives a chunk's items by division. A zoomed-out events
//! segment so reads no page. A group whose rows don't hold (not sane, or with copies) has no facts and is opened.
//! A page whose entries differ from its row is found damaged where a read opens it, not by a lookup the facts answer.
//!
//! The list follows an open's rules: by first item, the first in chain order of one first item kept, a chunk whose
//! items a chunk before it holds passed over, and the first whose ordinals or ticks can't be ends it. Verdicts are the
//! track's cells by first item ([TrackVerdicts]), given when a read checks a chunk: the directory gives no cell. Counts
//! of a range of chunks come from the segments' counts while the cells were given in order of first item, else cell by
//! cell over the cells given in the range ([TrackVerdicts::counts_in]); the groups at a range's ends, and those that
//! passed a chunk over (whose cell lies among theirs), are opened and judged chunk by chunk.
//!
//! A refresh that changes the track's chunks leaves the directory stale ([DirKept]): the next build takes the facts of
//! each group of pages it kept, unread, and reads only the new pages: chunks held whole are paged by place counted with
//! those dropped at the list's start, a page the same while the list keeps its stamp ([Held::stamp]), so a list that
//! only grows and drops has its full pages taken again too.

use std::collections::VecDeque;
use std::ops::{Deref, Range};
use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use ww_tape::KeptFacts;

use super::directory::{Entry, Failed, Tally};
use super::together::Together;
use super::{ChainReader, ChunkRef, Damage, Held};
use crate::error::StoreError;
use crate::held_bytes::{of_list, shared};
use crate::keep_hole::Gone;
use crate::kinds::is_chunk;
use crate::sources::PieceSources;
use crate::sync::Mutex;
use crate::verdicts::{Answer, Cell, CellCounts, TrackVerdicts, Verdict, VerdictCell};

/// Chunks held whole that one page of a series directory stands for.
pub(crate) const HELD_PAGE: usize = 64;
/// Groups a series directory keeps opened.
const OPENED_MAX: usize = 64;

/// A chunk found by a search of a paged directory: its index, and the group opened to find it with its place there,
/// where one was opened and holds it.
pub(crate) type Found<'a> = (usize, Option<(GroupRef<'a>, usize)>);

/// A group opened: kept by its directory as long as it lives ([PagedDir::keep_groups]), or lent from those it opened
/// last.
#[derive(Debug, Clone)]
pub(crate) enum GroupRef<'a> {
    Kept(&'a Opened),
    Lent(Arc<Opened>),
}

impl Deref for GroupRef<'_> {
    type Target = Opened;

    fn deref(&self) -> &Opened {
        match self {
            Self::Kept(o) => o,
            Self::Lent(o) => o,
        }
    }
}

/// Where a page of a series directory's chunks is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PageAt {
    /// Page `k` of the paged piece numbered `piece` in the reader ([ChunkRef::piece]): a refresh keeps the number
    Paged { piece: usize, k: usize },
    /// The chunks held whole at places `from` to before `to` counted with those the list dropped at its start
    /// ([Held::dropped]): the same chunks while the list keeps its [stamp](Held::stamp)
    Held { from: u64, to: u64 },
}

/// A series directory a reader keeps: current, or made before a refresh changed the track's chunks, its groups of
/// pages the refresh kept taken again by the next build, unread.
#[derive(Debug)]
pub(crate) enum DirKept {
    Current(Arc<PagedDir>),
    Stale(Arc<PagedDir>),
}

/// A group's chunks as the directory lists them.
#[derive(Debug, Default)]
pub(crate) struct Opened {
    pub refs: Vec<ChunkRef>,
    pub entries: Vec<Entry>,
    /// An entry whose ordinals or ticks can't be: the list ends before it
    pub damaged: Option<Damage>,
    /// A chunk was passed over whose first item no chunk kept has: its cell lies among those of the chunks kept
    pub copies: bool,
    /// A chunk kept starts before the last start of the one kept before it
    pub unordered: bool,
    /// Each chunk's verdict cell, its entry's mark taken ([TrackVerdicts::claim]); empty where the opener gives none
    pub cells: Vec<Cell>,
    /// Items of the entries before each entry, then of all of them: one more than the entries
    pub held: Vec<u64>,
}

impl Opened {
    fn held_bytes(&self) -> usize {
        of_list(&self.refs) + of_list(&self.entries) + of_list(&self.cells) + of_list(&self.held)
    }
}

impl DirKept {
    /// About how many bytes the directory takes.
    pub(crate) fn held_bytes(&self) -> usize {
        let (Self::Current(dir) | Self::Stale(dir)) = self;
        shared::<PagedDir>(dir.held_bytes())
    }
}

/// `chunks` listed as an open lists them, `entry` giving each one's entry: see the [module docs](self).
pub(crate) fn open_group(mut chunks: Vec<ChunkRef>, entry: impl Fn(&ChunkRef) -> Entry) -> Opened {
    chunks.sort_by_key(|c| (c.first_item, c.piece, c.offset));
    super::one_per_first_item(&mut chunks, drop);
    let mut out = Opened { held: vec![0], ..Opened::default() };
    let mut end = 0;
    for c in chunks {
        let e = entry(&c);
        if e.first_item.checked_add(e.count).is_none() || e.last_tick < e.first_tick {
            out.damaged = Some(e.damage());
            break;
        }
        if e.count == 0 || e.first_item < end {
            out.copies = true;
            continue;
        }
        end = e.end_item();
        out.unordered |= out.entries.last().is_some_and(|p: &Entry| p.last_tick > e.first_tick);
        out.refs.push(c);
        out.entries.push(e);
        out.held.push(out.held.last().map_or(0, |h| h + e.count));
    }
    out
}

/// What a series directory keeps of a group: what its chunks add up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    count: usize,
    first: u64,
    end: u64,
    items: u64,
    bytes: u64,
    largest: u64,
    /// Items of each chunk, when every chunk holds as many and starts where the one before ends
    step: Option<u64>,
    copies: bool,
    /// The chunks after the first that start past the end of the one before: where they are, the group opened says
    gaps: u64,
    damaged: Option<Damage>,
    /// The least first tick, the greatest last tick and latest end of its chunks
    ticks: Ticks,
    unordered: bool,
}

/// The least first tick, the greatest last tick and the greatest latest end of a group's chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticks {
    pub first: i64,
    pub last: i64,
    pub latest_end: i64,
}

impl Default for Ticks {
    fn default() -> Self {
        Self { first: i64::MAX, last: i64::MIN, latest_end: i64::MIN }
    }
}

impl Ticks {
    /// These ticks with those of a chunk or page from `first` to `last`, its latest end `latest_end`.
    pub(crate) fn with(self, first: i64, last: i64, latest_end: i64) -> Self {
        Self {
            first: self.first.min(first),
            last: self.last.max(last),
            latest_end: self.latest_end.max(latest_end),
        }
    }
}

impl Facts {
    /// The facts of group `o`.
    pub(crate) fn of(o: &Opened) -> Self {
        let mut f = Self {
            count: o.entries.len(),
            copies: o.copies,
            damaged: o.damaged,
            unordered: o.unordered,
            ..Self::default()
        };
        let (Some(a), Some(b)) = (o.entries.first(), o.entries.last()) else {
            return f;
        };
        (f.first, f.end) = (a.first_item, b.end_item());
        let mut even = true;
        for w in o.entries.windows(2) {
            let [p, e] = w else { continue };
            f.gaps += u64::from(e.first_item > p.end_item());
            even &= e.count == a.count && e.first_item == p.end_item();
        }
        f.step = even.then_some(a.count);
        f.items = o.entries.iter().map(|e| e.count).sum();
        f.bytes = o.entries.iter().fold(0u64, |s, e| s.saturating_add(e.at.len));
        f.largest = o.entries.iter().map(|e| e.at.len).max().unwrap_or(0);
        f.ticks = o.entries.iter().fold(Ticks::default(), |t, e| t.with(e.first_tick, e.last_tick, e.latest_end));
        f
    }

    /// The facts of a group whose page rows say what its chunks add up to ([KeptFacts::push_row]), `k` all of them
    /// taken from a start of nothing kept, `ticks` those of the rows that keep a chunk; None when they don't say it:
    /// copies, an end, too many chunks to place.
    pub(crate) fn of_kept(k: &KeptFacts, first: u64, ticks: Ticks) -> Option<Self> {
        if !k.sane || k.copies > 0 {
            return None;
        }
        let mut f = Self { count: usize::try_from(k.kept).ok()?, ..Self::default() };
        if k.kept == 0 {
            return Some(f);
        }
        (f.first, f.end) = (first, k.end_item.get());
        f.items = k.items.get();
        f.bytes = k.bytes.get();
        f.largest = u64::from(k.largest.get());
        f.step = k.step;
        // the first chunk past 0 counts as a gap of its own
        f.gaps = k.gaps.saturating_sub(u64::from(first > 0));
        f.ticks = ticks;
        Some(f)
    }
}

/// A group of a series directory.
#[derive(Debug, Clone)]
struct Group {
    /// Its pages among the directory's
    pages: Range<usize>,
    /// Some chunk before it in the directory ends before its first item: its first chunk follows a gap
    lead_gap: bool,
    /// Its first chunk's place in the directory
    start: usize,
    items_before: u64,
    bytes_before: u64,
    f: Facts,
}

impl Group {
    fn chunks(&self) -> Range<usize> {
        self.start..self.start + self.f.count
    }
}

/// A series track's chunk directory, see the [module docs](self).
#[derive(Debug)]
pub(crate) struct PagedDir {
    verdicts: Arc<TrackVerdicts>,
    /// The pages of every group, each group's in order of first item
    pages: Vec<PageAt>,
    groups: Vec<Group>,
    /// The groups with ordinals no chunk holds before a chunk of theirs, in order
    gapped: Vec<usize>,
    /// The groups that passed a chunk over ([Facts::copies]), in order
    copied: Vec<usize>,
    /// The ticks of every group, joined
    ticks: Ticks,
    len: usize,
    total: u64,
    bytes_end: u64,
    largest: u64,
    /// Every chunk's payload is gone ([ChainReader::is_pruned]): each verdict is pruned
    pruned: bool,
    dropped: u64,
    /// Items dropped with pieces in between ([ChunkDir::holes])
    holes: Gone,
    /// The [stamp](Held::stamp) of the chunks held whole the directory was made of
    held_stamp: u64,
    /// The track's pages found bad when the directory was made ([ChainReader::bad_pages]): a group of a page found bad
    /// since is made again by reading it
    bad_pages: usize,
    /// The first chunk that can't be read in order, by its group's facts: reads of an events track refuse the track
    failed: Option<Failed>,
    opened: Mutex<VecDeque<(usize, Arc<Opened>)>>,
    /// Each group opened, by group, where the directory keeps them all ([Self::keep_groups])
    kept: Option<Box<[OnceLock<Opened>]>>,
}

impl PagedDir {
    /// About how many bytes it takes, its opened groups too; the verdicts are the store's.
    pub(crate) fn held_bytes(&self) -> usize {
        let opened = self.opened.try_lock().map_or(0, |o| o.iter().map(|(_, g)| shared::<Opened>(g.held_bytes())).sum());
        let kept = self.kept.as_ref().map_or(0, |groups| {
            size_of_val(&**groups) + groups.iter().filter_map(OnceLock::get).map(Opened::held_bytes).sum::<usize>()
        });
        of_list(&self.pages) + of_list(&self.groups) + of_list(&self.gapped) + of_list(&self.copied) + opened + kept
    }

    /// The directory of `groups`, by first item, each with its pages among `pages`; the list ends at the first group
    /// with an entry that can't be.
    pub(crate) fn new(
        verdicts: Arc<TrackVerdicts>,
        pages: Vec<PageAt>,
        groups: impl ExactSizeIterator<Item = (Range<usize>, Facts)>,
        pruned: bool,
        dropped: u64,
    ) -> Self {
        let marks = verdicts.marks();
        let mut d = Self {
            verdicts,
            pages,
            groups: Vec::with_capacity(groups.len()),
            gapped: Vec::new(),
            copied: Vec::new(),
            ticks: Ticks::default(),
            len: 0,
            total: 0,
            bytes_end: 0,
            largest: 0,
            pruned,
            dropped,
            holes: Gone::default(),
            held_stamp: 0,
            bad_pages: 0,
            failed: None,
            opened: Mutex::new(marks.lock("run.pages_opened"), Default::default()),
            kept: None,
        };
        let mut end = 0;
        for (pages, f) in groups {
            let damaged = f.damaged.is_some();
            let after = d.groups.last().map(|g| g.f.ticks.last);
            if d.failed.is_none() && (f.unordered || (f.count > 0 && after.is_some_and(|l| l > f.ticks.first))) {
                d.failed = Some(Failed::Unordered);
            }
            if let Some(dmg) = f.damaged
                && d.failed.is_none()
            {
                d.failed = Some(Failed::Damaged(dmg));
            }
            if f.count > 0 {
                let lead_gap = f.first > end;
                end = f.end;
                let g = Group {
                    pages,
                    lead_gap,
                    start: d.len,
                    items_before: d.total,
                    bytes_before: d.bytes_end,
                    f,
                };
                d.len += g.f.count;
                // counts of chunks with disjoint ordinals below u64::MAX: no sum overflows
                d.total += g.f.items;
                d.bytes_end = d.bytes_end.saturating_add(g.f.bytes);
                d.largest = d.largest.max(g.f.largest);
                d.ticks = d.ticks.with(g.f.ticks.first, g.f.ticks.last, g.f.ticks.latest_end);
                if g.lead_gap || g.f.gaps > 0 {
                    d.gapped.push(d.groups.len());
                }
                if g.f.copies {
                    d.copied.push(d.groups.len());
                }
                d.groups.push(g);
            }
            if damaged {
                break;
            }
        }
        d
    }

    /// Block bytes of every chunk listed.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes_end
    }

    /// Chunks listed.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Items of every chunk listed.
    pub(crate) fn held(&self) -> u64 {
        self.total
    }

    /// Items dropped with pieces between those held.
    pub(crate) fn gone_between(&self) -> &Gone {
        &self.holes
    }

    /// Past the last item a run kept in memory dropped with its oldest pieces; 0 when none was.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The directory as reads of an events track take it: refused when a chunk can't be read in order.
    pub(crate) fn checked(&self, track: TrackId) -> Result<(), StoreError> {
        self.failed.map_or(Ok(()), |f| Err(f.refusal(track)))
    }

    /// The least first tick, the greatest last tick and latest end of every chunk listed; None for none.
    pub(crate) fn ticks(&self) -> Option<Ticks> {
        (self.len > 0).then_some(self.ticks)
    }

    /// The first item of the first chunk and past the last item of the last; None for none.
    pub(crate) fn items(&self) -> Option<Range<u64>> {
        Some(self.groups.first()?.f.first..self.groups.last()?.f.end)
    }

    /// The stretches of ordinals the chunks hold, adjacent chunks joined, in order: a group with gaps inside opened
    /// by `open`.
    pub(crate) fn held_runs(&self, open: &dyn GroupPages) -> Result<Vec<Range<u64>>, StoreError> {
        let mut runs: Vec<Range<u64>> = Vec::new();
        let mut add = |r: Range<u64>| match runs.last_mut() {
            Some(l) if l.end == r.start => l.end = r.end,
            _ => runs.push(r),
        };
        for (g, group) in self.groups.iter().enumerate() {
            if group.f.gaps == 0 {
                add(group.f.first..group.f.end);
                continue;
            }
            let o = PagedView { dir: self, open }.open(g)?;
            o.entries.iter().for_each(|e| add(e.first_item..e.end_item()));
        }
        Ok(runs)
    }

    /// The track's verdicts.
    pub(crate) fn verdicts(&self) -> &Arc<TrackVerdicts> {
        &self.verdicts
    }

    /// Whether some chunk of the track was found failed, salvaged or damaged; never for a pruned one's.
    pub(crate) fn any_bad(&self) -> bool {
        !self.pruned && self.verdicts.any_bad()
    }

    /// The group holding chunk `ci`: found by division where the groups before it hold as many chunks as the first,
    /// the common case, else searched.
    #[inline]
    fn group_of(&self, ci: usize) -> Option<usize> {
        if ci >= self.len {
            return None;
        }
        let per = self.groups.first().map_or(0, |g| g.f.count);
        if let Some(g) = quotient(ci as u64, per as u64).and_then(|g| usize::try_from(g).ok())
            && self.groups.get(g).is_some_and(|group| group.chunks().contains(&ci))
        {
            return Some(g);
        }
        Some(self.groups.partition_point(|g| g.chunks().end <= ci))
    }

    /// The first group ending after item `ordinal`: found by division where the groups before it hold as many items
    /// as the first, the common case, else searched.
    #[inline]
    fn group_ending_after(&self, ordinal: u64) -> usize {
        let ends_after = |g: usize| self.groups.get(g).is_some_and(|group| ordinal < group.f.end);
        if let Some(first) = self.groups.first()
            && let Some(g) = ordinal
                .checked_sub(first.f.first)
                .and_then(|k| quotient(k, first.f.end.saturating_sub(first.f.first)))
            && let Ok(g) = usize::try_from(g)
            && ends_after(g)
            && g.checked_sub(1).is_none_or(|p| !ends_after(p))
        {
            return g;
        }
        self.groups.partition_point(|g| g.f.end <= ordinal)
    }

    /// Groups listed.
    #[cfg(test)]
    pub(crate) fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// The first group from group `g` on that passed a chunk over; past the last group when none did.
    fn next_with_copies(&self, g: usize) -> usize {
        let at = self.copied.partition_point(|c| *c < g);
        self.copied.get(at).copied().unwrap_or(self.groups.len())
    }

    /// The groups holding a chunk of `chunks`, found as [Self::group_of] finds them.
    #[inline]
    fn groups_in(&self, chunks: &Range<usize>) -> Range<usize> {
        let lo = self.group_of(chunks.start).unwrap_or(self.groups.len());
        let hi = match chunks.end.min(self.len).checked_sub(1) {
            Some(last) if chunks.start <= last => self.group_of(last).map_or(lo, |g| g + 1),
            _ => lo,
        };
        lo..hi
    }

    /// The pages of group `group`.
    fn pages_of(&self, group: &Group) -> &[PageAt] {
        self.pages.get(group.pages.clone()).expect("a group's pages are the directory's")
    }

    /// Keep each group opened as long as the directory lives, not only the last [OPENED_MAX]: an events track's, whose
    /// reads look a few chunks up per call. Its groups then hold no more than its whole list would.
    pub(crate) fn keep_groups(&mut self) {
        self.kept = Some(self.groups.iter().map(|_| OnceLock::new()).collect());
    }

    /// Group `g` opened by `open`, which lists its pages' chunks: kept for the next lookups, the last used last, so
    /// the lookups of one read in one group find it first. A group that fails to open is opened again next time.
    #[inline]
    fn opened(&self, g: usize, open: impl FnOnce(&[PageAt], &Facts) -> Result<Opened, StoreError>) -> Result<GroupRef<'_>, StoreError> {
        // a warm lookup's path, kept small enough to inline
        if let Some(o) = self.kept_opened(g) {
            return Ok(GroupRef::Kept(o));
        }
        self.opening(g, open)
    }

    /// Group `g` where the directory keeps it opened already: nothing to open or lock.
    #[inline]
    fn kept_opened(&self, g: usize) -> Option<&Opened> {
        self.kept.as_ref()?.get(g)?.get()
    }

    /// [Self::opened] of a group not kept opened yet.
    fn opening(&self, g: usize, open: impl FnOnce(&[PageAt], &Facts) -> Result<Opened, StoreError>) -> Result<GroupRef<'_>, StoreError> {
        if let Some(kept) = &self.kept {
            let slot = kept.get(g).expect("g names a group of the directory");
            if let Some(o) = slot.get() {
                return Ok(GroupRef::Kept(o));
            }
            let group = self.groups.get(g).expect("g names a group of the directory");
            let o = open(self.pages_of(group), &group.f)?;
            // two readers may open it at once: the first one kept stays
            return Ok(GroupRef::Kept(slot.get_or_init(|| o)));
        }
        let lock = || self.opened.held("no panic holds the groups opened");
        {
            let mut kept = lock();
            if let Some(at) = kept.iter().rposition(|(k, _)| *k == g) {
                if at + 1 < kept.len()
                    && let Some(hit) = kept.remove(at)
                {
                    kept.push_back(hit);
                }
                return Ok(GroupRef::Lent(Arc::clone(&kept.back().expect("the group found is kept").1)));
            }
        }
        let group = self.groups.get(g).expect("g names a group of the directory");
        let o = Arc::new(open(self.pages_of(group), &group.f)?);
        let mut kept = lock();
        if kept.len() >= OPENED_MAX {
            kept.pop_front();
        }
        kept.push_back((g, Arc::clone(&o)));
        Ok(GroupRef::Lent(o))
    }
}

/// `a / b`, by a shift where `b` is a power of two, as chunks, pages and their groups mostly hold: a lookup's division
/// is most of its time. None for `b` 0.
#[inline]
fn quotient(a: u64, b: u64) -> Option<u64> {
    match b {
        0 => None,
        b if b.is_power_of_two() => Some(a >> b.trailing_zeros()),
        b => Some(a / b),
    }
}

/// Whether lookups answer from the groups' facts where those say enough, unopened; a test turns it off to compare with
/// the walk that opens each group it reaches ([walk_groups]).
#[inline]
fn by_facts() -> bool {
    #[cfg(test)]
    return !WALK_GROUPS.get();
    #[cfg(not(test))]
    true
}

#[cfg(test)]
thread_local! {
    static WALK_GROUPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with lookups opening each group they reach, as before they answered from facts: what tests compare with.
#[cfg(test)]
pub(crate) fn walk_groups<R>(f: impl FnOnce() -> R) -> R {
    WALK_GROUPS.set(true);
    let r = f();
    WALK_GROUPS.set(false);
    r
}

/// What opens the groups of a paged directory: lists the chunks of a group's pages.
pub(crate) trait GroupPages {
    /// The group of pages `pages` of `dir`, whose facts are `f`, listed.
    fn open(&self, dir: &PagedDir, pages: &[PageAt], f: &Facts) -> Result<Opened, StoreError>;
}

/// The pages of a track of a chain: a series track's opened as they read, a page that doesn't read listing none of
/// its chunks; an events track's whole or refused, each chunk's cell claimed.
pub(crate) struct TrackPages<'a, P: PieceSources> {
    pub chain: &'a ChainReader<P>,
    pub track: TrackId,
}

impl<P: PieceSources> GroupPages for TrackPages<'_, P> {
    fn open(&self, dir: &PagedDir, pages: &[PageAt], f: &Facts) -> Result<Opened, StoreError> {
        let (chunks, bad) = self.chain.group_chunks(self.track, pages)?;
        let mut o = open_group(chunks, |c| self.chain.entry(c));
        if self.chain.is_series(self.track) {
            // a page that doesn't read lists none of the chunks its row counted: the next directory reads it
            debug_assert!(
                Facts::of(&o) == *f || self.chain.bad_pages(self.track) > dir.bad_pages,
                "a group opened adds up to what its rows or its first opening said"
            );
            return Ok(o);
        }
        if let Some(d) = bad {
            return Err(StoreError::Damaged(d));
        }
        if Facts::of(&o) != *f {
            // the rows say other than the entries: the first page's damage
            let first = pages.iter().find_map(|p| match *p {
                PageAt::Paged { piece, k } => self.chain.page_damage(self.track.0, piece, k),
                PageAt::Held { .. } => None,
            });
            return Err(StoreError::Damaged(
                first.expect("only rows say other than their entries: held chunks list as their facts"),
            ));
        }
        let marks = o.entries.iter().map(|e| (e.first_item, e.mark()));
        o.cells = dir
            .verdicts
            .claim(marks)
            .map_err(|first_item| Failed::EntryDiffers { first_item }.refusal(self.track))?;
        if dir.pruned {
            o.cells.iter().for_each(|c| c.advance(Verdict::Pruned));
        }
        Ok(o)
    }
}

/// A paged directory with what opens its groups.
#[derive(Clone, Copy)]
pub(crate) struct PagedView<'a> {
    pub dir: &'a PagedDir,
    pub open: &'a dyn GroupPages,
}

impl<'a> PagedView<'a> {
    /// Group `g` opened.
    #[inline]
    pub(crate) fn open(&self, g: usize) -> Result<GroupRef<'a>, StoreError> {
        self.dir.opened(g, |pages, f| self.open.open(self.dir, pages, f))
    }

    /// The chunks of `chunks` with ordinals no chunk holds right before them, in order: the groups with gaps inside
    /// opened.
    pub(crate) fn try_gaps_in(&self, chunks: Range<usize>) -> Result<Vec<usize>, StoreError> {
        let mut out = Vec::new();
        if self.dir.gapped.is_empty() {
            return Ok(out);
        }
        let groups = self.dir.groups_in(&chunks);
        let gapped = self.dir.gapped.get(self.dir.gapped.partition_point(|g| *g < groups.start)..).unwrap_or_default();
        for &g in gapped.iter().take_while(|g| **g < groups.end) {
            let group = self.dir.groups.get(g).expect("a group of the directory");
            if group.lead_gap {
                out.push(group.start);
            }
            if group.f.gaps > 0 {
                let o = self.open(g)?;
                let after_gap = |w: &[Entry]| matches!(w, [p, e] if e.first_item > p.end_item());
                let inner = o.entries.windows(2).enumerate().filter(|(_, w)| after_gap(w));
                out.extend(inner.map(|(i, _)| group.start + i + 1));
            }
        }
        out.retain(|c| chunks.contains(c));
        Ok(out)
    }

    /// Whether ordinals no chunk holds come right before chunk `ci`: [Self::try_gaps_in] of it alone, its group
    /// opened only when it has gaps inside.
    #[inline]
    pub(crate) fn try_gap_before(&self, ci: usize) -> Result<bool, StoreError> {
        let Some(g) = self.dir.group_of(ci) else { return Ok(false) };
        let group = self.dir.groups.get(g).expect("a group of the directory");
        let k = ci - group.start;
        if k == 0 || group.f.gaps == 0 {
            return Ok(k == 0 && group.lead_gap);
        }
        let o = self.open(g)?;
        Ok(matches!(o.entries.get(k - 1..=k), Some([p, e]) if e.first_item > p.end_item()))
    }

    /// Chunk `ci`'s group opened, and its place there.
    #[inline]
    pub(crate) fn open_at(&self, ci: usize) -> Result<Option<(GroupRef<'a>, usize)>, StoreError> {
        let Some(g) = self.dir.group_of(ci) else { return Ok(None) };
        let start = self.dir.groups.get(g).expect("a group of the directory").start;
        Ok(Some((self.open(g)?, ci - start)))
    }

    /// Chunk `ci` as the chain lists it.
    pub(crate) fn chunk(&self, ci: usize) -> Result<Option<ChunkRef>, StoreError> {
        Ok(self.open_at(ci)?.and_then(|(o, i)| o.refs.get(i).copied()))
    }

    /// Chunk `ci`'s entry.
    #[inline]
    pub(crate) fn try_entry(&self, ci: usize) -> Result<Option<Entry>, StoreError> {
        Ok(self.open_at(ci)?.and_then(|(o, i)| o.entries.get(i).copied()))
    }

    /// The entries of `chunks`, in order.
    pub(crate) fn entries(&self, chunks: Range<usize>) -> Result<Vec<Entry>, StoreError> {
        let mut out = Vec::with_capacity(chunks.len());
        for g in self.dir.groups_in(&chunks) {
            let start = self.dir.groups.get(g).expect("a group of the directory").start;
            let o = self.open(g)?;
            let local = chunks.start.saturating_sub(start)..(chunks.end - start).min(o.entries.len());
            out.extend(o.entries.get(local).unwrap_or_default());
        }
        Ok(out)
    }

    /// The index of the first chunk ending after `ordinal`.
    #[inline]
    pub(crate) fn ending_after(&self, ordinal: u64) -> Result<usize, StoreError> {
        Ok(self.ending_after_in(ordinal)?.0)
    }

    /// [Self::ending_after], with the group opened to find it and the chunk's place there, where one was opened and
    /// holds the chunk.
    #[inline]
    pub(crate) fn ending_after_in(&self, ordinal: u64) -> Result<Found<'a>, StoreError> {
        let g = self.dir.group_ending_after(ordinal);
        let Some(group) = self.dir.groups.get(g) else {
            return Ok((self.dir.len, None));
        };
        if ordinal < group.f.first {
            return Ok((group.start, None));
        }
        if let Some(step) = group.f.step.filter(|s| *s > 0) {
            let i = quotient(ordinal - group.f.first, step).and_then(|i| usize::try_from(i).ok());
            let i = i.expect("a place in a group of chunks in memory");
            // found unopened: the group with it where it is kept opened already
            let o = self.dir.kept_opened(g).filter(|o| i < o.entries.len());
            return Ok((group.start + i, o.map(|o| (GroupRef::Kept(o), i))));
        }
        let o = self.open(g)?;
        Ok(Self::found(group.start, o, |e| e.end_item() <= ordinal))
    }

    /// The chunk of group `o`, starting at chunk `start`, for which `before` first doesn't hold, and `o` with its
    /// place there when it holds that chunk.
    #[inline]
    fn found(start: usize, o: GroupRef<'a>, before: impl Fn(&Entry) -> bool) -> Found<'a> {
        let k = o.entries.partition_point(before);
        (start + k, (k < o.entries.len()).then_some((o, k)))
    }

    /// The index of the first chunk whose last start is at or after `tick`, of a directory whose chunks follow each
    /// other in time ([PagedDir::checked]).
    pub(crate) fn reaching_start(&self, tick: i64) -> Result<Found<'a>, StoreError> {
        self.by_ticks(tick, |e| e.last_tick < tick)
    }

    /// The index of the first chunk whose first start is at or after `tick`, of a directory whose chunks follow each
    /// other in time ([PagedDir::checked]).
    pub(crate) fn starting_from(&self, tick: i64) -> Result<usize, StoreError> {
        Ok(self.by_ticks(tick, |e| e.first_tick < tick)?.0)
    }

    /// The first chunk for which `before` doesn't hold, where it holds of each chunk of a group whose ticks end before
    /// `tick` and of none of a group whose ticks start at or after it: only the group between is opened, given with
    /// the chunk's place there when it holds the chunk.
    fn by_ticks(&self, tick: i64, before: impl Fn(&Entry) -> bool) -> Result<Found<'a>, StoreError> {
        let g = self.dir.groups.partition_point(|g| g.f.ticks.last < tick);
        let Some(group) = self.dir.groups.get(g) else {
            return Ok((self.dir.len, None));
        };
        if tick <= group.f.ticks.first {
            return Ok((group.start, None));
        }
        let o = self.open(g)?;
        Ok(Self::found(group.start, o, before))
    }

    /// The chunks holding items `range`.
    pub(crate) fn chunks_holding(&self, range: &Range<u64>) -> Result<Range<usize>, StoreError> {
        if range.is_empty() || self.dir.len == 0 {
            return Ok(0..0);
        }
        let first = self.ending_after(range.start)?;
        let last = self.ending_after(range.end - 1)?;
        let past = last + usize::from(self.items_of(last)?.is_some_and(|e| e.start < range.end));
        Ok(first..past.max(first))
    }

    /// Chunk `ci`'s verdict.
    #[inline]
    pub(crate) fn try_verdict(&self, ci: usize) -> Result<Verdict, StoreError> {
        if self.dir.pruned {
            return Ok(Verdict::Pruned);
        }
        let Some((o, k)) = self.open_at(ci)? else {
            return Ok(Verdict::Unverified);
        };
        Ok(self.verdicts_of(&o, k..k + 1).next().unwrap_or(Verdict::Unverified))
    }

    /// The verdicts of chunks `local` of group `o`, in order: from their own cells where the group gives them,
    /// without the track's lock or a search, else by their first items.
    #[inline]
    fn verdicts_of<'o>(&self, o: &'o Opened, local: Range<usize>) -> impl Iterator<Item = Verdict> + 'o
    where
        'a: 'o,
    {
        let own = o.cells.len() == o.entries.len();
        let cells = if own { o.cells.get(local.clone()).unwrap_or_default() } else { &[] };
        let entries = if own { &[] } else { o.entries.get(local).unwrap_or_default() };
        let verdicts = &self.dir.verdicts;
        cells.iter().map(VerdictCell::get).chain(entries.iter().map(|e| verdicts.verdict_at(e.first_item)))
    }

    /// What a read in mode `salvage` answers of chunk `ci` ([Verdict::answer]).
    pub(crate) fn answer(&self, ci: usize, salvage: bool) -> Result<Answer, StoreError> {
        Ok(self.try_verdict(ci)?.answer(salvage))
    }

    /// The first chunk of `chunks` whose verdict `wanted`, groups whose counts `skip` passed over whole.
    pub(crate) fn find(
        &self,
        chunks: Range<usize>,
        skip: impl Fn(&CellCounts, usize) -> bool,
        wanted: impl Fn(Verdict) -> bool,
    ) -> Result<Option<usize>, StoreError> {
        let chunks = chunks.start..chunks.end.min(self.dir.len);
        if chunks.is_empty() {
            return Ok(None);
        }
        if self.dir.pruned {
            return Ok(wanted(Verdict::Pruned).then_some(chunks.start));
        }
        for g in self.dir.groups_in(&chunks) {
            let group = self.dir.groups.get(g).expect("a group of the directory");
            let whole = chunks.start <= group.start && group.chunks().end <= chunks.end && !group.f.copies;
            if whole && skip(&self.dir.verdicts.counts_in(group.f.first..group.f.end), group.f.count) {
                continue;
            }
            let o = self.open(g)?;
            let local = chunks.start.saturating_sub(group.start)..(chunks.end - group.start).min(o.entries.len());
            if let Some(i) = self.verdicts_of(&o, local.clone()).position(&wanted) {
                return Ok(Some(group.start + local.start + i));
            }
        }
        Ok(None)
    }

    /// The first chunk of `chunks` that a read found failed, salvaged or damaged.
    pub(crate) fn try_first_bad(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        if !self.dir.any_bad() {
            return Ok(None);
        }
        self.find(chunks, |c, _| c.bad == 0, Verdict::is_bad)
    }

    /// The first chunk of `chunks` no read checked whole yet ([Verdict::checked_whole]): what a strict check reads.
    pub(crate) fn first_unchecked_whole(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        self.find(chunks, |c, n| c.whole == n, |v| !v.checked_whole())
    }

    /// The chunks of `chunks` by verdict: by their cells' counts over the items of each group's part, joined while
    /// they follow each other, the parts at the ends taken from their groups opened; a group that passed a chunk over
    /// chunk by chunk.
    pub(crate) fn try_tally(&self, chunks: Range<usize>) -> Result<Tally, StoreError> {
        let chunks = chunks.start..chunks.end.min(self.dir.len);
        let mut t = Tally::default();
        if self.dir.pruned {
            t.pruned = chunks.len();
            return Ok(t);
        }
        // parts of groups joined: their items, and their chunks
        let mut run: Option<(Range<u64>, usize)> = None;
        let add_run = |t: &mut Tally, run: &mut Option<(Range<u64>, usize)>| {
            if let Some((items, n)) = run.take() {
                let c = self.dir.verdicts.counts_in(items);
                t.unverified += n.saturating_sub(c.known);
                t.bad += c.bad;
                t.pruned += c.pruned;
                t.intact += c.known.saturating_sub(c.bad + c.pruned);
            }
        };
        let join = |run: &mut Option<(Range<u64>, usize)>, items: Range<u64>, chunks: usize| match run {
            Some((joined, n)) => {
                joined.end = items.end;
                *n += chunks;
            }
            None => *run = Some((items, chunks)),
        };
        let groups = self.dir.groups_in(&chunks);
        // the groups before `whole_end` that start in `chunks` lie in them whole
        let whole_end = match groups.end.checked_sub(1).and_then(|l| self.dir.groups.get(l)) {
            Some(last) if last.chunks().end > chunks.end => groups.end - 1,
            _ => groups.end,
        };
        let mut g = groups.start;
        while g < groups.end {
            let group = self.dir.groups.get(g).expect("a group of the directory");
            if chunks.start <= group.start && g < whole_end && !group.f.copies {
                // every whole group up to the next with copies joined at once: the first items of a group without
                // copies are those of its chunks alone
                let to = self.dir.next_with_copies(g).min(whole_end);
                let last = self.dir.groups.get(to - 1).expect("a group of the directory");
                join(&mut run, group.f.first..last.f.end, last.chunks().end - group.start);
                g = to;
                continue;
            }
            g += 1;
            let local = chunks.start.saturating_sub(group.start)..(chunks.end - group.start).min(group.f.count);
            if let (true, false, Some(step)) = (by_facts(), group.f.copies, group.f.step)
                && !local.is_empty()
            {
                // a part of chunks of one count each: its items known unopened
                let first = |k: usize| group.f.first + k as u64 * step;
                join(&mut run, first(local.start)..first(local.end), local.len());
                continue;
            }
            let o = self.open(g - 1)?;
            let local = local.start..local.end.min(o.entries.len());
            let part = o.entries.get(local.clone()).unwrap_or_default();
            if let (false, Some(a), Some(b)) = (group.f.copies, part.first(), part.last()) {
                join(&mut run, a.first_item..b.end_item(), part.len());
                continue;
            }
            add_run(&mut t, &mut run);
            self.verdicts_of(&o, local).for_each(|v| t.add(v));
        }
        add_run(&mut t, &mut run);
        Ok(t)
    }

    /// Items of the chunks before chunk `ci`; all of them for `ci` past the last.
    #[inline]
    pub(crate) fn try_held_before(&self, ci: usize) -> Result<u64, StoreError> {
        let Some(g) = self.dir.group_of(ci) else {
            return Ok(self.dir.total);
        };
        let group = self.dir.groups.get(g).expect("a group of the directory");
        let i = ci - group.start;
        if let Some(step) = group.f.step {
            return Ok(group.items_before + i as u64 * step);
        }
        let o = self.open(g)?;
        Ok(group.items_before
            + o.held
                .get(i)
                .or(o.held.last())
                .copied()
                .expect("an opened group lists the items before its entries"))
    }

    /// Items of the chunks below item `ordinal`, its group looked up once and opened only where its chunks hold
    /// different counts.
    #[inline]
    pub(crate) fn held_below(&self, ordinal: u64) -> Result<u64, StoreError> {
        let g = self.dir.group_ending_after(ordinal);
        let Some(group) = self.dir.groups.get(g) else {
            return Ok(self.dir.total);
        };
        let inside = ordinal.saturating_sub(group.f.first);
        if inside == 0 || group.f.step.is_some() || (by_facts() && group.f.gaps == 0) {
            // chunks of one count each start where the one before ends, or no gap among them: every ordinal from
            // the group's first is held
            return Ok(group.items_before + inside);
        }
        let o = self.open(g)?;
        let k = o.entries.partition_point(|e| e.end_item() <= ordinal);
        let before = o.held.get(k).copied().expect("an opened group lists the items before each entry and past them");
        let part = o.entries.get(k).map_or(0, |e| ordinal.saturating_sub(e.first_item).min(e.count));
        Ok(group.items_before + before + part)
    }

    /// The first ordinal at or after `o` a chunk holds; None past the last chunk. The group is opened only where its
    /// chunks leave ordinals out ([Facts::gaps]): one without gaps holds each ordinal from its first to its end.
    pub(crate) fn next_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        let g = self.dir.group_ending_after(o);
        let Some(group) = self.dir.groups.get(g) else {
            return Ok(None);
        };
        if o <= group.f.first || (by_facts() && group.f.gaps == 0) {
            return Ok(Some(o.max(group.f.first)));
        }
        let opened = self.open(g)?;
        let k = opened.entries.partition_point(|e| e.end_item() <= o);
        Ok(opened.entries.get(k).map(|e| e.first_item.max(o)))
    }

    /// The last ordinal below `o` a chunk holds; None when none does. The group is opened only where its chunks leave
    /// ordinals out, as in [Self::next_held].
    pub(crate) fn prev_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        let Some(q) = o.checked_sub(1) else { return Ok(None) };
        let g = self.dir.group_ending_after(q);
        if let Some(group) = self.dir.groups.get(g)
            && q >= group.f.first
        {
            if by_facts() && group.f.gaps == 0 {
                return Ok(Some(q));
            }
            let opened = self.open(g)?;
            // the first chunk ending after `q` holds it, or starts past it after one ending at or before it
            let k = opened.entries.partition_point(|e| e.end_item() <= q);
            return Ok(match opened.entries.get(k) {
                Some(e) if e.first_item <= q => Some(q),
                _ => k.checked_sub(1).and_then(|p| opened.entries.get(p)).map(|e| e.end_item() - 1),
            });
        }
        Ok(g.checked_sub(1).and_then(|p| self.dir.groups.get(p)).map(|p| p.f.end - 1))
    }

    /// The ordinals chunk `ci` holds; None past the last. Its group is opened only where its chunks hold different
    /// counts.
    #[inline]
    pub(crate) fn items_of(&self, ci: usize) -> Result<Option<Range<u64>>, StoreError> {
        let Some(g) = self.dir.group_of(ci) else { return Ok(None) };
        let group = self.dir.groups.get(g).expect("a group of the directory");
        if by_facts()
            && let Some(step) = group.f.step
        {
            let first = group.f.first + (ci - group.start) as u64 * step;
            return Ok(Some(first..first + step));
        }
        let o = self.open(g)?;
        Ok(o.entries.get(ci - group.start).map(|e| e.first_item..e.end_item()))
    }

    /// Block bytes of the chunks before chunk `ci`; all of them for `ci` past the last.
    pub(crate) fn try_bytes_before(&self, ci: usize) -> Result<u64, StoreError> {
        let Some(g) = self.dir.group_of(ci) else {
            return Ok(self.dir.bytes_end);
        };
        let group = self.dir.groups.get(g).expect("a group of the directory");
        let i = ci - group.start;
        if i == 0 {
            return Ok(group.bytes_before);
        }
        let o = self.open(g)?;
        Ok(o.entries.iter().take(i).fold(group.bytes_before, |s, e| s.saturating_add(e.at.len)))
    }
}

/// A chunk directory as an explain and a residency read it: an events track's [Directory](super::directory::Directory)
/// or a series track's [PagedView]. Reads of a series view that fail to open a group take it as holding nothing.
pub(crate) trait ChunkDir {
    fn len(&self) -> usize;
    /// Past the last item a run kept in memory dropped with its oldest pieces; 0 when none was
    fn dropped(&self) -> u64;
    /// The items a keep rule let go of with pieces behind the first one held (CORE-277): known to be gone, never lost
    fn holes(&self) -> &Gone;
    /// The largest chunk's block bytes; 0 for none
    fn largest(&self) -> u64;
    fn entry(&self, i: usize) -> Option<Entry>;
    fn held_before(&self, i: usize) -> u64;
    fn bytes_before(&self, i: usize) -> u64;
    fn gaps_in(&self, chunks: Range<usize>) -> Vec<usize>;
    fn tally(&self, chunks: Range<usize>) -> Tally;
    fn verdict(&self, i: usize) -> Verdict;
    fn first_unverified(&self, chunks: Range<usize>) -> Option<usize>;
    fn first_verified(&self, chunks: Range<usize>) -> Option<usize>;
    fn first_bad(&self, chunks: Range<usize>) -> Option<usize>;
}

impl ChunkDir for super::directory::Directory {
    fn len(&self) -> usize {
        Self::len(self)
    }
    fn dropped(&self) -> u64 {
        Self::dropped(self)
    }
    fn holes(&self) -> &Gone {
        Self::holes(self)
    }
    fn largest(&self) -> u64 {
        Self::largest(self)
    }
    fn entry(&self, i: usize) -> Option<Entry> {
        Self::entry(self, i).copied()
    }
    fn held_before(&self, i: usize) -> u64 {
        Self::held_before(self, i)
    }
    fn bytes_before(&self, i: usize) -> u64 {
        Self::bytes_before(self, i)
    }
    fn gaps_in(&self, chunks: Range<usize>) -> Vec<usize> {
        Self::gaps_in(self, chunks).collect()
    }
    fn tally(&self, chunks: Range<usize>) -> Tally {
        Self::tally(self, chunks)
    }
    fn verdict(&self, i: usize) -> Verdict {
        Self::verdict(self, i)
    }
    fn first_unverified(&self, chunks: Range<usize>) -> Option<usize> {
        Self::first_unverified(self, chunks)
    }
    fn first_verified(&self, chunks: Range<usize>) -> Option<usize> {
        Self::first_verified(self, chunks)
    }
    fn first_bad(&self, chunks: Range<usize>) -> Option<usize> {
        Self::first_bad(self, chunks)
    }
}

impl ChunkDir for PagedView<'_> {
    fn len(&self) -> usize {
        self.dir.len
    }
    fn dropped(&self) -> u64 {
        self.dir.dropped
    }
    fn holes(&self) -> &Gone {
        &self.dir.holes
    }
    fn largest(&self) -> u64 {
        self.dir.largest
    }
    fn entry(&self, i: usize) -> Option<Entry> {
        self.try_entry(i).ok().flatten()
    }
    fn held_before(&self, i: usize) -> u64 {
        self.try_held_before(i).unwrap_or(0)
    }
    fn bytes_before(&self, i: usize) -> u64 {
        self.try_bytes_before(i).unwrap_or(0)
    }
    fn gaps_in(&self, chunks: Range<usize>) -> Vec<usize> {
        self.try_gaps_in(chunks).unwrap_or_default()
    }
    fn tally(&self, chunks: Range<usize>) -> Tally {
        self.try_tally(chunks).unwrap_or_default()
    }
    fn verdict(&self, i: usize) -> Verdict {
        self.try_verdict(i).unwrap_or(Verdict::Unverified)
    }
    fn first_unverified(&self, chunks: Range<usize>) -> Option<usize> {
        self.find(chunks, |c, n| c.known == n, |v| v == Verdict::Unverified).ok().flatten()
    }
    fn first_verified(&self, chunks: Range<usize>) -> Option<usize> {
        self.find(chunks, |c, _| c.known == 0, |v| v != Verdict::Unverified).ok().flatten()
    }
    fn first_bad(&self, chunks: Range<usize>) -> Option<usize> {
        self.try_first_bad(chunks).ok().flatten()
    }
}

/// A page of chunks found by a series directory's first build, with the items its chunks may hold.
struct PageSpan {
    first: u64,
    end: u64,
    at: PageAt,
}

/// `spans` joined into groups where their items overlap: their pages, each group's in order of first item, and where
/// each group's pages end among them. Two lists however many groups.
fn join_spans(mut spans: Vec<PageSpan>) -> (Vec<PageAt>, Vec<usize>) {
    spans.sort_by_key(|s| s.first);
    let mut pages = Vec::with_capacity(spans.len());
    let mut ends: Vec<usize> = Vec::new();
    let mut g_end = 0;
    for s in spans {
        // a page of no item still joins one holding its first item
        let end = s.end.max(s.first.saturating_add(1));
        if pages.is_empty() || s.first >= g_end {
            if !pages.is_empty() {
                ends.push(pages.len());
            }
            g_end = end;
        } else {
            g_end = g_end.max(end);
        }
        pages.push(s.at);
    }
    if !pages.is_empty() {
        ends.push(pages.len());
    }
    (pages, ends)
}

impl<P: PieceSources> ChainReader<P> {
    /// The chunk directory of track `track`, see the [module docs](self), made at its first ask and kept. A group's
    /// facts come from its page rows where they say them ([group_facts]); the pages of other groups are read once.
    /// After a refresh changed the track's chunks, or a page was found bad, the groups of the pages it kept are taken
    /// again, those of chunks held whole while their list keeps its stamp, those of a page found bad read again.
    pub(crate) fn paged_dir(&self, track: TrackId) -> Result<Arc<PagedDir>, StoreError> {
        let lock = || self.paged_dirs.held("no panic holds the paged directories");
        let list = self.paged.get(&track.0);
        let bad_pages = self.bad_pages(track);
        let prior = match lock().get(&track) {
            Some(DirKept::Current(d)) if d.bad_pages == bad_pages => return Ok(Arc::clone(d)),
            Some(DirKept::Current(d) | DirKept::Stale(d)) => Some(Arc::clone(d)),
            None => None,
        };
        let pieces = list.map(|l| l.pieces()).unwrap_or_default();
        let held_pages = self.chunks.get(&track.0).map_or(0, |h| h.len() / HELD_PAGE + 2);
        let mut spans = Vec::with_capacity(pieces.iter().map(|pp| pp.pages.len()).sum::<usize>() + held_pages);
        for pp in pieces {
            for (k, page) in pp.pages.iter().enumerate() {
                let at = PageAt::Paged { piece: pp.piece, k };
                spans.push(PageSpan {
                    first: page.row.first_item.get(),
                    end: page.row.end_item.get(),
                    at,
                });
            }
        }
        let held = self.chunks.get(&track.0);
        let held_stamp = held.map_or(0, Held::stamp);
        if let Some(held) = held {
            held_spans(held, &mut spans);
        }
        // the groups the build before found, by pages: the same pages hold the same chunks, those held whole while the
        // list keeps its stamp, a page found bad since read again
        let before = prior.as_deref().map(|d| (d, d.groups.as_slice()));
        let held_same = prior.as_ref().is_some_and(|d| d.held_stamp == held_stamp);
        let bad = self.bad_pages.held("no panic holds the bad pages");
        let same = |p: &PageAt| match *p {
            PageAt::Paged { piece, k } => !bad.contains(&(track.0, piece, k)),
            PageAt::Held { .. } => held_same,
        };
        let mut reused: Vec<(&[PageAt], &Group)> = before
            .into_iter()
            .flat_map(|(d, groups)| groups.iter().map(move |g| (d.pages_of(g), g)))
            .filter(|(pages, _)| pages.iter().all(same))
            .collect();
        drop(bad);
        reused.sort_unstable_by(|a, b| a.0.cmp(b.0));
        let (pages, ends) = join_spans(spans);
        let mut groups = Vec::with_capacity(ends.len());
        let mut from = 0;
        for end in ends {
            let at = from..end;
            from = end;
            let group = pages.get(at.clone()).expect("join_spans ends groups within its pages");
            if let Ok(i) = reused.binary_search_by(|(p, _)| (*p).cmp(group)) {
                let (_, g) = reused.get(i).expect("binary_search finds a group of the list");
                groups.push((at, g.f));
                continue;
            }
            if let Some(f) = self.group_facts(track, group) {
                groups.push((at, f));
                continue;
            }
            let chunks = self.pass_chunks(track, group)?;
            let o = open_group(chunks, |c| self.entry(c));
            groups.push((at, Facts::of(&o)));
        }
        let verdicts = self.verdicts.track_in(self.run, self.generation, track);
        let dropped = self.dropped_end(track).map_or(0, |(end, _)| end);
        let mut d = PagedDir::new(verdicts, pages, groups.into_iter(), self.pruned, dropped);
        if !self.is_series(track) {
            d.keep_groups();
        }
        d.holes = self.holes(track);
        d.held_stamp = held_stamp;
        d.bad_pages = bad_pages;
        let d = Arc::new(d);
        let mut kept = lock();
        // two threads may build at once: the first one kept stays
        if let Some(DirKept::Current(first)) = kept.get(&track)
            && first.bad_pages == bad_pages
            && prior.as_ref().is_none_or(|p| !Arc::ptr_eq(p, first))
        {
            return Ok(Arc::clone(first));
        }
        kept.insert(track, DirKept::Current(Arc::clone(&d)));
        Ok(d)
    }

    /// The facts of the group of `pages` of track `track` from their rows alone, None where they don't say
    /// them: a page of chunks held whole, a page found bad, a row that states no facts or entries of several track
    /// numbers, copies, an end, or pages whose items overlap ([KeptFacts::push_row]). A page of a number the reader
    /// doesn't take adds nothing.
    fn group_facts(&self, track: TrackId, pages: &[PageAt]) -> Option<Facts> {
        let list = self.paged.get(&track.0)?;
        let bad = self.bad_pages.held("no panic holds the bad pages");
        let mut k = KeptFacts::NONE;
        let mut first = None;
        let mut ticks = Ticks::default();
        for at in pages {
            let PageAt::Paged { piece, k: n } = *at else { return None };
            let pp = list.piece(piece)?;
            let page = pp.pages.get(n)?;
            // a page of entries a reader doesn't take lists none of them ([super::chunk_list::page_refs])
            if !pp.takes(page.row.number?) || !is_chunk(page.key.kind) {
                continue;
            }
            if bad.contains(&(track.0, piece, n)) || !k.push_row(&page.row) {
                return None;
            }
            // pages by first item, each with every entry kept: the first that keeps one starts the group
            if page.row.kept.is_some_and(|p| p.kept > 0) {
                first.get_or_insert(page.row.first_item.get());
                ticks = ticks.with(page.row.first_tick, page.row.last_tick, page.row.latest_end);
            }
        }
        Facts::of_kept(&k, first.unwrap_or(0), ticks)
    }

    /// Ask for those of `pages` of track `track` that are pages of its index.
    fn ask_paged(&self, track: TrackId, pages: &[PageAt]) -> Together {
        let list = self.paged.get(&track.0);
        self.ask_pages(pages.iter().filter_map(|at| match *at {
            PageAt::Paged { piece, k } => {
                let pp = list?.piece(piece)?;
                Some((pp, pp.pages.get(k)?))
            }
            PageAt::Held { .. } => None,
        }))
    }

    /// The chunks of `pages` of series track `track`, read for a directory's build, in any order: each page read once,
    /// past the page cache.
    fn pass_chunks(&self, track: TrackId, pages: &[PageAt]) -> Result<Vec<ChunkRef>, StoreError> {
        let mut chunks = Vec::new();
        let _asked = self.ask_paged(track, pages);
        for at in pages {
            let PageAt::Paged { piece, k } = *at else {
                chunks.extend(self.held_in(track, at));
                continue;
            };
            let Some(pp) = self.paged.get(&track.0).and_then(|l| l.piece(piece)) else {
                debug_assert!(false, "a directory's pages are those of the track's list");
                continue;
            };
            let src = self.sources.open(pp.source)?;
            match self.read_page(&src, pp, k)? {
                Ok(e) => super::chunk_list::page_refs(pp, &e, &mut chunks),
                Err(d) => self.chunk_page_failed((track.0, piece, k), d),
            }
        }
        Ok(chunks)
    }

    /// The chunks of `pages` of track `track`, in any order: paged ones through the reader's page cache; and the
    /// damage of the first page that doesn't read, which lists none.
    pub(super) fn group_chunks(&self, track: TrackId, pages: &[PageAt]) -> Result<(Vec<ChunkRef>, Option<Damage>), StoreError> {
        let mut chunks = Vec::new();
        let mut bad = None;
        let _asked = self.ask_paged(track, pages);
        for at in pages {
            let PageAt::Paged { piece, k } = *at else {
                chunks.extend(self.held_in(track, at));
                continue;
            };
            let list = self.paged.get(&track.0);
            let Some((list, n)) = list.and_then(|l| Some((l, l.position(piece)?))) else {
                debug_assert!(false, "a directory's pages are those of the track's list");
                continue;
            };
            let d = self.page_chunks_to(track.0, list, (n, k), &|_| true, &mut chunks)?;
            bad = bad.or(d);
        }
        Ok((chunks, bad))
    }

    /// The chunks of track `track` held whole that page `at` stands for.
    fn held_in(&self, track: TrackId, at: &PageAt) -> impl Iterator<Item = ChunkRef> + '_ {
        let places = match *at {
            PageAt::Held { from, to } => from..to,
            PageAt::Paged { .. } => 0..0,
        };
        let held = self.chunks.get(&track.0);
        let range = held.map_or(0..0, |h| {
            let at = |p: u64| usize::try_from(p.saturating_sub(h.dropped())).unwrap_or(usize::MAX);
            at(places.start)..at(places.end)
        });
        held.map(move |h| h.iter_in(range)).into_iter().flatten().copied()
    }

    /// Track `track`'s chunks or summary blocks changed (a refresh): its whole list and summary blocks are listed
    /// again on their next ask, its directory made again, taking the groups of the pages kept unread.
    pub(super) fn chunks_changed(&mut self, track: TrackId) {
        if let Some(list) = self.paged.get_mut(&track.0) {
            list.changed();
        }
        self.paged_dir_stale(track);
    }

    /// [Self::chunks_changed] for a track whose held chunks and summary blocks only grew, from item `from` on: its
    /// paged lists listed already take them in place.
    pub(super) fn chunks_grew(&mut self, track: TrackId, from: u64) {
        if let Some(list) = self.paged.get_mut(&track.0) {
            let summaries = |level: u8| self.summaries.get(&(track.0, level));
            let listed = list.grew(from, self.chunks.get(&track.0), summaries);
            self.work.listed(listed);
        }
        self.paged_dir_stale(track);
    }

    /// Mark the paged directory of `track` stale: the next read makes it again from the one kept.
    fn paged_dir_stale(&mut self, track: TrackId) {
        let dirs = self.paged_dirs.get_mut().expect("no panic holds the paged directories");
        if let Some(kept) = dirs.get_mut(&track)
            && let DirKept::Current(d) = kept
        {
            *kept = DirKept::Stale(Arc::clone(d));
        }
    }
}

/// The pages of chunks `held`, added to `spans`: [HELD_PAGE] chunks each by place counted with those the list dropped
/// at its start, so a page stays the same while the list keeps its stamp and the chunks before it go.
fn held_spans(held: &Held<ChunkRef>, spans: &mut Vec<PageSpan>) {
    let page = HELD_PAGE as u64;
    let (base, end) = (held.dropped(), held.dropped() + held.len() as u64);
    let mut from = base;
    while from < end {
        let to = (from / page + 1).saturating_mul(page).min(end);
        let at = |p: u64| usize::try_from(p - base).expect("a place of the list");
        let chunks = held.iter_in(at(from)..at(to));
        spans.push(PageSpan {
            first: held.get(at(from)).map_or(u64::MAX, |c| c.first_item),
            end: chunks.map(ChunkRef::end_item).max().unwrap_or(0),
            at: PageAt::Held { from, to },
        });
        from = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::directory::Place;

    fn chunk(piece: usize, first_item: u64, count: u64) -> ChunkRef {
        ChunkRef {
            piece,
            offset: first_item,
            len: 10,
            first_item,
            count,
            first_tick: first_item.cast_signed(),
            last_tick: (first_item + count).cast_signed(),
            latest_end: (first_item + count).cast_signed(),
            range: None,
            relation_break: false,
            grid_start: false,
        }
    }

    fn entry(c: &ChunkRef) -> Entry {
        Entry {
            at: Place { source: 0, offset: c.offset, len: u64::from(c.len) },
            first_item: c.first_item,
            count: c.count,
            first_tick: c.first_tick,
            last_tick: c.last_tick,
            latest_end: c.latest_end,
        }
    }

    /// A group lists as an open does: one chunk per first item, the first in chain order; a copy inside a chunk kept
    /// passed over; an entry that can't be ends it.
    #[test]
    fn a_group_lists_as_an_open() {
        let mut bad = chunk(0, 40, 4);
        bad.last_tick = bad.first_tick - 1;
        let o = open_group(
            vec![
                chunk(1, 10, 5),
                chunk(0, 10, 4),
                chunk(0, 0, 10),
                chunk(0, 12, 2),
                chunk(0, 20, 4),
                bad,
                chunk(0, 50, 1),
            ],
            entry,
        );
        let kept: Vec<(usize, u64, u64)> = o.refs.iter().map(|c| (c.piece, c.first_item, c.count)).collect();
        assert_eq!(kept, vec![(0, 0, 10), (0, 10, 4), (0, 20, 4)]);
        assert!(o.copies, "the chunk at 12 was passed over");
        assert_eq!(o.damaged.and_then(|d| d.ordinals).map(|r| r.first), Some(40));
        let f = Facts::of(&o);
        assert_eq!((f.count, f.first, f.end, f.items, f.bytes, f.step), (3, 0, 24, 18, 30, None));
        assert_eq!(f.gaps, 1);
    }

    /// A chunk written again (CORE-252) is listed in place of its first: the later of two entries that say the same.
    /// One that differs in anything is passed over, the first kept.
    #[test]
    fn a_chunk_written_again_is_listed_in_place_of_its_first() {
        let differing = |change: fn(&mut ChunkRef)| {
            let mut c = chunk(2, 20, 4);
            change(&mut c);
            c
        };
        for change in [
            (|c| c.count += 1) as fn(&mut ChunkRef),
            |c| c.first_tick -= 1,
            |c| c.last_tick += 1,
            |c| c.latest_end += 1,
            |c| c.len += 1,
            |c| c.range = Some((0, 1)),
            |c| c.relation_break = !c.relation_break,
        ] {
            let chunks = vec![
                chunk(0, 0, 10),
                chunk(0, 10, 4),
                chunk(0, 20, 4),
                chunk(2, 0, 10),
                chunk(1, 0, 10),
                differing(change),
            ];
            let o = open_group(chunks, entry);
            let kept: Vec<(usize, u64, u64)> = o.refs.iter().map(|c| (c.piece, c.first_item, c.count)).collect();
            assert_eq!(kept, vec![(2, 0, 10), (0, 10, 4), (0, 20, 4)]);
        }
    }

    /// The index entry of chunk `c`, of track number 1.
    fn index_entry(c: &ChunkRef) -> ww_tape::index::IndexEntry {
        ww_tape::index::IndexEntry {
            offset: c.offset,
            len: c.len,
            kind: ww_tape::BlockKind::Series,
            level: 0,
            tree: 0,
            track_id: ww_tape::TrackId::new(7),
            number: 1,
            second: 0,
            first_item: ww_tape::ItemNum::new(c.first_item),
            count: c.count,
            first_tick: c.first_tick,
            last_tick: c.last_tick,
            latest_end: c.latest_end,
            repeat: false,
            relation_break: false,
            grid_start: false,
            unit: ww_tape::UnitHash::NONE,
            unhashed: true,
            range: None,
            tile: None,
            key: None,
            deleted: false,
        }
    }

    /// The facts the rows of a page state of its chunks are those its chunks listed add up to: even ones, gaps, a
    /// start past 0, uneven sizes; none where a copy or an end would need the entries. Fails with a row's facts taken
    /// other than as a group lists its chunks.
    #[test]
    fn row_facts_are_those_of_the_chunks_listed() {
        let mut uneven = vec![chunk(0, 0, 4), chunk(0, 4, 6), chunk(0, 10, 4)];
        for c in &mut uneven {
            c.len = 7 + c.count as u32;
        }
        let cases = [
            (0..4).map(|i| chunk(0, i * 5, 5)).collect::<Vec<_>>(),
            vec![chunk(0, 3, 5), chunk(0, 8, 5), chunk(0, 20, 5), chunk(0, 30, 2)],
            uneven,
            Vec::new(),
        ];
        for (n, chunks) in cases.into_iter().enumerate() {
            let entries: Vec<_> = chunks.iter().map(index_entry).collect();
            let k = KeptFacts::of_entries(&entries);
            let first = chunks.first().map_or(0, |c| c.first_item);
            let ticks = chunks.iter().fold(Ticks::default(), |t, c| t.with(c.first_tick, c.last_tick, c.latest_end));
            assert_eq!(Facts::of_kept(&k, first, ticks), Some(Facts::of(&open_group(chunks, entry))), "case {n}");
        }
        let copy = [chunk(0, 0, 10), chunk(0, 5, 2)].map(|c| index_entry(&c));
        assert_eq!(Facts::of_kept(&KeptFacts::of_entries(&copy), 0, Ticks::default()), None, "a copy needs the entries");
        let mut bad = chunk(0, 10, 2);
        bad.last_tick = -1;
        let ended = [chunk(0, 0, 10), bad].map(|c| index_entry(&c));
        assert_eq!(
            Facts::of_kept(&KeptFacts::of_entries(&ended), 0, Ticks::default()),
            None,
            "an end needs the entries"
        );
    }

    /// Groups join pages that overlap; the directory counts and finds chunks across groups, by division where they are
    /// even, and ends at the first group with an entry that can't be.
    #[test]
    fn groups_join_overlapping_pages() {
        let span = |first, end, k| PageSpan { first, end, at: PageAt::Paged { piece: 0, k } };
        let (pages, ends) = join_spans(vec![span(20, 30, 2), span(0, 10, 0), span(5, 12, 1), span(30, 40, 3)]);
        let ks: Vec<usize> = pages.iter().map(|p| if let PageAt::Paged { k, .. } = p { *k } else { 99 }).collect();
        assert_eq!((ks, ends), (vec![0, 1, 2, 3], vec![2, 3, 4]));
        let even = Facts::of(&open_group((0..4).map(|i| chunk(0, i * 5, 5)).collect(), entry));
        assert_eq!(even.step, Some(5));
        let later = Facts::of(&open_group(vec![chunk(0, 30, 5)], entry));
        let mut bad = chunk(0, 50, 1);
        bad.last_tick = -1;
        let ended = Facts::of(&open_group(vec![chunk(0, 40, 2), bad], entry));
        let after = Facts::of(&open_group(vec![chunk(0, 60, 2)], entry));
        let table = crate::verdicts::VerdictTable::new();
        let v = table.track(eventfull_core::RunId { record: [1; 16], nonce: 0 }, TrackId(1));
        let d = PagedDir::new(v, Vec::new(), [even, later, ended, after].map(|f| (0..0, f)).into_iter(), false, 0);
        assert_eq!((d.len, d.total, d.bytes()), (6, 27, 60), "the list ends at the entry that can't be");
        let leads: Vec<usize> = d.groups.iter().filter(|g| g.lead_gap).map(|g| g.start).collect();
        assert_eq!(leads, vec![4, 5]);
        assert_eq!(d.group_of(4), Some(1));
        assert_eq!(d.groups_in(&(3..5)), 0..2);
    }
}
