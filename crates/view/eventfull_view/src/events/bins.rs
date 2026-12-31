//! The view cache of bins (TL-91): an events track's items counted in bins of time, kept between frames, so a lane
//! zoomed out reads a few thousand bins instead of the store.
//!
//! A bin holds the items starting in its ticks: their count, the OR of their flags, the first and the last start
//! and the latest end, and the ordinals they span. Bins sit on a global grid of the view's clock: a level's bins are
//! `2^shift` ticks wide, bin `k` from tick `k << shift`, so the ladder of widths is fixed and levels are a factor of
//! two apart. A frame takes the level whose bins are 2 to 4 to a point ([level_shift]), so a frame between two
//! levels only joins bins. Bins are kept in tiles of [TILE_BINS] bins, sparse: a tile keeps only its bins that hold
//! items, so memory follows the items on screen, not the time they span.
//!
//! A tile is built once, when a frame first needs it, from the best source at hand:
//!
//! - the nearest finer level cached, its bins joined: zooming out costs no read; a part of the tile that level does
//!   not hold is filled from the store;
//! - else the store: where a tile holds fewer than [WALK_BELOW_ITEMS_PER_BIN] items a bin, its items are walked and
//!   counted; where more, each bin's items are found by a lower bound at its end and summarised by
//!   [JoinedReads::node] from the stored item tree, a cost per bin that holds items, not per item. Such a search still
//!   decodes the items of a bin's two end leaf blocks, so it pays only where bins hold several leaf blocks.
//!
//! Either way a bin is exact: its count, flags and extent are those of its items, whatever was read.
//!
//! A host that lays out many lanes in a frame gives each cache a build budget ([BinCache::set_budget]): building stops
//! once a request has spent it, in items walked and bins searched, and the lane draws the store's segments that frame
//! instead ([EventLane::bins_pending](super::EventLane::bins_pending)); the next request builds on where it stopped.
//!
//! Tiles a frame has not used for the cache's timeout are dropped at [BinCache::set_now], the time the host gives,
//! never the wall clock; [TILES_MAX] bounds the tiles kept. A tile whose items a later read may change is dropped
//! when the track changes: new items sorted in after the last sealed one drop the tiles reaching past its start
//! ([EventReads::open_first](eventfull_store::EventReads::open_first)), dropped first items the tiles holding them, and
//! an item that came late those that end after it (TL-388): the items after it are numbered one on. A cache serves one track on one clock:
//! another track or clock empties it, and [BinCache::clear] does when the host changes what it cannot see.

use std::ops::Range;
use std::time::Duration;

use eventfull_core::TrackId;
use eventfull_store::{EventSummary, JoinedReads, LateSeen, Segment, StoreError};
use eventfull_time::ClockKey;

/// The shift of the bins of a tile: a tile holds `1 << TILE_SHIFT` bins.
const TILE_SHIFT: u32 = 8;
/// Bins of a tile: the unit a cache builds, keeps and drops.
pub const TILE_BINS: u64 = 1 << TILE_SHIFT;
/// The most tiles a cache keeps: past it the least recently used go first.
pub const TILES_MAX: usize = 4096;
/// The widest bins, `2^SHIFT_MAX` ticks: a tile's ticks stay within an `i64`'s reach.
pub const SHIFT_MAX: u32 = 54;
/// Items a bin under which a tile is built by walking its items, else by a search per bin.
///
/// About where the two cost the same; a cache may be given another ([BinCache::with_walk_below]).
pub const WALK_BELOW_ITEMS_PER_BIN: u64 = 8192;
/// Tiles a cache drops after a frame has not used them for this long, unless the host gives another timeout.
pub const TIMEOUT_DEFAULT: Duration = Duration::from_secs(10);
/// Buffers of dropped tiles kept for new ones.
const POOL_MAX: usize = 256;
/// What a bin found by a search costs against an item walked: the search decodes the items of its end leaf blocks.
pub const SEARCH_BIN_COST: u64 = 256;

/// The items of an events track starting in one bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bin {
    /// The bin on its level's grid: its ticks are `index << shift` to `(index + 1) << shift`.
    pub index: i64,
    /// The ordinal of its first item.
    pub first: u64,
    /// The ordinal past its last item.
    pub past: u64,
    /// Items in it: the ordinals it spans.
    pub count: u64,
    /// The first item's start.
    pub first_start: i64,
    /// The last item's start.
    pub last_start: i64,
    /// The latest end of its items, at least [Self::last_start].
    pub latest_end: i64,
    /// The OR of its items' flags.
    pub flags: u32,
    /// Chunks of its items no read has checked ([eventfull_store::EventSummary::unread]), summed over the summaries
    /// it was built from.
    pub unread: u32,
}

impl Bin {
    /// The items `ordinals`, summed as `n`, on no grid.
    pub(super) fn of(ordinals: Range<u64>, n: &EventSummary) -> Self {
        Self {
            index: 0,
            first: ordinals.start,
            past: ordinals.end,
            count: ordinals.end - ordinals.start,
            first_start: n.first_start,
            last_start: n.last_start,
            latest_end: n.latest_end.max(n.last_start),
            flags: n.flags,
            unread: n.unread,
        }
    }

    /// Takes in `next`, the bin after it.
    fn join(&mut self, next: &Self) {
        self.past = next.past;
        self.count += next.count;
        self.last_start = next.last_start;
        self.latest_end = self.latest_end.max(next.latest_end);
        self.flags |= next.flags;
        self.unread = self.unread.saturating_add(next.unread);
    }

    /// The bin as a segment to lay out: an item alone, or a group.
    pub(super) fn segment(&self) -> Segment {
        if self.count == 1 && self.past == self.first + 1 {
            Segment::Single {
                ordinal: self.first,
                start: self.first_start,
                end: self.latest_end,
                flags: self.flags,
            }
        } else {
            Segment::Group {
                first: self.first,
                past: self.past,
                count: self.count,
                start: self.first_start,
                end: self.latest_end,
                flags: self.flags,
                unread: self.unread,
            }
        }
    }
}

/// Adds `bin` to `out` at the grid `shift_up` levels coarser than its own: joined to the last bin when it falls in
/// the same one.
fn push_up(out: &mut Vec<Bin>, bin: &Bin, shift_up: u32) {
    let index = bin.index >> shift_up;
    match out.last_mut() {
        Some(last) if last.index == index => last.join(bin),
        _ => out.push(Bin { index, ..*bin }),
    }
}

/// The level whose bins are 2 to 4 to a point of `ticks_per_px` ticks: the largest `shift` with `2^shift` at most half
/// a point, 0 under two ticks a point.
pub fn level_shift(ticks_per_px: f64) -> u32 {
    floor_log2(ticks_per_px / 2.0)
}

/// The level whose bins are a histogram's bars: the least `shift` with `2^shift` ticks at least
/// [BIN_PX](super::BIN_PX) points of `ticks_per_px` ticks.
pub(super) fn bar_shift(ticks_per_px: f64) -> u32 {
    let least = super::BIN_PX * ticks_per_px;
    let shift = floor_log2(least);
    #[expect(clippy::cast_precision_loss, reason = "a power of two")]
    let short = ((1u64 << shift) as f64) < least;
    (shift + u32::from(short)).min(SHIFT_MAX)
}

/// The largest `s` with `2^s` at most `x`, 0 for `x` under 2, at most [SHIFT_MAX].
fn floor_log2(x: f64) -> u32 {
    if x.is_nan() || x < 2.0 {
        return 0;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a positive scale, saturated")]
    let w = x.floor() as u64;
    (u64::BITS - 1 - w.leading_zeros()).min(SHIFT_MAX)
}

/// The ticks of tile `tile` of level `shift`, `[from, to)`, as `i128` so the last tile's end has room.
fn tile_ticks(shift: u32, tile: i64) -> (i128, i128) {
    let s = shift + TILE_SHIFT;
    (i128::from(tile) << s, (i128::from(tile) + 1) << s)
}

/// One tile: its bins that hold items, in order, and when a frame last used it.
#[derive(Debug)]
struct Tile {
    index: i64,
    bins: Vec<Bin>,
    used: Duration,
    /// The request that last used it: the tiles of the request being served are never dropped for room.
    request: u64,
}

/// The tiles of one level, by index.
#[derive(Debug)]
struct Level {
    shift: u32,
    tiles: Vec<Tile>,
}

impl Level {
    fn tile(&self, index: i64) -> Option<&Tile> {
        self.tiles.binary_search_by_key(&index, |t| t.index).ok().and_then(|i| self.tiles.get(i))
    }
}

/// What the track held when the cache last looked: a change drops the tiles it may have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    first: Option<u64>,
    end: u64,
    open_first: u64,
}

/// What a cache did since it was made: tiles found kept, built and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BinStats {
    /// Tiles a frame found kept.
    pub reused: u64,
    /// Tiles built from a finer level kept, the parts it lacks from the store.
    pub compacted: u64,
    /// Tiles built by walking their items.
    pub walked: u64,
    /// Tiles built by a search per bin over the stored item tree.
    pub searched: u64,
    /// Tiles dropped: timed out, past [TILES_MAX], or changed by new data.
    pub dropped: u64,
}

/// The view cache of bins of one events track (module docs): kept by the host per lane across frames, given to
/// [layout_into](super::layout_into).
#[derive(Debug)]
pub struct BinCache {
    timeout: Duration,
    walk_below: u64,
    now: Duration,
    track: Option<(TrackId, ClockKey)>,
    stamp: Option<Stamp>,
    /// The late items its tiles count.
    late: LateSeen,
    /// Tiles reaching past this tick may hold items a later read renumbers.
    unsure_from: i64,
    /// By shift, ascending.
    levels: Vec<Level>,
    tiles: usize,
    /// Requests served, the one being served included.
    request: u64,
    pool: Vec<Vec<Bin>>,
    stats: BinStats,
    /// What the request being served may still spend on building from the store; None builds without a bound.
    budget: Option<u64>,
    /// What it spent, in items walked and bins searched at [SEARCH_BIN_COST].
    spent: u64,
}

impl Default for BinCache {
    fn default() -> Self {
        Self::new(TIMEOUT_DEFAULT)
    }
}

impl BinCache {
    /// An empty cache whose tiles go after `timeout` unused.
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            walk_below: WALK_BELOW_ITEMS_PER_BIN,
            now: Duration::ZERO,
            track: None,
            stamp: None,
            late: LateSeen::default(),
            unsure_from: i64::MIN,
            levels: Vec::new(),
            tiles: 0,
            request: 0,
            pool: Vec::new(),
            stats: BinStats::default(),
            budget: None,
            spent: 0,
        }
    }

    /// Lets the next reads spend at most `cost` on building tiles from the store, in items walked and bins searched at
    /// `SEARCH_BIN_COST`: a tile is built whole once started, none is started past the budget. None builds every tile
    /// a read needs. [Self::spent] counts from here.
    pub fn set_budget(&mut self, cost: Option<u64>) {
        self.budget = cost;
        self.spent = 0;
    }

    /// What the reads since [Self::set_budget] spent on building tiles from the store.
    pub fn spent(&self) -> u64 {
        self.spent
    }

    /// What the budget leaves to spend; None without a bound.
    pub(super) fn left(&self) -> Option<u64> {
        self.budget.map(|b| b.saturating_sub(self.spent))
    }

    /// The cache building tiles of fewer than `items_per_bin` items a bin by walking them, others by a search per bin.
    pub fn with_walk_below(mut self, items_per_bin: u64) -> Self {
        self.walk_below = items_per_bin;
        self
    }

    /// Sets the time, from any origin the host keeps fixed: tiles used later are stamped with it, and those unused for
    /// longer than the timeout are dropped.
    pub fn set_now(&mut self, now: Duration) {
        self.now = now;
        let timeout = self.timeout;
        self.drop_tiles(|_, t| now.saturating_sub(t.used) > timeout);
    }

    /// Forgets every bin: for a change the cache cannot see, as an edit of the clock map the track's ticks reach the
    /// view through.
    pub fn clear(&mut self) {
        self.drop_tiles(|_, _| true);
        self.stamp = None;
        self.late = LateSeen::default();
    }

    /// Tiles kept.
    pub fn tiles(&self) -> usize {
        self.tiles
    }

    /// The levels kept, by shift.
    pub fn levels(&self) -> impl Iterator<Item = u32> + '_ {
        self.levels.iter().map(|l| l.shift)
    }

    /// What the cache did since it was made.
    pub fn stats(&self) -> BinStats {
        self.stats
    }

    /// The bins of level `shift` that hold items starting in `ticks`, in order, into `out`, cleared: built where not
    /// kept, from the track `reads` holds on the clock `clock`. The bins at the ends hold their items outside `ticks`
    /// too.
    ///
    /// # Errors
    ///
    /// A store read failed; the bins built before it are kept.
    pub fn bins(
        &mut self,
        reads: &JoinedReads<'_>,
        clock: ClockKey,
        shift: u32,
        ticks: Range<i64>,
        out: &mut Vec<Bin>,
    ) -> Result<(), StoreError> {
        out.clear();
        let Some(shift) = self.ensure(reads, clock, shift, &ticks)? else {
            return Ok(());
        };
        out.extend(self.kept(shift, &ticks));
        Ok(())
    }

    /// The bins of level `shift` meeting `ticks`, all of whose tiles are kept.
    fn kept(&self, shift: u32, ticks: &Range<i64>) -> impl Iterator<Item = &Bin> + '_ {
        let level = self.levels.iter().find(|l| l.shift == shift);
        let (k0, k1) = (ticks.start >> shift, (ticks.end - 1) >> shift);
        let (t0, t1) = (k0 >> TILE_SHIFT, k1 >> TILE_SHIFT);
        let tiles = level.map_or(&[][..], |l| {
            let a = l.tiles.partition_point(|t| t.index < t0);
            let b = l.tiles.partition_point(|t| t.index <= t1);
            l.tiles.get(a..b).unwrap_or_default()
        });
        tiles.iter().flat_map(|t| &t.bins).filter(move |b| b.index >= k0 && b.index <= k1)
    }

    /// Lays the bins of `ticks` at `ticks_per_px` out as segments into `out`, after what it holds: the bins of the
    /// level 2 to 4 to a point ([level_shift]) are kept, and the level of 1 to 2 to a point, the largest power of two
    /// ticks at most a point, is joined from them, kept too and read. False, nothing laid out, when the budget ran out
    /// before every tile was built.
    pub(super) fn columns(
        &mut self,
        reads: &JoinedReads<'_>,
        clock: ClockKey,
        ticks: Range<i64>,
        ticks_per_px: f64,
        out: &mut Vec<Segment>,
    ) -> Result<bool, StoreError> {
        if ticks.is_empty() {
            return Ok(true);
        }
        let fine = level_shift(ticks_per_px);
        if self.ensure(reads, clock, fine, &ticks)?.is_none() {
            return Ok(false);
        }
        let Some(shift) = self.ensure(reads, clock, floor_log2(ticks_per_px).max(fine), &ticks)? else {
            return Ok(false);
        };
        out.extend(self.kept(shift, &ticks).map(Bin::segment));
        Ok(true)
    }

    /// Makes sure the tiles of level `shift` over `ticks` are kept, built where not, after dropping what the track's
    /// changes made stale; the level's shift, None for empty ticks and when the budget ran out before every tile was.
    fn ensure(&mut self, reads: &JoinedReads<'_>, clock: ClockKey, shift: u32, ticks: &Range<i64>) -> Result<Option<u32>, StoreError> {
        if ticks.is_empty() {
            return Ok(None);
        }
        let mut complete = true;
        let shift = shift.min(SHIFT_MAX);
        self.sync(reads, clock)?;
        self.request += 1;
        let li = match self.levels.binary_search_by_key(&shift, |l| l.shift) {
            Ok(i) => i,
            Err(i) => {
                self.levels.insert(i, Level { shift, tiles: Vec::new() });
                i
            }
        };
        let s = shift + TILE_SHIFT;
        for ti in (ticks.start >> s)..=((ticks.end - 1) >> s) {
            let level = self.levels.get_mut(li).expect("the level was just found");
            if let Ok(at) = level.tiles.binary_search_by_key(&ti, |t| t.index) {
                if let Some(t) = level.tiles.get_mut(at) {
                    t.used = self.now;
                    t.request = self.request;
                }
                self.stats.reused += 1;
                continue;
            }
            if self.budget.is_some_and(|b| self.spent >= b) {
                // the rest is built by a later request
                complete = false;
                continue;
            }
            let mut bins = self.pool.pop().unwrap_or_default();
            bins.clear();
            let built = self.build(reads, li, ti, &mut bins);
            if let Err(e) = built {
                self.give_back(bins);
                return Err(e);
            }
            let level = self.levels.get_mut(li).expect("the level was just found");
            let at = level.tiles.partition_point(|t| t.index < ti);
            level.tiles.insert(at, Tile { index: ti, bins, used: self.now, request: self.request });
            self.tiles += 1;
        }
        self.bound();
        Ok(complete.then_some(shift))
    }

    /// Builds tile `ti` of level `li` into `out`: from the nearest finer level kept, where it holds any of the tile,
    /// the rest from the store.
    fn build(&mut self, reads: &JoinedReads<'_>, li: usize, ti: i64, out: &mut Vec<Bin>) -> Result<(), StoreError> {
        let shift = self.levels.get(li).map_or(0, |l| l.shift);
        let finer = self
            .levels
            .get(..li)
            .unwrap_or_default()
            .iter()
            .rev()
            .find(|l| shift - l.shift <= TILE_SHIFT && !l.tiles.is_empty());
        let Some(finer) = finer else {
            let (a, b) = tile_ticks(shift, ti);
            return self.store_tile(reads, shift, (a, b), out);
        };
        let up = shift - finer.shift;
        let (f0, f1) = (ti << up, (ti + 1) << up);
        if !(f0..f1).any(|fi| finer.tile(fi).is_some()) {
            let (a, b) = tile_ticks(shift, ti);
            return self.store_tile(reads, shift, (a, b), out);
        }
        // the finer tiles of this one, those kept joined, each stretch of those missing read from the store
        let (fshift, walk_below) = (finer.shift, self.walk_below);
        let mut stats = BinStats::default();
        let mut cost = 0;
        let mut missing: Option<i64> = None;
        for fi in f0..f1 {
            match finer.tile(fi) {
                None => {
                    missing.get_or_insert(fi);
                }
                Some(t) => {
                    if let Some(m) = missing.take() {
                        let ticks = (tile_ticks(fshift, m).0, tile_ticks(fshift, fi).0);
                        cost += Self::read_store(reads, (shift, walk_below), ticks, out, &mut stats)?;
                    }
                    t.bins.iter().for_each(|b| push_up(out, b, up));
                }
            }
        }
        if let Some(m) = missing {
            cost += Self::read_store(reads, (shift, walk_below), (tile_ticks(fshift, m).0, tile_ticks(fshift, f1).0), out, &mut stats)?;
        }
        self.spent = self.spent.saturating_add(cost);
        self.stats.compacted += 1;
        Ok(())
    }

    /// Builds the bins of level `shift` over ticks `[a, b)` from the store into `out`, counted as a tile built.
    fn store_tile(&mut self, reads: &JoinedReads<'_>, shift: u32, ticks: (i128, i128), out: &mut Vec<Bin>) -> Result<(), StoreError> {
        let mut stats = BinStats::default();
        let cost = Self::read_store(reads, (shift, self.walk_below), ticks, out, &mut stats)?;
        self.spent = self.spent.saturating_add(cost);
        self.stats.walked += stats.walked;
        self.stats.searched += stats.searched;
        Ok(())
    }

    /// The bins of level `shift` over ticks `[a, b)` from the store, appended to `out`: the items walked where they are
    /// few a bin, else a search per bin. Answers the cost: the items walked, or the bins found at [SEARCH_BIN_COST].
    fn read_store(
        reads: &JoinedReads<'_>,
        (shift, walk_below): (u32, u64),
        (a, b): (i128, i128),
        out: &mut Vec<Bin>,
        stats: &mut BinStats,
    ) -> Result<u64, StoreError> {
        let (oa, ob) = (bound(reads, a)?, bound(reads, b)?);
        if oa >= ob {
            // no item: nothing to walk
            stats.walked += 1;
            return Ok(0);
        }
        let bins = u64::try_from((b - a) >> shift).unwrap_or(u64::MAX).max(1);
        if (ob - oa) / bins < walk_below {
            stats.walked += 1;
            walk(reads, shift, oa..ob, out)?;
            Ok(ob - oa)
        } else {
            stats.searched += 1;
            let before = out.len() as u64;
            search(reads, shift, oa..ob, out)?;
            Ok((out.len() as u64 - before).saturating_mul(SEARCH_BIN_COST))
        }
    }

    /// Drops the tiles the track's changes since the last look may have changed, and notes what it holds now.
    fn sync(&mut self, reads: &JoinedReads<'_>, clock: ClockKey) -> Result<(), StoreError> {
        let key = (reads.own().track(), clock);
        if self.track != Some(key) {
            self.clear();
            self.track = Some(key);
        }
        let now = Stamp {
            first: reads.own().first_ordinal(),
            end: reads.own().end_ordinal(),
            open_first: reads.own().open_first(),
        };
        if let Some(from) = self.late.changed_tick(reads) {
            self.drop_tiles(|shift, t| tile_ticks(shift, t.index).1 > i128::from(from));
        }
        if let Some(was) = self.stamp
            && was != now
        {
            match now.first {
                None => self.drop_tiles(|_, _| true),
                Some(first) if was.first != now.first => self.drop_tiles(|_, t| t.bins.first().is_some_and(|b| b.first < first)),
                Some(_) => {}
            }
            if (was.end, was.open_first) != (now.end, now.open_first) {
                let unsure = i128::from(self.unsure_from);
                self.drop_tiles(|shift, t| tile_ticks(shift, t.index).1 > unsure);
            }
        }
        if self.stamp != Some(now) {
            self.unsure_from = match now.open_first.checked_sub(1) {
                Some(last_sealed) => reads.own().start(last_sealed)?.unwrap_or(i64::MIN),
                None => i64::MIN,
            };
            self.stamp = Some(now);
        }
        Ok(())
    }

    /// Drops the tiles `stale` names, given each tile's level shift.
    fn drop_tiles(&mut self, mut stale: impl FnMut(u32, &Tile) -> bool) {
        let mut freed = 0;
        for level in &mut self.levels {
            let shift = level.shift;
            let mut i = 0;
            while let Some(t) = level.tiles.get(i) {
                if stale(shift, t) {
                    let t = level.tiles.remove(i);
                    freed += 1;
                    if self.pool.len() < POOL_MAX {
                        self.pool.push(t.bins);
                    }
                } else {
                    i += 1;
                }
            }
        }
        self.levels.retain(|l| !l.tiles.is_empty());
        self.tiles -= freed;
        self.stats.dropped += freed as u64;
    }

    /// Drops the least recently used tiles past [TILES_MAX], those of the request being served kept: a request
    /// needing more holds them until the next.
    fn bound(&mut self) {
        if self.tiles <= TILES_MAX {
            return;
        }
        let request = self.request;
        let mut ages: Vec<(Duration, u64)> = self
            .levels
            .iter()
            .flat_map(|l| &l.tiles)
            .filter(|t| t.request != request)
            .map(|t| (t.used, t.request))
            .collect();
        let excess = (self.tiles - TILES_MAX).min(ages.len());
        let Some(n) = excess.checked_sub(1) else { return };
        let (_, cut, _) = ages.select_nth_unstable(n);
        let cut = *cut;
        self.drop_tiles(|_, t| t.request != request && (t.used, t.request) <= cut);
    }

    /// Keeps `bins` for a later tile.
    fn give_back(&mut self, bins: Vec<Bin>) {
        if self.pool.len() < POOL_MAX {
            self.pool.push(bins);
        }
    }
}

/// The ordinal of the first item starting at or after tick `t`.
fn bound(reads: &JoinedReads<'_>, t: i128) -> Result<u64, StoreError> {
    match i64::try_from(t) {
        Ok(t) => reads.lower_bound(t),
        Err(_) if t > 0 => Ok(reads.end()),
        Err(_) => reads.lower_bound(i64::MIN),
    }
}

/// The bins of level `shift` over items `ordinals`, each item walked, appended to `out`.
fn walk(reads: &JoinedReads<'_>, shift: u32, ordinals: Range<u64>, out: &mut Vec<Bin>) -> Result<(), StoreError> {
    reads.scan(ordinals, false, |batch| {
        let items = batch.starts.iter().zip(batch.ends).zip(batch.flags);
        for (o, ((&start, &end), &flags)) in (batch.first..).zip(items) {
            let index = start >> shift;
            let end = end.max(start);
            match out.last_mut() {
                Some(b) if b.index == index => {
                    b.past = o + 1;
                    b.count += 1;
                    b.last_start = start;
                    b.latest_end = b.latest_end.max(end);
                    b.flags |= flags;
                }
                _ => out.push(Bin {
                    index,
                    first: o,
                    past: o + 1,
                    count: 1,
                    first_start: start,
                    last_start: start,
                    latest_end: end,
                    flags,
                    unread: 0,
                }),
            }
        }
        core::ops::ControlFlow::Continue(())
    })
}

/// The bins of level `shift` over items `ordinals`, appended to `out`: each bin's end by a lower bound, its items
/// summarised by [JoinedReads::node].
fn search(reads: &JoinedReads<'_>, shift: u32, ordinals: Range<u64>, out: &mut Vec<Bin>) -> Result<(), StoreError> {
    let mut o = ordinals.start;
    while o < ordinals.end {
        let start = match reads.start(o)? {
            Some(t) => t,
            // an ordinal no chunk holds: the next item held starts the bin
            None => match reads.node(o..ordinals.end)? {
                Some(s) => s.first_start,
                None => return Ok(()),
            },
        };
        let index = start >> shift;
        let past = bound(reads, (i128::from(index) + 1) << shift)?.clamp(o + 1, ordinals.end);
        if let Some(s) = reads.node(o..past)? {
            out.push(Bin { index, ..Bin::of(o..past, &s) });
        }
        o = past;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_has_two_to_four_bins_a_point() {
        assert_eq!(level_shift(0.5), 0);
        assert_eq!(level_shift(4.0), 1);
        assert_eq!(level_shift(7.9), 1);
        assert_eq!(level_shift(8.0), 2);
        assert_eq!(level_shift(1e30), SHIFT_MAX);
        for tpp in [3.0, 10.0, 1000.0, 123_456.7] {
            let w = f64::from(1u32 << level_shift(tpp));
            assert!(tpp / w >= 2.0 && tpp / w < 4.0, "{tpp}: {w}");
        }
    }

    #[test]
    fn negative_ticks_fall_in_the_bin_below() {
        assert_eq!(-1i64 >> 3, -1);
        assert_eq!(tile_ticks(0, -1), (-256, 0));
    }
}
