//! The numbers of an events track's items at one path, read once and kept: in blocks of [BLOCK_ITEMS] sealed items, each
//! with its least, greatest and mean, so a lane zoomed out folds blocks and never decodes an item twice.
//!
//! A store summarises when an events track's items lie, not what they hold: the first look at a long track decodes it.
//! [NumberBlocks::READ_ITEMS_MAX] bounds what one layout decodes, the rest waits for the next ones
//! ([NumberBlocks::pending]). The writer of a run does nothing for it, so a graph never slows a capture.
//!
//! The items of a run's open chunk move to other ordinals when a late one comes before them: each is kept with a hash of
//! its bytes, which are read again and decoded only where they changed.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher as _};
use std::sync::Arc;

use eventfull_store::{ItemTimes, LateSeen, StoreError};

use crate::decode::{LayerDecoders, NumberField};
use crate::events::{LayerReads, Part};

use super::fold_hash::FoldHasher;

/// Items in a block.
pub(super) const BLOCK_ITEMS: u64 = 64;
/// Blocks whose items are kept, not their summary alone.
const WHOLE_BLOCKS_MAX: usize = 8192;
/// Blocks whose summary is kept.
const BLOCKS_MAX: usize = 1 << 18;
/// Items outside a kept block kept one by one.
const SINGLE_ITEMS_MAX: usize = 1 << 16;

/// One item's number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Item {
    /// Its start in its run's ticks.
    pub start: i64,
    /// None where the item holds none at the path: an empty option, another variant.
    pub value: Option<f64>,
}

/// What a block of items holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Summary {
    /// The first and the last start, in the run's ticks.
    pub starts: (i64, i64),
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    /// The finite numbers.
    pub count: u32,
    /// Items without a finite number.
    pub empty: u32,
    /// The number of the last item; None where it has none.
    pub last: Option<f64>,
}

impl Summary {
    /// None for no items.
    fn of(items: &[Option<Item>]) -> Option<Self> {
        let held = items.iter().flatten();
        let first = held.clone().next()?;
        let last = held.clone().next_back()?;
        let mut out = Self {
            starts: (first.start, last.start),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            sum: 0.0,
            count: 0,
            empty: 0,
            last: last.value.filter(|v| v.is_finite()),
        };
        for item in held {
            match item.value.filter(|v| v.is_finite()) {
                Some(v) => {
                    out.min = out.min.min(v);
                    out.max = out.max.max(v);
                    out.sum += v;
                    out.count += 1;
                }
                None => out.empty += 1,
            }
        }
        Some(out)
    }
}

/// A block: the index of its layer and the block's number in the run.
type Key = (usize, u64);

/// A map by [Key]: every item drawn is looked up in each layout.
type ByKey<T> = HashMap<Key, T, BuildHasherDefault<FoldHasher>>;

/// The items of a block by their place in it; None for an ordinal its run lacks.
pub(super) type Items = Arc<[Option<Item>]>;

/// An item outside a kept block: the hash of what it was decoded from, and what it held.
#[derive(Debug, Clone, Copy)]
struct Single {
    hash: u64,
    item: Item,
}

/// The numbers of one field of an events track, kept by its lane from one layout to the next. Its owner empties it
/// when a layer's run or decoder changes ([Self::clear]).
#[derive(Debug, Default)]
pub struct NumberBlocks {
    summaries: ByKey<Summary>,
    items: ByKey<Items>,
    /// The late items the blocks hold, by layer; empty while none came.
    late: HashMap<usize, LateSeen>,
    /// By layer and place.
    singles: ByKey<Single>,
    /// The least and the greatest number read so far.
    known: Option<(f64, f64)>,
    /// The first range found whole, for a lane that keeps it.
    pub(super) first_range: Option<(f64, f64)>,
    /// The field and its unit, once an item held a number.
    field: Option<NumberField>,
    /// Items this layout may still decode.
    left: usize,
    pending: bool,
}

impl NumberBlocks {
    /// Items one layout decodes at most.
    pub const READ_ITEMS_MAX: usize = 2048;

    /// Lets every item go.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether the last layout left items of its window unread: the next goes on.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// The field with its unit; None until an item held a number.
    pub fn field(&self) -> Option<&NumberField> {
        self.field.as_ref()
    }

    pub(super) fn known(&self) -> Option<(f64, f64)> {
        self.known
    }

    /// Starts a layout.
    pub(super) fn begin(&mut self) {
        (self.left, self.pending) = (Self::READ_ITEMS_MAX, false);
    }

    /// The place of the run of layer `index` past the last item that keeps it; the blocks an item that came late moved let
    /// go first (TL-388).
    pub(super) fn settled_end(&mut self, index: usize, reads: LayerReads<'_, '_>) -> Result<u64, StoreError> {
        let run = reads.run_reads();
        if (run.has_late() || !self.late.is_empty())
            && let Some(from) = self.late.entry(index).or_default().changed_place(run)?
        {
            let first = from / BLOCK_ITEMS;
            self.items.retain(|(i, k), _| *i != index || *k < first);
            self.summaries.retain(|(i, k), _| *i != index || *k < first);
        }
        run.settled_end()
    }

    /// The number of the item at the run's place `o` of `reads`; None for a place the run has no item at, and where this
    /// layout may decode no more.
    pub(super) fn item(
        &mut self,
        what: (LayerDecoders<'_>, &str),
        (index, reads): (usize, LayerReads<'_, '_>),
        o: u64,
    ) -> Result<Option<Item>, StoreError> {
        if o < self.settled_end(index, reads)?
            && let Some(items) = self.items.get(&(index, o / BLOCK_ITEMS))
        {
            let at = usize::try_from(o % BLOCK_ITEMS).unwrap_or(usize::MAX);
            return Ok(items.get(at).copied().flatten());
        }
        let Some(times) = reads.run_reads().times(o)? else {
            return Ok(None);
        };
        let hash = reads.with_payload(o, |p| {
            let mut h = FoldHasher::default();
            (p, times.start, times.flags).hash(&mut h);
            h.finish()
        })?;
        let Some(hash) = hash else { return Ok(None) };
        if let Some(kept) = self.singles.get(&(index, o)).filter(|k| k.hash == hash) {
            return Ok(Some(kept.item));
        }
        if self.left == 0 {
            self.pending = true;
            return Ok(None);
        }
        self.left -= 1;
        let item = self.decode(what, (index, reads), times)?;
        if self.singles.len() >= SINGLE_ITEMS_MAX {
            self.singles.clear();
        }
        self.singles.insert((index, o), Single { hash, item });
        Ok(Some(item))
    }

    /// Decodes the item with `times`, one of `reads`.
    fn decode(
        &mut self,
        (decoders, path): (LayerDecoders<'_>, &str),
        (index, reads): (usize, LayerReads<'_, '_>),
        times: ItemTimes,
    ) -> Result<Item, StoreError> {
        let decoder = decoders.of(index);
        let found = reads.with_payload(times.ordinal, |p| match &self.field {
            Some(_) => (decoder.number(p, times.flags, path), None),
            None => decoder.number_with_unit(p, times.flags, path).map_or((None, None), |(x, f)| (Some(x), Some(f))),
        })?;
        let (value, field) = found.unwrap_or_default();
        if field.is_some() {
            self.field = field;
        }
        if let Some(v) = value.filter(|v| v.is_finite()) {
            self.known = Some(self.known.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))));
        }
        Ok(Item { start: times.start, value })
    }

    /// The summary of block `k` of `part`, read where it is not kept; None where this layout may read no more.
    pub(super) fn summary(&mut self, what: (LayerDecoders<'_>, &str), part: &Part<'_, '_>, k: u64) -> Result<Option<Summary>, StoreError> {
        if let Some(s) = self.summaries.get(&(part.index, k)) {
            return Ok(Some(*s));
        }
        Ok(self.items(what, part, k)?.and_then(|items| Summary::of(&items)))
    }

    /// The items of block `k` of `part`, read where they are not kept; None where this layout may read no more.
    pub(super) fn items(&mut self, what: (LayerDecoders<'_>, &str), part: &Part<'_, '_>, k: u64) -> Result<Option<Items>, StoreError> {
        let key = (part.index, k);
        if let Some(items) = self.items.get(&key) {
            return Ok(Some(Arc::clone(items)));
        }
        let size = usize::try_from(BLOCK_ITEMS).unwrap_or(usize::MAX);
        if self.left < size {
            self.pending = true;
            return Ok(None);
        }
        self.left -= size;
        let mut items = Vec::with_capacity(size);
        for o in k * BLOCK_ITEMS..(k + 1) * BLOCK_ITEMS {
            items.push(match part.reads.run_reads().times(o)? {
                Some(times) => Some(self.decode(what, (part.index, part.reads), times)?),
                None => None,
            });
        }
        let items: Items = items.into();
        if self.items.len() >= WHOLE_BLOCKS_MAX {
            self.items.clear();
        }
        if self.summaries.len() >= BLOCKS_MAX {
            self.summaries.clear();
        }
        self.items.insert(key, Arc::clone(&items));
        if let Some(s) = Summary::of(&items) {
            self.summaries.insert(key, s);
        }
        Ok(Some(items))
    }
}

/// A run's tick `start` of `reads` on the track's clock; None where the layer's place maps it nowhere.
pub(super) fn placed(reads: LayerReads<'_, '_>, start: i64) -> Option<i64> {
    match reads.place() {
        None => Some(start),
        Some(p) => p.times(ItemTimes { ordinal: 0, start, end: start, flags: 0 }).map(|t| t.start),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_counts_the_items_without_a_number_apart() {
        let item = |start, value| Some(Item { start, value });
        let s = Summary::of(&[item(1, Some(2.0)), item(3, None), item(5, Some(f64::NAN)), item(9, Some(4.0))]).expect("items");
        assert_eq!((s.starts, s.min, s.max, s.sum), ((1, 9), 2.0, 4.0, 6.0));
        assert_eq!((s.count, s.empty, s.last), (2, 2, Some(4.0)));
        assert_eq!(Summary::of(&[]), None);
    }

    #[test]
    fn a_block_that_ends_empty_holds_nothing_on() {
        let s = Summary::of(&[Some(Item { start: 1, value: Some(2.0) }), Some(Item { start: 2, value: None })]).expect("items");
        assert_eq!(s.last, None);
    }
}
