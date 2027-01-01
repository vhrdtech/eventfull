//! An [EventReads](super::EventReads)' chunk directory: a writer's or a test's, held whole and its chunks fetched by
//! the index they were given in, or a chain's, over the pages of the track's index entries (`read/paged_dir.rs`) and
//! its chunks fetched by their [ChunkRef]. Lookups of a paged directory open the groups of pages they reach, so they
//! can fail: a page that doesn't read is the damage of each lookup that reaches it.

use std::ops::Range;
use std::sync::Arc;

use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::live::{ChunkCache, ChunkKey};
use crate::marks::Marks;
use crate::read::ChunkRef;
use crate::read::check::{Copy, Fetched, Keep};
use crate::read::directory::{Directory, Entry, LeafNodes, Tally};
use crate::read::group_sums::ChunkSums;
use crate::read::paged_dir::{ChunkDir, Found, GroupPages, GroupRef, Opened, PagedDir, PagedView};
use crate::read::together::Together;
use crate::verdicts::{Answer, TrackVerdicts, Verdict, VerdictCell};

/// A gap before a chunk: the last start before it, its items' ordinals and the first start after it, where known.
pub(super) type Gap = (Option<i64>, Range<u64>, Option<i64>);

/// Fetches a copy of the bytes of the chunk named `K`.
pub(crate) type Fetch<'a, K> = Box<dyn Fn(K, Copy, Keep) -> Result<Fetched, StoreError> + Send + Sync + 'a>;

/// Reads the first `n` bytes of the block of the chunk named `K` into a buffer, the bytes it holds kept: what a read
/// of the chunk's times fetches.
pub(crate) type FetchPrefix<'a, K> = Box<dyn Fn(K, usize, &mut Vec<u8>) -> Result<(), StoreError> + Send + Sync + 'a>;

/// Asks for the times of the chunks named, all at once.
pub(crate) type AskTimes<'a, K> = Box<dyn Fn(&[K]) -> Together + Send + Sync + 'a>;

/// What is asked of chunks named `K` that may be on another PC.
pub(crate) struct AwayTimes<'a, K> {
    /// Asks for the times of the chunks named, all at once
    pub ask: AskTimes<'a, K>,
    /// The bytes a read of a chunk's times still lacks; None where they are here
    pub lacking: Box<dyn Fn(K) -> Option<u64> + Send + Sync + 'a>,
}

/// The key in a chunk cache of the chunk named `K`.
pub(crate) type KeyOf<'a, K> = Box<dyn Fn(K) -> Option<ChunkKey> + Send + Sync + 'a>;

/// How the chunks named `K` are fetched and kept.
pub(crate) struct Access<'a, K> {
    pub fetch: Fetch<'a, K>,
    /// None: the whole block is read for a chunk's times
    pub prefix: Option<FetchPrefix<'a, K>>,
    /// None: no chunk is on another PC
    pub away: Option<AwayTimes<'a, K>>,
    /// None: no chunk is kept in a cache
    pub key: Option<KeyOf<'a, K>>,
}

impl<'a, K> Access<'a, K> {
    /// Chunks fetched whole by `fetch`, kept nowhere.
    pub(crate) fn new(fetch: Fetch<'a, K>) -> Self {
        Self { fetch, prefix: None, away: None, key: None }
    }

    /// These, a chunk's times read from a prefix of its block fetched by `prefix`.
    pub(crate) fn with_prefix(mut self, prefix: FetchPrefix<'a, K>) -> Self {
        self.prefix = Some(prefix);
        self
    }

    /// These, of chunks that may be on another PC.
    pub(crate) fn with_away(mut self, away: AwayTimes<'a, K>) -> Self {
        self.away = Some(away);
        self
    }

    /// These, each chunk kept in a cache by the key `key` gives.
    pub(crate) fn with_key(mut self, key: KeyOf<'a, K>) -> Self {
        self.key = Some(key);
        self
    }
}

/// A paged directory of an events track: the groups' opener and the leaf nodes kept.
pub(crate) struct Paged<'a> {
    pub dir: Arc<PagedDir>,
    pub open: Box<dyn GroupPages + Send + Sync + 'a>,
    pub nodes: Arc<LeafNodes>,
    pub access: Access<'a, ChunkRef>,
    /// The start of the last item a run kept in memory dropped with its oldest pieces, when one was
    pub dropped_last_tick: Option<i64>,
}

/// An events track's chunk directory, see the [module docs](self).
pub(crate) enum EventDir<'a> {
    /// Chunks by the index they were given in
    Whole {
        dir: Arc<Directory>,
        access: Access<'a, usize>,
    },
    Paged(Paged<'a>),
}

/// A chunk of an [EventDir] found: its entry, and what fetches it and holds its verdict.
#[derive(Clone)]
pub(crate) struct Located<'d> {
    pub i: usize,
    pub entry: Entry,
    at: At<'d>,
}

#[derive(Clone)]
enum At<'d> {
    Whole {
        dir: &'d Directory,
        access: &'d Access<'d, usize>,
    },
    Paged {
        o: GroupRef<'d>,
        k: usize,
        access: &'d Access<'d, ChunkRef>,
    },
}

impl Located<'_> {
    /// Whether the chunk holds item `ordinal`.
    pub(crate) fn holds(&self, ordinal: u64) -> bool {
        (self.entry.first_item..self.entry.end_item()).contains(&ordinal)
    }

    /// A copy of the chunk's bytes.
    pub(crate) fn fetch(&self, copy: Copy, keep: Keep) -> Result<Fetched, StoreError> {
        match &self.at {
            At::Whole { dir, access } => (access.fetch)(dir.given(self.i), copy, keep),
            At::Paged { o, k, access } => (access.fetch)(chunk_ref(o, *k), copy, keep),
        }
    }

    /// What fetches a prefix of the chunk's block; None when its directory fetches none.
    pub(crate) fn prefix(&self) -> Option<Prefix<'_>> {
        match &self.at {
            At::Whole { dir, access } => Some(Prefix::Whole(access.prefix.as_ref()?, dir.given(self.i))),
            At::Paged { o, k, access } => Some(Prefix::Paged(access.prefix.as_ref()?, chunk_ref(o, *k))),
        }
    }

    /// The bytes a read of the chunk's times still lacks, on another PC; None where they are here or in the chunk cache
    /// `kept`.
    pub(crate) fn times_lacking(&self, kept: Option<&ChunkCache>) -> Option<u64> {
        let At::Paged { o, k, access } = &self.at else { return None };
        let away = access.away.as_ref()?;
        if kept.zip(self.key()).is_some_and(|(kept, key)| kept.holds_times(&key)) {
            return None;
        }
        (away.lacking)(chunk_ref(o, *k))
    }

    /// The chunk's key in a chunk cache; None when its directory keeps no chunk in one.
    pub(crate) fn key(&self) -> Option<ChunkKey> {
        match &self.at {
            At::Whole { dir, access } => access.key.as_ref()?(dir.given(self.i)),
            At::Paged { o, k, access } => access.key.as_ref()?(chunk_ref(o, *k)),
        }
    }

    /// The sums kept apart of the chunk's blocks of 128 items.
    pub(crate) fn group_sums(&self) -> Option<Arc<ChunkSums>> {
        match &self.at {
            At::Whole { dir, .. } => dir.group_sums(self.i),
            At::Paged { o, k, .. } => {
                let c = o.cells.get(*k)?;
                c.track().group_sums(c.number(), self.entry.first_item)
            }
        }
    }

    /// Keep `sums` as the chunk's, unless sums of it are kept.
    pub(crate) fn keep_group_sums(&self, sums: impl FnOnce() -> Option<ChunkSums>) {
        match &self.at {
            At::Whole { dir, .. } => dir.keep_group_sums(self.i, sums),
            At::Paged { o, k, .. } => {
                let Some(c) = o.cells.get(*k) else { return };
                if self.group_sums().is_none()
                    && let Some(s) = sums()
                {
                    c.track().keep_group_sums(c.number(), s);
                }
            }
        }
    }
}

/// Fetches a prefix of one chunk's block, see [Located::prefix].
pub(crate) enum Prefix<'d> {
    Whole(&'d FetchPrefix<'d, usize>, usize),
    Paged(&'d FetchPrefix<'d, ChunkRef>, ChunkRef),
}

impl Prefix<'_> {
    /// The first `n` bytes of the chunk's block into `buf`.
    pub(crate) fn fetch(&self, n: usize, buf: &mut Vec<u8>) -> Result<(), StoreError> {
        match self {
            Self::Whole(f, i) => f(*i, n, buf),
            Self::Paged(f, r) => f(*r, n, buf),
        }
    }
}

/// The ref of chunk `k` of group `o`.
fn chunk_ref(o: &Opened, k: usize) -> ChunkRef {
    *o.refs.get(k).expect("a chunk located is one of its group's")
}

impl VerdictCell for Located<'_> {
    fn marks(&self) -> Marks {
        match &self.at {
            At::Whole { dir, .. } => dir.verdicts().marks(),
            At::Paged { o, k, .. } => o.cells.get(*k).expect("an events group opened gives each chunk its cell").marks(),
        }
    }

    fn get(&self) -> Verdict {
        match &self.at {
            At::Whole { dir, .. } => dir.verdict(self.i),
            At::Paged { o, k, .. } => o.cells.get(*k).expect("an events group opened gives each chunk its cell").get(),
        }
    }

    fn advance(&self, v: Verdict) {
        match &self.at {
            At::Whole { dir, .. } => dir.record(self.i, v),
            At::Paged { o, k, .. } => o.cells.get(*k).expect("an events group opened gives each chunk its cell").advance(v),
        }
    }
}

impl EventDir<'_> {
    /// Ask another PC for the times of `chunks`, all at once; nothing for chunks of this PC.
    pub(crate) fn ask_times(&self, chunks: &[Located<'_>]) -> Together {
        let Self::Paged(Paged { access: Access { away: Some(away), .. }, .. }) = self else {
            return Together::default();
        };
        let named = chunks.iter().filter_map(|c| match &c.at {
            At::Whole { .. } => None,
            At::Paged { o, k, .. } => Some(chunk_ref(o, *k)),
        });
        (away.ask)(&named.collect::<Vec<_>>())
    }

    /// The paged directory with its opener.
    #[inline]
    fn view<'p>(p: &'p Paged<'_>) -> PagedView<'p> {
        PagedView { dir: &p.dir, open: &*p.open }
    }

    /// Chunks listed.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Whole { dir, .. } => dir.len(),
            Self::Paged(p) => p.dir.len(),
        }
    }

    /// Items of all the chunks.
    pub(crate) fn held(&self) -> u64 {
        match self {
            Self::Whole { dir, .. } => dir.held(),
            Self::Paged(p) => p.dir.held(),
        }
    }

    /// Past the last item a run kept in memory dropped with its oldest pieces; 0 when none was.
    pub(crate) fn dropped(&self) -> u64 {
        match self {
            Self::Whole { dir, .. } => dir.dropped(),
            Self::Paged(p) => p.dir.dropped(),
        }
    }

    /// The items a keep rule let go of with pieces behind the first one held.
    pub(crate) fn holes(&self) -> &Gone {
        match self {
            Self::Whole { dir, .. } => dir.holes(),
            Self::Paged(p) => p.dir.gone_between(),
        }
    }

    /// The start of the last item dropped, when one was.
    pub(crate) fn dropped_last_tick(&self) -> Option<i64> {
        match self {
            Self::Whole { dir, .. } => dir.dropped_last_tick(),
            Self::Paged(p) => p.dropped_last_tick,
        }
    }

    /// The track's verdicts.
    #[inline]
    pub(crate) fn verdicts(&self) -> &Arc<TrackVerdicts> {
        match self {
            Self::Whole { dir, .. } => dir.verdicts(),
            Self::Paged(p) => p.dir.verdicts(),
        }
    }

    /// The leaf nodes kept.
    #[inline]
    pub(crate) fn nodes(&self) -> &LeafNodes {
        match self {
            Self::Whole { dir, .. } => dir.leaf_nodes(),
            Self::Paged(p) => &p.nodes,
        }
    }

    /// The first start of the first chunk and the last start of the last; None for none: from the facts, no group
    /// opened.
    pub(crate) fn ticks(&self) -> Option<(i64, i64)> {
        match self {
            Self::Whole { dir, .. } => Some((dir.first()?.first_tick, dir.last()?.last_tick)),
            Self::Paged(p) => p.dir.ticks().map(|t| (t.first, t.last)),
        }
    }

    /// The greatest end or start of any chunk's item; None for none. A whole directory's is a pass over its entries.
    pub(crate) fn latest_end(&self) -> Option<i64> {
        match self {
            Self::Whole { dir, .. } => dir.entries_from(0).map(|(_, e)| e.latest_end.max(e.last_tick)).max(),
            Self::Paged(p) => p.dir.ticks().map(|t| t.latest_end.max(t.last)),
        }
    }

    /// The first item of the first chunk and past the last item of the last; None for none.
    pub(crate) fn items(&self) -> Option<Range<u64>> {
        match self {
            Self::Whole { dir, .. } => Some(dir.first()?.first_item..dir.last()?.end_item()),
            Self::Paged(p) => p.dir.items(),
        }
    }

    /// Chunk `i` found; None past the last.
    #[inline]
    pub(crate) fn locate(&self, i: usize) -> Result<Option<Located<'_>>, StoreError> {
        match self {
            Self::Whole { dir, access } => Ok(dir.entry(i).map(|e| Located { i, entry: *e, at: At::Whole { dir, access } })),
            Self::Paged(p) => {
                let Some((o, k)) = Self::view(p).open_at(i)? else { return Ok(None) };
                let Some(entry) = o.entries.get(k).copied() else { return Ok(None) };
                Ok(Some(Located { i, entry, at: At::Paged { o, k, access: &p.access } }))
            }
        }
    }

    /// Chunk `i`'s entry; None past the last.
    #[inline]
    pub(crate) fn entry(&self, i: usize) -> Result<Option<Entry>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.entry(i).copied()),
            Self::Paged(p) => Self::view(p).try_entry(i),
        }
    }

    /// The ordinals chunk `i` holds; None past the last. A paged directory opens its group only where its chunks hold
    /// different counts.
    #[inline]
    pub(crate) fn items_of(&self, i: usize) -> Result<Option<Range<u64>>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.entry(i).map(|e| e.first_item..e.end_item())),
            Self::Paged(p) => Self::view(p).items_of(i),
        }
    }

    /// The first ordinal at or after `o` a chunk holds; None past the last chunk. A paged directory opens a group only
    /// where its chunks leave ordinals out.
    #[inline]
    pub(crate) fn next_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.entry(dir.ending_after(o)).map(|e| e.first_item.max(o))),
            Self::Paged(p) => Self::view(p).next_held(o),
        }
    }

    /// The last ordinal below `o` a chunk holds; None when none does. A paged directory opens a group only where its
    /// chunks leave ordinals out.
    pub(crate) fn prev_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        match self {
            Self::Whole { dir, .. } => {
                let Some(q) = o.checked_sub(1) else { return Ok(None) };
                let i = dir.ending_after(q);
                Ok(match dir.entry(i) {
                    Some(e) if e.first_item <= q => Some(q),
                    _ => i.checked_sub(1).and_then(|p| dir.entry(p)).map(|e| e.end_item() - 1),
                })
            }
            Self::Paged(p) => Self::view(p).prev_held(o),
        }
    }

    /// The index of the first chunk ending after `ordinal`.
    #[inline]
    pub(crate) fn ending_after(&self, ordinal: u64) -> Result<usize, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.ending_after(ordinal)),
            Self::Paged(p) => Self::view(p).ending_after(ordinal),
        }
    }

    /// The index of the first chunk whose last start is at or after `tick`.
    #[inline]
    pub(crate) fn reaching_start(&self, tick: i64) -> Result<usize, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.reaching_start(tick)),
            Self::Paged(p) => Ok(Self::view(p).reaching_start(tick)?.0),
        }
    }

    /// The first chunk whose last start is at or after `tick`, found; None past the last. A paged directory opens one
    /// group for both.
    #[inline]
    pub(crate) fn locate_reaching_start(&self, tick: i64) -> Result<Option<Located<'_>>, StoreError> {
        match self {
            Self::Whole { dir, .. } => self.locate(dir.reaching_start(tick)),
            Self::Paged(p) => self.located_in(p, Self::view(p).reaching_start(tick)?),
        }
    }

    /// The first chunk ending after `ordinal`, found; None past the last. A paged directory opens one group for both.
    #[inline]
    pub(crate) fn locate_ending_after(&self, ordinal: u64) -> Result<Option<Located<'_>>, StoreError> {
        match self {
            Self::Whole { dir, .. } => self.locate(dir.ending_after(ordinal)),
            Self::Paged(p) => self.located_in(p, Self::view(p).ending_after_in(ordinal)?),
        }
    }

    /// The chunk `found` in `p`, from the group opened to find it where that holds it.
    #[inline]
    fn located_in<'d>(&'d self, p: &'d Paged<'_>, found: Found<'d>) -> Result<Option<Located<'d>>, StoreError> {
        match found {
            (i, Some((o, k))) => {
                let entry = *o.entries.get(k).expect("a chunk found is one of its group's");
                Ok(Some(Located { i, entry, at: At::Paged { o, k, access: &p.access } }))
            }
            (i, None) => self.locate(i),
        }
    }

    /// The index of the first chunk whose first start is at or after `tick`.
    #[inline]
    pub(crate) fn starting_from(&self, tick: i64) -> Result<usize, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.starting_from(tick)),
            Self::Paged(p) => Self::view(p).starting_from(tick),
        }
    }

    /// Items of the chunks before chunk `i`; all of them for `i` past the last.
    #[inline]
    pub(crate) fn held_before(&self, i: usize) -> Result<u64, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.held_before(i)),
            Self::Paged(p) => Self::view(p).try_held_before(i),
        }
    }

    /// Items of the chunks below item `ordinal`. A paged directory looks one group up.
    #[inline]
    pub(crate) fn held_below(&self, ordinal: u64) -> Result<u64, StoreError> {
        match self {
            Self::Whole { dir, .. } => {
                let i = dir.ending_after(ordinal);
                let part = dir.entry(i).map_or(0, |e| ordinal.saturating_sub(e.first_item).min(e.count));
                Ok(dir.held_before(i) + part)
            }
            Self::Paged(p) => Self::view(p).held_below(ordinal),
        }
    }

    /// The chunk after `c`, from `c`'s group where that holds it: a walk over chunks in order looks each group up once.
    /// None past the last.
    #[inline]
    pub(crate) fn next_located<'d>(&'d self, c: &Located<'d>) -> Result<Option<Located<'d>>, StoreError> {
        if let At::Paged { o, k, access } = &c.at
            && let Some(entry) = o.entries.get(k + 1).copied()
        {
            return Ok(Some(Located {
                i: c.i + 1,
                entry,
                at: At::Paged { o: o.clone(), k: k + 1, access },
            }));
        }
        self.locate(c.i + 1)
    }

    /// The chunks of `chunks` with ordinals no chunk holds right before them, in order.
    pub(crate) fn gaps_in(&self, chunks: Range<usize>) -> Result<Vec<usize>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.gaps_in(chunks).collect()),
            Self::Paged(p) => Self::view(p).try_gaps_in(chunks),
        }
    }

    /// Whether ordinals no chunk holds come right before chunk `i`.
    #[inline]
    pub(crate) fn gap_before(&self, i: usize) -> Result<bool, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.gaps_in(i..i + 1).len() == 1),
            Self::Paged(p) => Self::view(p).try_gap_before(i),
        }
    }

    /// Chunks of `chunks` no read checked yet.
    #[inline]
    pub(crate) fn unverified(&self, chunks: Range<usize>) -> Result<usize, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.unverified(chunks)),
            Self::Paged(p) => Ok(Self::view(p).try_tally(chunks)?.unverified),
        }
    }

    /// The first chunk of `chunks` whose verdict answers damage to a read in mode `salvage`, a pruned one aside.
    pub(crate) fn first_unreadable(&self, chunks: Range<usize>, salvage: bool) -> Result<Option<usize>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.first_unreadable(chunks, salvage)),
            Self::Paged(p) if !p.dir.verdicts().any_bad() => Ok(None),
            Self::Paged(p) if salvage => {
                Self::view(p).find(chunks, |c, _| c.damaged == 0, |v| v != Verdict::Pruned && v.answer(true) == Answer::Damage)
            }
            Self::Paged(p) => Self::view(p).find(chunks, |c, _| c.bad == 0, Verdict::is_bad),
        }
    }

    /// The first chunk of `chunks` that a read found failed, salvaged or damaged.
    pub(crate) fn first_bad(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.first_bad(chunks)),
            Self::Paged(p) => Self::view(p).try_first_bad(chunks),
        }
    }

    /// The first chunk of `chunks` no read checked whole yet.
    pub(crate) fn first_unchecked_whole(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        match self {
            Self::Whole { dir, .. } => Ok(dir.first_unchecked_whole(chunks)),
            Self::Paged(p) => Self::view(p).first_unchecked_whole(chunks),
        }
    }

    /// The first chunk of `chunks` no leaf node covers an item of for which `f` holds.
    pub(crate) fn find_nodeless(
        &self,
        chunks: Range<usize>,
        mut f: impl FnMut(usize) -> Result<bool, StoreError>,
    ) -> Result<Option<usize>, StoreError> {
        let end = chunks.end.min(self.len());
        if chunks.start >= end {
            return Ok(None);
        }
        let (Some(a), Some(b)) = (self.entry(chunks.start)?, self.entry(end - 1)?) else {
            return Ok(None);
        };
        for u in self.nodes().uncovered(a.first_item..b.end_item()) {
            let mut i = self.ending_after(u.start)?.max(chunks.start);
            while i < end {
                let Some(e) = self.entry(i)? else { break };
                if e.end_item() > u.end {
                    break;
                }
                if e.first_item >= u.start && f(i)? {
                    return Ok(Some(i));
                }
                i += 1;
            }
        }
        Ok(None)
    }
}

/// An explain and a residency read a paged directory's groups that fail to open as holding nothing.
impl ChunkDir for EventDir<'_> {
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
        match self {
            Self::Whole { dir, .. } => ChunkDir::largest(&**dir),
            Self::Paged(p) => Self::view(p).largest(),
        }
    }
    fn entry(&self, i: usize) -> Option<Entry> {
        Self::entry(self, i).ok().flatten()
    }
    fn held_before(&self, i: usize) -> u64 {
        match self {
            Self::Whole { dir, .. } => dir.held_before(i),
            Self::Paged(p) => ChunkDir::held_before(&Self::view(p), i),
        }
    }
    fn bytes_before(&self, i: usize) -> u64 {
        match self {
            Self::Whole { dir, .. } => dir.bytes_before(i),
            Self::Paged(p) => Self::view(p).bytes_before(i),
        }
    }
    fn gaps_in(&self, chunks: Range<usize>) -> Vec<usize> {
        Self::gaps_in(self, chunks).unwrap_or_default()
    }
    fn tally(&self, chunks: Range<usize>) -> Tally {
        match self {
            Self::Whole { dir, .. } => dir.tally(chunks),
            Self::Paged(p) => Self::view(p).tally(chunks),
        }
    }
    fn verdict(&self, i: usize) -> Verdict {
        match self {
            Self::Whole { dir, .. } => ChunkDir::verdict(&**dir, i),
            Self::Paged(p) => ChunkDir::verdict(&Self::view(p), i),
        }
    }
    fn first_unverified(&self, chunks: Range<usize>) -> Option<usize> {
        match self {
            Self::Whole { dir, .. } => dir.first_unverified(chunks),
            Self::Paged(p) => Self::view(p).first_unverified(chunks),
        }
    }
    fn first_verified(&self, chunks: Range<usize>) -> Option<usize> {
        match self {
            Self::Whole { dir, .. } => dir.first_verified(chunks),
            Self::Paged(p) => Self::view(p).first_verified(chunks),
        }
    }
    fn first_bad(&self, chunks: Range<usize>) -> Option<usize> {
        Self::first_bad(self, chunks).ok().flatten()
    }
}

#[cfg(test)]
impl EventDir<'_> {
    /// Chunk `i`'s entry, a chunk the test knows of.
    pub(crate) fn at(&self, i: usize) -> Entry {
        self.entry(i).expect("a lookup").expect("a chunk")
    }

    /// Chunk `i`, a chunk the test knows of.
    fn found(&self, i: usize) -> Located<'_> {
        self.locate(i).expect("a lookup").expect("a chunk")
    }

    /// Chunk `i`'s verdict.
    pub(crate) fn verdict(&self, i: usize) -> Verdict {
        self.found(i).get()
    }

    /// Move chunk `i`'s verdict forward to `v`.
    pub(crate) fn record(&self, i: usize, v: Verdict) {
        self.found(i).advance(v);
    }

    /// What a read in mode `salvage` answers of chunk `i`.
    pub(crate) fn answer(&self, i: usize, salvage: bool) -> Answer {
        self.verdict(i).answer(salvage)
    }

    /// Whether `self` and `other` are one directory.
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Whole { dir: a, .. }, Self::Whole { dir: b, .. }) => Arc::ptr_eq(a, b),
            (Self::Paged(a), Self::Paged(b)) => Arc::ptr_eq(&a.dir, &b.dir),
            _ => false,
        }
    }

    /// Each chunk's ref and entry, of a paged directory.
    pub(crate) fn listed(&self) -> Vec<(ChunkRef, Entry)> {
        (0..self.len())
            .map(|i| match self.found(i).at {
                At::Paged { o, k, .. } => (chunk_ref(&o, k), o.entries.get(k).copied().expect("a chunk of the group")),
                At::Whole { .. } => panic!("a whole directory names its chunks by index"),
            })
            .collect()
    }
}

/// A chunk a walk holds from one batch to the next, its place in the directory kept: a batch in it looks nothing up,
/// and asks its verdict each time.
pub(super) type HeldChunk<'d, T> = (Located<'d>, T);

impl super::EventReads<'_> {
    /// The chunks holding items `ordinals`, with the first found where they are it alone: one lookup for a range
    /// inside one chunk, as most of a segment's blocks are.
    pub(super) fn chunks_over(&self, ordinals: &Range<u64>) -> Result<(Range<usize>, Option<Located<'_>>), StoreError> {
        if ordinals.is_empty() {
            return Ok((0..0, None));
        }
        let i = self.dir.ending_after(ordinals.start)?;
        let last = self.dir.ending_after(ordinals.end - 1)?;
        if last == i {
            // inside one chunk: the chunk itself is the answer
            return Ok(match self.dir.locate(i)? {
                Some(c) if c.entry.first_item < ordinals.end => (i..i + 1, Some(c)),
                _ => (i..i, None),
            });
        }
        // over several chunks: the last one's ordinals, its group opened only where its chunks hold different counts
        let past = last + usize::from(self.dir.items_of(last)?.is_some_and(|e| e.start < ordinals.end));
        Ok((i..past.max(i), None))
    }

    /// Chunks holding items `ordinals` no read checked yet: the chunk's own verdict where they lie in one.
    pub(crate) fn unverified_over(&self, ordinals: &Range<u64>) -> Result<usize, StoreError> {
        match self.chunks_over(ordinals)? {
            (_, Some(c)) => Ok(usize::from(c.get() == Verdict::Unverified)),
            (chunks, None) => self.dir.unverified(chunks),
        }
    }

    /// The chunk holding item `ordinal`; None when no chunk does.
    pub(crate) fn located_of(&self, ordinal: u64) -> Result<Option<Located<'_>>, StoreError> {
        Ok(self.dir.locate_ending_after(ordinal)?.filter(|c| c.entry.first_item <= ordinal))
    }

    /// [Self::next_held](super::EventReads::next_held), looking nothing up where `held` holds `o`.
    pub(super) fn next_held_in<T>(&self, o: u64, held: Option<&HeldChunk<'_, T>>) -> Result<Option<u64>, StoreError> {
        if held.is_some_and(|(c, _)| c.holds(o)) {
            return Ok(Some(o));
        }
        self.next_held(o)
    }

    /// [Self::prev_held](super::EventReads::prev_held), looking nothing up where `held` holds the item before `o`.
    pub(super) fn prev_held_in<T>(&self, o: u64, held: Option<&HeldChunk<'_, T>>) -> Result<Option<u64>, StoreError> {
        if let Some(p) = o.checked_sub(1)
            && held.is_some_and(|(c, _)| c.holds(p))
        {
            return Ok(Some(p));
        }
        self.prev_held(o)
    }

    /// Hold the chunk holding item `ordinal`, which a chunk holds, in `chunk`, taken by `take` unless `chunk` holds it
    /// already; a chunk held answers what its verdict says now.
    pub(super) fn hold<'r, T>(
        &'r self,
        ordinal: u64,
        chunk: &mut Option<HeldChunk<'r, T>>,
        take: impl FnOnce(&Located<'r>) -> Result<T, StoreError>,
    ) -> Result<(), StoreError> {
        if let Some((c, _)) = chunk.as_ref()
            && c.holds(ordinal)
        {
            return self.readable_at(c);
        }
        let c = self.located_of(ordinal)?.expect("a held ordinal outside the open items is in a chunk");
        let t = take(&c)?;
        *chunk = Some((c, t));
        Ok(())
    }
}
