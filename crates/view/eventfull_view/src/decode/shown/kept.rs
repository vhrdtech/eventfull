//! The answers of a track's host, what is wanted of it, and what it is asked now.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use eventfull_show_api::{BATCH_BYTES_MAX, BatchItemOwned, BatchOwned, GroupBatchOwned, ITEMS_MAX, ShownItemOwned, SummaryOwned};

use super::decoder::SUMMARY_KEPT_MAX;
use super::{ShowAsk, ShowWhat, ShownType};

/// Items whose answers are kept in each of two generations. Once the newer is full it becomes the older, and the older
/// is let go. An item found in the older moves to the newer.
pub const SHOWN_KEPT_MAX: usize = 8192;
/// Items that wait for the host. A lane that wants more asks again once an answer is there.
pub const WANTED_MAX: usize = 4 * ITEMS_MAX;
/// Bytes of them.
pub const WANTED_BYTES_MAX: usize = 4 * BATCH_BYTES_MAX;

/// An item that waits for the host.
#[derive(Debug)]
pub(super) struct Wanted {
    /// What its answer is kept by.
    pub key: u64,
    pub of: Arc<ShownType>,
    pub digits: u8,
    pub item: BatchItemOwned,
}

/// What the host is asked now, by the keys its answer is kept by.
#[derive(Debug)]
pub(super) enum Under {
    Items(Vec<u64>),
    Summary(u64),
}

/// A group that waits for the host.
#[derive(Debug)]
struct WantedGroup {
    key: u64,
    of: Arc<ShownType>,
    group: GroupBatchOwned,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct Kept {
    newer: HashMap<u64, Arc<ShownItemOwned>>,
    older: HashMap<u64, Arc<ShownItemOwned>>,
    /// The summaries answered last, the newest at the end.
    summaries: VecDeque<(u64, Arc<SummaryOwned>)>,
    wanted: VecDeque<Wanted>,
    wanted_keys: HashSet<u64>,
    wanted_bytes: usize,
    /// The group under the pointer now. One the pointer left is not asked for.
    group: Option<WantedGroup>,
    under: Option<Under>,
    fault: Option<Arc<str>>,
    has_rows: bool,
}

impl Kept {
    pub(super) fn fault(&self) -> Option<Arc<str>> {
        self.fault.clone()
    }

    pub(super) fn is_asking(&self) -> bool {
        self.under.is_some()
    }

    pub(super) fn has_failed(&self) -> bool {
        self.fault.is_some()
    }

    /// Whether an answer named a row, and the lane goes by rows.
    pub(super) fn has_rows(&self) -> bool {
        self.has_rows && self.fault.is_none()
    }

    /// Ends it: nothing more is asked, and what was kept is let go.
    pub(super) fn fail(&mut self, why: &str) {
        *self = Self { fault: Some(why.into()), ..Self::default() };
    }

    /// The answer kept by `key`.
    pub(super) fn item(&mut self, key: u64) -> Option<Arc<ShownItemOwned>> {
        if let Some(shown) = self.newer.get(&key) {
            return Some(Arc::clone(shown));
        }
        let shown = self.older.remove(&key)?;
        self.insert(key, Arc::clone(&shown));
        Some(shown)
    }

    pub(super) fn summary(&self, key: u64) -> Option<Arc<SummaryOwned>> {
        self.summaries.iter().find(|(kept, _)| *kept == key).map(|(_, summary)| Arc::clone(summary))
    }

    fn insert(&mut self, key: u64, shown: Arc<ShownItemOwned>) {
        if self.newer.len() >= SHOWN_KEPT_MAX {
            std::mem::swap(&mut self.newer, &mut self.older);
            self.newer.clear();
        }
        self.newer.insert(key, shown);
    }

    /// Whether the item of `key` waits for the host, or is asked now.
    pub(super) fn waits(&self, key: u64) -> bool {
        self.wanted_keys.contains(&key) || matches!(&self.under, Some(Under::Items(keys)) if keys.contains(&key))
    }

    /// Whether an item of `bytes` more may wait.
    pub(super) fn has_room(&self, bytes: usize) -> bool {
        self.wanted.len() < WANTED_MAX && self.wanted_bytes.saturating_add(bytes) <= WANTED_BYTES_MAX
    }

    pub(super) fn want(&mut self, wanted: Wanted) {
        self.wanted_bytes = self.wanted_bytes.saturating_add(wanted.item.payload.len());
        self.wanted_keys.insert(wanted.key);
        self.wanted.push_back(wanted);
    }

    /// Wants the summary of `group`, in place of the one wanted before.
    pub(super) fn want_summary(&mut self, key: u64, of: Arc<ShownType>, group: GroupBatchOwned) {
        if !matches!(self.under, Some(Under::Summary(under)) if under == key) {
            self.group = Some(WantedGroup { key, of, group });
        }
    }

    /// What to ask the host next; nothing while it is asked, and after a failure.
    pub(super) fn next(&mut self) -> Option<ShowAsk> {
        if self.under.is_some() || self.fault.is_some() {
            return None;
        }
        if let Some(WantedGroup { key, of, group }) = self.group.take() {
            self.under = Some(Under::Summary(key));
            return Some(ShowAsk { of, what: ShowWhat::Summary(group) });
        }
        let first = self.wanted.front()?;
        let (of, digits) = (Arc::clone(&first.of), first.digits);
        let (mut keys, mut items, mut bytes) = (Vec::new(), Vec::new(), 0_usize);
        while let Some(next) = self.wanted.front() {
            let more = bytes.saturating_add(next.item.payload.len());
            // the decoders of a lane's layers have a type each
            let fits = Arc::ptr_eq(&next.of, &of) && next.digits == digits && more <= BATCH_BYTES_MAX && items.len() < ITEMS_MAX;
            let Some(taken) = self.wanted.pop_front_if(|_| fits) else { break };
            bytes = more;
            self.wanted_keys.remove(&taken.key);
            keys.push(taken.key);
            items.push(taken.item);
        }
        self.wanted_bytes = self.wanted_bytes.saturating_sub(bytes);
        self.under = Some(Under::Items(keys));
        let batch = BatchOwned { ty: of.ty.clone(), digits, items };
        Some(ShowAsk { of, what: ShowWhat::Items(batch) })
    }

    pub(super) fn take_under(&mut self) -> Option<Under> {
        self.under.take()
    }

    /// Keeps `shown`, the answers for `keys` in their order.
    pub(super) fn keep(&mut self, keys: Vec<u64>, shown: Vec<ShownItemOwned>) {
        self.has_rows |= shown.iter().any(|item| item.row.is_some());
        for (key, item) in keys.into_iter().zip(shown) {
            self.insert(key, Arc::new(item));
        }
    }

    pub(super) fn keep_summary(&mut self, key: u64, summary: SummaryOwned) {
        if self.summaries.len() >= SUMMARY_KEPT_MAX {
            self.summaries.pop_front();
        }
        self.summaries.push_back((key, Arc::new(summary)));
    }
}
