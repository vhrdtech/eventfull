//! A lane's item looks kept from one layout to the next: each sealed item's labels, colour category and shown place,
//! decoded from one read of its payload (TL-148).
//!
//! A lane laid out again, a frame of a drag, labels the same items again. Without these, each label, category and
//! shown place reads and decodes the item's payload anew: three reads an item a frame, a whole JPEG or video packet
//! each on a picture track. [LaneDecoder](super::LaneDecoder) with looks reads each item once and keeps what it found.
//!
//! An item is kept by its layer and its ordinal in that layer's run, and only once sealed: its ordinal and payload
//! never change then. The owner empties them when a layer's run changes ([ItemLooks::clear]). At most
//! [LOOKS_ITEMS_MAX] items are kept in each of two generations: once the newer is full it becomes the older, and the
//! older is let go. An item found in the older moves to the newer.

use std::collections::HashMap;

use eventfull_core::RunId;
use eventfull_time::Tick;

use crate::texts::{TextList, Texts};

/// Items kept in each of the two generations of an [ItemLooks].
pub const LOOKS_ITEMS_MAX: usize = 4096;

/// Where an item is: its layer, the run that holds it where it came late for the layer's own, and its ordinal in its run.
pub(crate) type LookKey = (usize, Option<RunId>, u64);

/// What one read of an item's payload gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    /// Its labels, longest first, in the generation's texts.
    pub labels: TextList,
    pub category: Option<u8>,
    pub shown_at: Option<Tick>,
}

#[derive(Debug, Default)]
struct Generation {
    looks: HashMap<LookKey, Look>,
    texts: Texts,
}

impl Generation {
    fn clear(&mut self) {
        self.looks.clear();
        self.texts.clear();
    }
}

/// A lane's item looks kept from one layout to the next, see the module docs of `decode/looks.rs`.
#[derive(Debug, Default)]
pub struct ItemLooks {
    newer: Generation,
    older: Generation,
}

impl ItemLooks {
    /// Lets every item go: a layer's run changed.
    pub fn clear(&mut self) {
        self.newer.clear();
        self.older.clear();
    }

    /// Items kept.
    pub fn len(&self) -> usize {
        self.newer.looks.len() + self.older.looks.len()
    }

    /// Whether none is kept.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Item `key`'s look and the texts its labels are in; `fill` makes it when none is kept, writing its labels as a
    /// list into the texts it is given and answering its category and shown place, or None for an item that doesn't
    /// read, which is not kept.
    pub(crate) fn get_or_fill(
        &mut self,
        key: LookKey,
        fill: impl FnOnce(&mut Texts) -> Option<(Option<u8>, Option<Tick>)>,
    ) -> Option<(Look, &Texts)> {
        if self.newer.looks.len() >= LOOKS_ITEMS_MAX {
            std::mem::swap(&mut self.newer, &mut self.older);
            self.newer.clear();
        }
        if let Some(l) = self.newer.looks.get(&key).copied() {
            return Some((l, &self.newer.texts));
        }
        let start = self.newer.texts.list_start();
        let (category, shown_at) = match self.older.looks.get(&key) {
            Some(old) => {
                for s in self.older.texts.list(old.labels) {
                    self.newer.texts.list_str(s);
                }
                (old.category, old.shown_at)
            }
            None => fill(&mut self.newer.texts)?,
        };
        let look = Look { labels: self.newer.texts.list_since(start), category, shown_at };
        self.newer.looks.insert(key, look);
        Some((look, &self.newer.texts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fills item `k` with label `k` and category `k % 7`, counting the fills.
    fn get(looks: &mut ItemLooks, k: u64, fills: &mut usize) -> (String, Option<u8>) {
        let (look, texts) = looks
            .get_or_fill((0, None, k), |t| {
                *fills += 1;
                t.list_fmt(format_args!("{k}"));
                Some((u8::try_from(k % 7).ok(), None))
            })
            .expect("filled");
        (texts.list(look.labels).collect::<Vec<_>>().concat(), look.category)
    }

    #[test]
    fn items_are_kept_over_two_generations() {
        let mut looks = ItemLooks::default();
        let mut fills = 0;
        let n = LOOKS_ITEMS_MAX as u64;
        for k in 0..n {
            get(&mut looks, k, &mut fills);
        }
        assert_eq!((fills, looks.len()), (LOOKS_ITEMS_MAX, LOOKS_ITEMS_MAX));
        // a newer generation starts; item 0 moves to it from the older, kept as it was
        assert_eq!(get(&mut looks, 0, &mut fills), ("0".to_owned(), Some(0)));
        assert_eq!(fills, LOOKS_ITEMS_MAX, "item 0 found in the older generation");
        for k in n..2 * n - 1 {
            get(&mut looks, k, &mut fills);
        }
        assert_eq!(looks.len(), 2 * LOOKS_ITEMS_MAX);
        // the newer is full again: the older, items 1 to n - 1, is let go
        assert_eq!(get(&mut looks, 1, &mut fills), ("1".to_owned(), Some(1)));
        assert_eq!(fills, 2 * LOOKS_ITEMS_MAX, "item 1 decoded again");
        assert_eq!(get(&mut looks, 0, &mut fills), ("0".to_owned(), Some(0)));
        assert_eq!(fills, 2 * LOOKS_ITEMS_MAX, "item 0 kept: it moved on");
        looks.clear();
        assert!(looks.is_empty());
    }

    #[test]
    fn an_item_that_does_not_read_is_not_kept() {
        let mut looks = ItemLooks::default();
        assert!(looks.get_or_fill((1, None, 3), |_| None).is_none());
        assert!(looks.is_empty());
    }
}
