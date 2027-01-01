//! Rows of an event lane whose items overlap (TL-199): each item's row, from the items alone.
//!
//! A track's items may overlap: a span may still last when the next item starts. A lane draws such items in rows.
//! Packed by default: walking the items in order of start, an item takes the lowest row free at its start and holds
//! it to its end; an instant frees its row at once. A decoder that gives keys ([crate::decode::Decoder::key]) gets a
//! row per key instead, in order of each key's first item, kept through the whole track.
//!
//! A [RowIndex] walks a lane's items once, in its ordinals, and keeps each item's row: an item's row depends on the
//! items before it alone, never on the window or the scale, so rows hold under pan and zoom. A walk spends at most a
//! budget of items per call ([RowIndex::set_budget]) and goes on where it stopped; a lane laid out before the walk is
//! done is laid out in one row. A packed lane is walked only once it asks for rows ([RowIndex::want]): a lane asks when
//! its own marks overlap ([super::EventLane::overlaps]), so a track without overlaps costs nothing more.
//!
//! Items of a track being written may be renumbered from its first open item on: the index keeps what it had at the
//! last sealed item and walks the open ones again from there. Where items came late (TL-388) it keeps where it stood every
//! [MARK_ITEMS] items too, and walks again from the last such place before the first item a new one moved. Another track,
//! other layers or dropped first items empty it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::ops::Range;

use eventfull_store::{LateSeen, StoreError};

use super::EventLayers;

/// Items a [RowIndex] walks per call unless given another budget: about 3 ms of a frame, packed.
pub const ROWS_WALK_DEFAULT: u64 = 1 << 15;
/// What a keyed item costs of the budget against a packed one: its key is read from its payload.
const KEYED_ITEM_COST: u64 = 4;
/// The most keys a keyed index gives a row each; the items of later keys go to the last row.
pub const KEYS_MAX: usize = 4096;
/// The most rows a packed index gives; deeper items share the last row.
pub const ROWS_MAX: u16 = 4096;
/// A key longer than this many bytes is cut to it.
pub const KEY_BYTES_MAX: usize = 256;
/// Items of one block of the row table, whose least and greatest row are kept.
const BLOCK: u64 = 64;
/// Items between the places an index on a track with late items can walk again from.
const MARK_ITEMS: u64 = 1 << 16;
/// Items of one super block.
const SUPER: u64 = BLOCK * 64;

/// Where an index stood at its last sealed item: what a walk of the open items starts from again.
#[derive(Debug, Clone, Default)]
struct Walk {
    /// The lane's ordinal of the next item to walk.
    next: u64,
    /// Items lasting at `next`: their end and row, earliest end first.
    active: BinaryHeap<Reverse<(i64, u16)>>,
    /// Rows taken before and free again, lowest first.
    free: BinaryHeap<Reverse<u16>>,
    /// Rows given so far.
    depth: u16,
    /// Keys given a row so far.
    keys: usize,
}

/// Each item's row in a lane whose items overlap; see the module docs.
#[derive(Debug, Clone)]
pub struct RowIndex {
    /// Walk the packed rows: the lane asked for them.
    wanted: bool,
    /// Rows by key, not packed.
    keyed: bool,
    /// The lane's first ordinal when the walk began.
    base: Option<u64>,
    walk: Walk,
    /// The walk at the last sealed item walked.
    sealed: Option<Walk>,
    /// The walk every [MARK_ITEMS] items, in order, on a track with late items.
    marks: Vec<Walk>,
    /// The late items walked, by layer.
    late: Vec<LateSeen>,
    /// Each walked item's row, from `base`; empty while every row is 0.
    rows: Vec<u16>,
    /// The least and the greatest row of each [BLOCK] of `rows`.
    blocks: Vec<(u16, u16)>,
    /// ... of each [SUPER] block.
    supers: Vec<(u16, u16)>,
    /// The keys in order of their rows.
    keys: Vec<String>,
    /// The row of each key.
    key_rows: BTreeMap<String, u16>,
    /// Items a call walks at most.
    budget: u64,
    /// The walk reached the lane's last item.
    done: bool,
    /// A walk reached the lane's last item once since the index was emptied: items added since are still drawn in rows,
    /// the new ones in row 0 until walked.
    reached: bool,
    /// The last walk walked items past the last sealed one: the next walks them again.
    past_sealed: bool,
    /// The last walk stopped before an item whose key is not known yet.
    waits: bool,
    /// A key's text, kept for its room.
    key: String,
}

impl Default for RowIndex {
    fn default() -> Self {
        Self {
            wanted: false,
            keyed: false,
            base: None,
            walk: Walk::default(),
            sealed: None,
            marks: Vec::new(),
            late: Vec::new(),
            rows: Vec::new(),
            blocks: Vec::new(),
            supers: Vec::new(),
            keys: Vec::new(),
            key_rows: BTreeMap::new(),
            budget: ROWS_WALK_DEFAULT,
            done: false,
            reached: false,
            past_sealed: false,
            waits: false,
            key: String::new(),
        }
    }
}

/// Whether an item has a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Keyed {
    /// It has.
    Yes,
    /// It has none.
    No,
    /// Not known yet: the walk stops before the item, and goes on from it the next time.
    Later,
}

impl From<bool> for Keyed {
    fn from(has: bool) -> Self {
        if has { Self::Yes } else { Self::No }
    }
}

/// The key of an item by its lane ordinal and flags, its text written into the string given, cleared.
pub type KeyOf<'a> = &'a dyn Fn(u64, u32, &mut String) -> Result<Keyed, StoreError>;

impl RowIndex {
    /// Asks for the packed rows: the next [Self::walk] walks the lane's items.
    pub fn want(&mut self) {
        self.wanted = true;
    }

    /// Whether the packed rows were asked for, or the rows are keyed.
    pub fn wanted(&self) -> bool {
        self.wanted || self.keyed
    }

    /// Items a walk spends at most per call; a keyed item counts as several.
    pub fn set_budget(&mut self, items: u64) {
        self.budget = items.max(1);
    }

    /// Forgets every row: another track, other layers.
    pub fn clear(&mut self) {
        let (wanted, keyed, budget) = (self.wanted, self.keyed, self.budget);
        let (rows, blocks, supers, keys) = (
            std::mem::take(&mut self.rows),
            std::mem::take(&mut self.blocks),
            std::mem::take(&mut self.supers),
            std::mem::take(&mut self.keys),
        );
        *self = Self { wanted, keyed, budget, ..Self::default() };
        // the room is kept
        self.rows = rows;
        self.rows.clear();
        self.blocks = blocks;
        self.blocks.clear();
        self.supers = supers;
        self.supers.clear();
        self.keys = keys;
        self.keys.clear();
    }

    /// Walks the lane's items `layers` on from where the last walk stopped, at most the budget; with `key`, rows by
    /// key. Answers whether every item is walked. A keyed index that loses its keys, or one given keys, starts again.
    ///
    /// # Errors
    ///
    /// The store failed a read; the index keeps what it walked before it.
    pub fn walk(&mut self, layers: EventLayers<'_, '_>, key: Option<KeyOf<'_>>) -> Result<bool, StoreError> {
        self.set_keyed(key.is_some());
        if !self.wanted() {
            return Ok(false);
        }
        let Some(first) = layers.first_ordinal() else {
            self.clear();
            return Ok(true);
        };
        if self.base.is_some_and(|b| b != first) {
            self.clear();
        }
        self.base = Some(first);
        let end = layers.end_ordinal();
        let moved = self.late_from(layers)?;
        if let Some(from) = moved {
            self.back_to(from);
        }
        let has_late = !self.late.is_empty();
        let sealed_end = sealed_end(layers)?;
        // items past the last sealed one may be renumbered: walked again from there
        if self.past_sealed || self.walk.next > end {
            self.rewind();
        }
        if self.walk.next < first {
            self.walk.next = first;
        }
        self.waits = false;
        let cost = if key.is_some() { KEYED_ITEM_COST } else { 1 };
        let mut left = self.budget.div_ceil(cost);
        for part in layers.parts() {
            let r = part.ordinals();
            if r.end <= self.walk.next {
                continue;
            }
            if left == 0 {
                break;
            }
            let from = self.walk.next.max(r.start);
            let to = r.end.min(from.saturating_add(left));
            for item in part.reads.iter_times(part.run(from)..part.run(to))? {
                let (run_ordinal, t) = item?;
                let o = part.lane(run_ordinal);
                if o == sealed_end {
                    self.sealed = Some(self.walk.clone());
                }
                if has_late && o <= sealed_end && self.marks.last().is_none_or(|m| o >= m.next + MARK_ITEMS) {
                    self.marks.push(self.walk.clone());
                }
                let row = match (t, key) {
                    // an item its layer's route places nowhere shows nowhere: row 0 keeps the walk going
                    (None, _) => 0,
                    (Some(t), Some(k)) => {
                        if let Some(row) = self.key_row((o, t.flags), k)? {
                            row
                        } else {
                            self.waits = true;
                            break;
                        }
                    }
                    (Some(t), None) => {
                        let row = self.packed_row(t.start);
                        self.walk.active.push(Reverse((t.end.max(t.start), row)));
                        row
                    }
                };
                self.set_row(o, first, row);
                self.walk.next = o + 1;
                left -= 1;
            }
            if self.walk.next < to {
                // a key to come, or fewer items than the layer said: walked again next time
                break;
            }
        }
        self.stand(sealed_end, end);
        Ok(self.done)
    }

    /// Rows by key or packed from here on; an index of the other kind starts again.
    fn set_keyed(&mut self, keyed: bool) {
        if keyed != self.keyed {
            self.keyed = keyed;
            self.clear();
        }
    }

    /// Notes where a walk stopped among items sealed up to `sealed_end` and ending at `end`.
    fn stand(&mut self, sealed_end: u64, end: u64) {
        if self.walk.next == sealed_end {
            self.sealed = Some(self.walk.clone());
        }
        self.past_sealed = self.walk.next > sealed_end;
        self.done = self.walk.next >= end;
        self.reached |= self.done;
    }

    /// The rows a host gives its items itself (TL-213): `rows` holds the row of each item in ordinals from 0, `heads`
    /// each row's head in order across. Keyed and walked to the end: no walk changes it, so every item keeps its row at
    /// every window and scale. A row past `heads` takes the last head's place; at most [KEYS_MAX] heads are kept.
    pub fn given(rows: impl IntoIterator<Item = u16>, heads: impl IntoIterator<Item = String>) -> Self {
        let mut index = Self { keyed: true, base: Some(0), ..Self::default() };
        for (k, mut h) in heads.into_iter().take(KEYS_MAX).enumerate() {
            cut(&mut h, KEY_BYTES_MAX);
            index.key_rows.insert(h.clone(), u16::try_from(k).unwrap_or(u16::MAX));
            index.keys.push(h);
        }
        let last = u16::try_from(index.keys.len().saturating_sub(1)).unwrap_or(u16::MAX);
        let mut n = 0;
        for row in rows {
            index.set_row(n, 0, row.min(last));
            n += 1;
        }
        index.walk.next = n;
        index.walk.keys = index.keys.len();
        index.walk.depth = last + 1;
        index.done = true;
        index.reached = true;
        index
    }

    /// Whether a walk reached the lane's last item and the lane draws in rows: more than one, or keyed.
    pub fn ready(&self) -> bool {
        self.reached && (self.keyed || self.walk.depth > 1)
    }

    /// Whether the last walk reached the lane's last item.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Whether the last walk stopped before an item whose key is not known yet: walking on is of no use before it is.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// Rows given: keys, or the most items lasting at once.
    pub fn rows(&self) -> u16 {
        if self.keyed {
            u16::try_from(self.keys.len()).unwrap_or(u16::MAX).max(1)
        } else {
            self.walk.depth.max(1)
        }
    }

    /// Whether rows are by key.
    pub fn keyed(&self) -> bool {
        self.keyed
    }

    /// The key of `row`; None for a packed index or a row without a key.
    pub fn key(&self, row: u16) -> Option<&str> {
        self.keys.get(usize::from(row)).map(String::as_str)
    }

    /// The row of the item at the lane's ordinal `o`; 0 for one not walked.
    pub fn row(&self, o: u64) -> u16 {
        let Some(i) = self.at(o) else { return 0 };
        self.rows.get(i).copied().unwrap_or(0)
    }

    /// The least and the greatest row of the items at the lane's `ordinals`, of those walked.
    pub fn span(&self, ordinals: &Range<u64>) -> (u16, u16) {
        let Some(base) = self.base else { return (0, 0) };
        if self.rows.is_empty() {
            return (0, 0);
        }
        let n = self.rows.len() as u64;
        let a = ordinals.start.saturating_sub(base).min(n);
        let b = ordinals.end.saturating_sub(base).min(n);
        if a >= b {
            return (0, 0);
        }
        let mut acc = (u16::MAX, 0u16);
        let mut take = |(lo, hi): (u16, u16)| acc = (acc.0.min(lo), acc.1.max(hi));
        let mut i = a;
        while i < b {
            if i % SUPER == 0 && i + SUPER <= b {
                take(self.supers.get(idx(i / SUPER)).copied().unwrap_or((0, 0)));
                i += SUPER;
            } else if i % BLOCK == 0 && i + BLOCK <= b {
                take(self.blocks.get(idx(i / BLOCK)).copied().unwrap_or((0, 0)));
                i += BLOCK;
            } else {
                let r = self.rows.get(idx(i)).copied().unwrap_or(0);
                take((r, r));
                i += 1;
            }
        }
        acc
    }

    /// The index in `rows` of the lane's ordinal `o`.
    fn at(&self, o: u64) -> Option<usize> {
        usize::try_from(o.checked_sub(self.base?)?).ok()
    }

    /// The lane's first ordinal whose item may be another one since the last walk because items came late; None where no
    /// layer has any, and where none came.
    fn late_from(&mut self, layers: EventLayers<'_, '_>) -> Result<Option<u64>, StoreError> {
        if self.late.is_empty() && layers.late().next().is_none() {
            return Ok(None);
        }
        let mut from: Option<u64> = None;
        for p in layers.parts() {
            if self.late.len() <= p.index {
                self.late.resize(p.index + 1, LateSeen::default());
            }
            let Some(seen) = self.late.get_mut(p.index) else { continue };
            if let Some(at) = seen.changed_place(p.reads.run_reads())? {
                let at = p.lane(at.clamp(p.own.start, p.own.end));
                from = Some(from.map_or(at, |f| f.min(at)));
            }
        }
        Ok(from)
    }

    /// The walk back before the lane's ordinal `o`, where it went past it.
    fn back_to(&mut self, o: u64) {
        if self.sealed.as_ref().is_some_and(|s| s.next > o) {
            self.marks.retain(|m| m.next <= o);
            self.sealed = self.marks.last().cloned();
        }
        if self.walk.next > o {
            self.rewind();
        }
    }

    /// The walk back at the last sealed item, the rows after it let go.
    fn rewind(&mut self) {
        let w = self.sealed.clone().unwrap_or_default();
        let base = self.base.unwrap_or(0);
        let kept = idx(w.next.saturating_sub(base));
        if self.rows.len() > kept {
            self.rows.truncate(kept);
            self.blocks.truncate(kept.div_ceil(idx(BLOCK)));
            self.supers.truncate(kept.div_ceil(idx(SUPER)));
            self.refresh_tail();
        }
        for k in self.keys.drain(w.keys.min(self.keys.len())..) {
            self.key_rows.remove(&k);
        }
        // the rows given stay: a lane keeps its height while a live track's open items come and go; those past the
        // checkpoint's are free again, taken lowest first as new rows would be
        let depth = self.walk.depth.max(w.depth);
        self.walk = w;
        self.walk.free.extend((self.walk.depth..depth).map(Reverse));
        self.walk.depth = depth;
        self.done = false;
        self.past_sealed = false;
    }

    /// The last block and super block again from the rows kept.
    fn refresh_tail(&mut self) {
        let n = self.rows.len() as u64;
        if !n.is_multiple_of(BLOCK) {
            let b = n / BLOCK;
            let r = self.rows.get(idx(b * BLOCK)..).unwrap_or_default();
            if let Some(x) = self.blocks.get_mut(idx(b)) {
                *x = min_max(r.iter().copied());
            }
        }
        if !n.is_multiple_of(SUPER) {
            let s = n / SUPER;
            let r = self.blocks.get(idx(s * (SUPER / BLOCK))..).unwrap_or_default();
            let m = r.iter().fold((u16::MAX, 0), |a, &(lo, hi)| (a.0.min(lo), a.1.max(hi)));
            if let Some(x) = self.supers.get_mut(idx(s)) {
                *x = m;
            }
        }
    }

    /// The lowest row free at tick `start`: rows of items ended by then freed first.
    fn packed_row(&mut self, start: i64) -> u16 {
        let w = &mut self.walk;
        while let Some(&Reverse((end, row))) = w.active.peek() {
            // an item ending where the next starts leaves its row to it
            if end > start {
                break;
            }
            w.active.pop();
            w.free.push(Reverse(row));
        }
        if let Some(Reverse(row)) = w.free.pop() {
            return row;
        }
        if w.depth >= ROWS_MAX {
            return ROWS_MAX - 1;
        }
        w.depth += 1;
        w.depth - 1
    }

    /// The row of the key of the item at `o` with `flags`: its key's, or a new one in order; items without a key
    /// share the row of the key "". None for an item whose key is not known yet.
    fn key_row(&mut self, (o, flags): (u64, u32), key: KeyOf<'_>) -> Result<Option<u16>, StoreError> {
        let mut k = std::mem::take(&mut self.key);
        k.clear();
        match key(o, flags, &mut k)? {
            Keyed::Yes => {}
            Keyed::No => k.clear(),
            Keyed::Later => {
                self.key = k;
                return Ok(None);
            }
        }
        cut(&mut k, KEY_BYTES_MAX);
        let row = match self.key_rows.get(&k) {
            Some(&r) => r,
            None if self.keys.len() < KEYS_MAX => {
                let r = u16::try_from(self.keys.len()).unwrap_or(u16::MAX);
                self.keys.push(k.clone());
                self.key_rows.insert(k.clone(), r);
                self.walk.keys = self.keys.len();
                self.walk.depth = self.walk.depth.max(r + 1);
                r
            }
            None => u16::try_from(KEYS_MAX - 1).unwrap_or(u16::MAX),
        };
        self.key = k;
        Ok(Some(row))
    }

    /// Sets the row of the lane's ordinal `o`, the next to walk; `first` the lane's first ordinal.
    fn set_row(&mut self, o: u64, first: u64, row: u16) {
        let i = o - first;
        if self.rows.is_empty() && row == 0 {
            return;
        }
        if self.rows.len() as u64 != i {
            // the first item off row 0: those before it are all on row 0
            self.rows.resize(idx(i), 0);
            self.blocks.clear();
            self.supers.clear();
            let rows = std::mem::take(&mut self.rows);
            for (k, &r) in rows.iter().enumerate() {
                self.table(k as u64, r);
            }
            self.rows = rows;
        }
        self.rows.push(row);
        self.table(i, row);
    }

    /// Takes row `row` of item `i` (an index into `rows`) into the block tables.
    fn table(&mut self, i: u64, row: u16) {
        let (b, s) = (idx(i / BLOCK), idx(i / SUPER));
        for (t, at) in [(&mut self.blocks, b), (&mut self.supers, s)] {
            match t.get_mut(at) {
                Some(x) => *x = (x.0.min(row), x.1.max(row)),
                None => t.push((row, row)),
            }
        }
    }
}

/// `n` as an index: an ordinal's offset within memory the index holds.
fn idx(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The least and the greatest of `rows`.
fn min_max(rows: impl Iterator<Item = u16>) -> (u16, u16) {
    rows.fold((u16::MAX, 0), |a, r| (a.0.min(r), a.1.max(r)))
}

/// `s` cut to at most `max` bytes, on a character's edge.
fn cut(s: &mut String, max: usize) {
    if s.len() > max {
        let mut at = max;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        s.truncate(at);
    }
}

/// The lane's ordinal past the last item of `layers` that keeps its number: the items before it change only where one comes
/// late.
///
/// # Errors
///
/// The store failed a read.
fn sealed_end(layers: EventLayers<'_, '_>) -> Result<u64, StoreError> {
    let mut end = layers.end_ordinal();
    for p in layers.parts() {
        let open = p.reads.settled_end()?.clamp(p.own.start, p.own.end);
        if open < p.own.end {
            end = end.min(p.lane(open));
        }
    }
    Ok(end)
}
