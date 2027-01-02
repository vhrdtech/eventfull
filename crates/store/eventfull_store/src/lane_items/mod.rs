//! The items of several lanes over lists of ranges, at one version of the project, each lane with a stamp ([LaneItems], CORE-288).

mod ask;
mod ranges;
mod read;
mod stamp;
mod take;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Bytes, Count, Nanos, units};

pub use ask::{ClockRanges, ItemsAsk, ItemsPage, ItemsRefused, LaneAsk, LaneEnd, LanePart, LaneRanges, LaneStamp, PageToken};

use crate::hidden::Hidden;
use crate::merge::ReadStats;
use crate::store::{Inner, Store};
use crate::sync::Mutex;
use ask::Question;
use read::{Open, Place};
use take::Taken;

/// Most lanes of one ask: more are refused ([ItemsRefused::TooManyLanes]).
pub const ASK_LANES_MAX: usize = 1024;

/// Most clocks the ranges of one ask are on: more are refused ([ItemsRefused::TooManyClocks]).
pub const ASK_CLOCKS_MAX: usize = 1024;

/// Most ranges of one ask, on all its clocks: more are refused ([ItemsRefused::TooManyRanges]).
pub const ASK_RANGES_MAX: usize = 1024;

/// How often an ask is taken again when the project changes meanwhile, before it is refused ([ItemsRefused::Moving]).
const TRIES_MAX: usize = 8;

/// What a [LaneItems] holds and gives at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneItemsLimits {
    /// Asks held for their next pages; past them the one longest unused goes.
    pub asks_held_max: Count<units::Entry, u32>,
    /// How long an ask is held after its last page was given.
    pub held: Nanos<u64>,
    /// Items and holes a page reads, those between two ranges that are left out counted too. A hole over several ranges
    /// counts once and is given once for each. 0 reads as 1.
    pub page_items_max: Count<units::Item, u32>,
    /// Bytes of a page's items and holes; a page with one item alone may have more.
    pub page_bytes_max: Bytes<u64>,
}

impl Default for LaneItemsLimits {
    /// 16 asks for 30 s, pages of 65,536 items and 4 MiB.
    fn default() -> Self {
        Self {
            asks_held_max: Count::new(16),
            held: Nanos::new(30_000_000_000),
            page_items_max: Count::new(1 << 16),
            page_bytes_max: Bytes::new(4 << 20),
        }
    }
}

/// What a [LaneItems] did so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneItemsStats {
    /// Lanes answered [LaneEnd::Same].
    pub lanes_same: u64,
    /// Lanes whose items were to be read.
    pub lanes_read: u64,
    /// Sealed chunks decoded.
    pub chunk_decodes: u64,
    /// Bytes of chunks read from files.
    pub bytes_read: Bytes<u64>,
}

/// An ask whose next pages may come.
struct HeldAsk {
    id: [u8; 16],
    taken: Arc<Taken>,
    /// The read where the page given last stopped
    open: Option<Open>,
    used: Nanos<u64>,
}

/// Answers asks for the items of lanes of one store ([Store::lane_items]); shared by any number of threads.
///
/// An application that shows tracks asks for the items of the lanes on screen, keeps them, and asks again when something
/// changed. Beside each lane it names the [LaneStamp] of what it holds: a lane that gives the same still is answered
/// [LaneEnd::Same], and no chunk of it is read. What an answer holds is what the timeline of that moment gives
/// ([Timeline::lane](crate::Timeline::lane)): layers and late items merged, and the holes told.
///
/// An answer comes in pages. All pages of one ask are of one version: the lanes are taken before the first page, and held
/// until the last one. They are held for a limited time and number of asks ([LaneItemsLimits]), as a run that a read holds
/// can't be compacted. A page of an ask no longer held is refused ([ItemsRefused::VersionGone]), and the ask is made anew.
///
/// Nothing here starts a thread or reads a clock: the application says what time it is with each call, on any clock that
/// does not go back. Asks, pages and tokens are plain data and hold nothing of the store.
///
/// A stamp is made from what was noted as the lane was taken: which runs own which ticks, the state of each run's files before
/// they were opened, how often its open items changed, what was let go of, and the chunks that reads found bad. So it is never
/// newer than the items it stands for. Equal stamps mean equal items. Different ones mean nothing: the items may be the same.
pub struct LaneItems {
    inner: Hidden<Arc<Inner>>,
    limits: LaneItemsLimits,
    /// Which handle it is: no stamp or token of another one means anything here
    nonce: u64,
    asks: AtomicU64,
    /// The ask used last is the last
    held: Hidden<Mutex<Vec<HeldAsk>>>,
    lanes_same: AtomicU64,
    lanes_read: AtomicU64,
    chunk_decodes: AtomicU64,
    bytes_read: AtomicU64,
}

impl core::fmt::Debug for LaneItems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LaneItems")
            .field("limits", &self.limits)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Store {
    /// A handle that answers asks for the items of lanes, with stamps that tell what changed ([LaneItems]). It holds the store's
    /// project open as a timeline does, and no run until an ask has more than one page.
    pub fn lane_items(&self, limits: LaneItemsLimits) -> LaneItems {
        let inner = Arc::clone(&self.inner);
        let held = Mutex::new(inner.marks().lock("lane_items.held"), Vec::new());
        LaneItems {
            inner: inner.into(),
            limits,
            nonce: crate::write::unique_nonce(),
            asks: AtomicU64::new(0),
            held: held.into(),
            lanes_same: AtomicU64::new(0),
            lanes_read: AtomicU64::new(0),
            chunk_decodes: AtomicU64::new(0),
            bytes_read: AtomicU64::new(0),
        }
    }
}

impl LaneItems {
    /// The first page of the answer to `ask`, asked at time `now`.
    ///
    /// # Errors
    ///
    /// The ask is above a limit, the project kept changing, or bytes of another PC are not here yet
    /// ([ItemsRefused::Store], [StoreError::is_away](crate::StoreError::is_away)): the same ask succeeds later.
    pub fn ask(&self, ask: &ItemsAsk, now: Nanos<u64>) -> Result<ItemsPage, ItemsRefused> {
        self.let_go_unused(now);
        let question = Question::of(ask)?;
        for _ in 0..TRIES_MAX {
            let taken = self.take(&question)?;
            let id = self.next_id();
            match self.read(&taken, id, Place::default(), None) {
                // what was taken was let go of while it was read
                Err(ItemsRefused::VersionGone) => {}
                Err(refused) => return Err(refused),
                Ok((page, open)) => {
                    if page.next.is_some() {
                        self.hold(HeldAsk { id, taken: Arc::new(taken), open, used: now });
                    }
                    return Ok(page);
                }
            }
        }
        Err(ItemsRefused::Moving)
    }

    /// The page at `token`, which the page before it gave ([ItemsPage::next]), asked at time `now`. The same token gives the
    /// same page again while its ask is held: until the last page was given, or a limit lets go of it.
    ///
    /// # Errors
    ///
    /// The ask is no longer held, or something it reads was let go of ([ItemsRefused::VersionGone]): ask anew. A token that no
    /// page gave is refused ([ItemsRefused::Token]). After [ItemsRefused::Store] the same token may succeed later.
    pub fn page(&self, token: &PageToken, now: Nanos<u64>) -> Result<ItemsPage, ItemsRefused> {
        self.let_go_unused(now);
        let (taken, open) = {
            let mut held = self.lock();
            let at = held.iter().position(|h| h.id == token.ask).ok_or(ItemsRefused::VersionGone)?;
            let mut ask = held.remove(at);
            ask.used = now;
            let found = (Arc::clone(&ask.taken), ask.open.take());
            held.push(ask);
            found
        };
        let (page, open) = self.read(&taken, token.ask, Place::of(token), open)?;
        if page.next.is_none() {
            self.let_go(|h| h.id == token.ask);
            return Ok(page);
        }
        let replaced = {
            let mut held = self.lock();
            held.iter_mut().find(|h| h.id == token.ask).map(|h| std::mem::replace(&mut h.open, open))
        };
        drop(replaced);
        Ok(page)
    }

    /// Let go of the asks unused for longer than [LaneItemsLimits::held] as of `now`. Each call of [Self::ask] and
    /// [Self::page] does so; an application whose readers may fall silent calls it from time to time.
    pub fn let_go_unused(&self, now: Nanos<u64>) {
        let held = self.limits.held.get();
        self.let_go(|h| now.get().saturating_sub(h.used.get()) > held);
    }

    /// Let go of every ask held, as before a compact: their next pages are refused.
    pub fn let_go_all(&self) {
        self.let_go(|_| true);
    }

    /// Asks held for their next pages.
    pub fn held(&self) -> usize {
        self.lock().len()
    }

    /// What it did so far.
    pub fn stats(&self) -> LaneItemsStats {
        LaneItemsStats {
            lanes_same: self.lanes_same.load(Ordering::Relaxed),
            lanes_read: self.lanes_read.load(Ordering::Relaxed),
            chunk_decodes: self.chunk_decodes.load(Ordering::Relaxed),
            bytes_read: Bytes::new(self.bytes_read.load(Ordering::Relaxed)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<HeldAsk>> {
        self.held.held("no panic holds the asks")
    }

    /// Let go of the asks `goes` names, their runs once the lock is free.
    fn let_go(&self, goes: impl FnMut(&mut HeldAsk) -> bool) {
        let gone: Vec<HeldAsk> = self.lock().extract_if(.., goes).collect();
        drop(gone);
    }

    /// Hold `ask`; the ones longest unused go past the limit.
    fn hold(&self, ask: HeldAsk) {
        let max = self.limits.asks_held_max.get() as usize;
        let gone: Vec<HeldAsk> = {
            let mut held = self.lock();
            held.push(ask);
            let over = held.len().saturating_sub(max);
            held.drain(..over).collect()
        };
        drop(gone);
    }

    /// A name no other ask of this process, and likely none of another, has.
    fn next_id(&self) -> [u8; 16] {
        let number = self.asks.fetch_add(1, Ordering::Relaxed);
        (u128::from(self.nonce) << 64 | u128::from(number)).to_le_bytes()
    }

    /// Count what a read decoded since it `told` last.
    fn count(&self, now: ReadStats, told: &mut ReadStats) {
        self.chunk_decodes.fetch_add(now.chunk_decodes - told.chunk_decodes, Ordering::Relaxed);
        self.bytes_read.fetch_add(now.bytes_read - told.bytes_read, Ordering::Relaxed);
        *told = now;
    }
}
