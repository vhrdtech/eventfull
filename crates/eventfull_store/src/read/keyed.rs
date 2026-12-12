//! The keys of a keyed state track in force at a place ([ChainReader::keys_at], [ChainReader::key_at]).
//!
//! A keyed state track ([TrackRepeat::Keyed](ww_tape::TrackRepeat::Keyed)) is a state track whose records each put
//! one key's value or delete the key. Its puts are listed as a state track's are ([super::state_puts]), each with the
//! [KeyId] its index entry names, so the newest put of a key is found without reading the others. Each cut carries
//! every live key into the next piece, so a reader whose first pieces are gone (a memory run's bound dropped them)
//! still finds every key in force: the head of its first piece says whether the carry is complete.
//!
//! The put in force is a key's newest at or before the place by tick, of two at one tick the one written last, as
//! [ChainReader::state_at] picks a state track's. A put at a tick before an older put of the same key reads by its
//! tick, while a cut carries the one written last: such a key may read otherwise once the pieces before the cut are
//! gone. A carry holds the keys in force at its cut: once the pieces before the first piece held are gone, a place
//! before that cut misses the keys deleted between the place and the cut, as [ChainReader::state_at] misses the
//! puts of the pieces gone.

use std::collections::BTreeMap;

use eventfull_core::TrackId;
use eventfull_time::Tick;
use ww_tape::{ItemHash, KeyId, KeyedItem, TrackKindOwned};

use super::ChainReader;
use crate::error::StoreError;
use crate::sources::PieceSources;

/// The keys of a keyed state track in force at a place, see [ChainReader::keys_at].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeysAt {
    /// Each live key and its value, by key.
    pub keys: BTreeMap<Vec<u8>, KeyValue>,
    /// Whether no record the reader lacks can change the answer: false when a put's block doesn't read and no copy of
    /// it does, the chain has state records not known at all, or the first piece held doesn't carry every key put in
    /// the pieces before it.
    pub whole: bool,
}

/// One key of a keyed state track at a place, see [ChainReader::key_at].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyAt {
    /// The key's value in force; None when the key was never put or is deleted.
    pub value: Option<KeyValue>,
    /// Whether no record the reader lacks can change the answer, as [KeysAt::whole] says.
    pub whole: bool,
}

/// A key's value in force and the tick it was put at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    /// The tick of the put in force.
    pub start: i64,
    /// The value put.
    pub value: Vec<u8>,
}

/// The newest put read of one key, of the puts `cands` names newest first.
struct Newest {
    /// The put's tick and item; None when no put of the key reads
    put: Option<(i64, Vec<u8>)>,
    /// A put newer than the one read, not a copy of it, doesn't read
    lost: bool,
}

impl<P: PieceSources> ChainReader<P> {
    /// Every key of keyed state track `track` that starts with `prefix` (empty for all), with its value in force at
    /// `at`. None when the track is not a keyed state track. Every put of the track is listed, as
    /// [ChainReader::state_records] lists them; only the newest put of each key is read.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub fn keys_at(&self, track: TrackId, at: Tick, prefix: &[u8]) -> Result<Option<KeysAt>, StoreError> {
        let Some(number) = keyed_number(self, track) else {
            return Ok(None);
        };
        let wants = |id: &KeyId| id.has_prefix(prefix) != Some(false);
        let (by_key, mut whole) = self.keyed_puts(number, at.0, wants)?;
        let mut keys = BTreeMap::new();
        for (id, cands) in &by_key {
            let newest = self.newest(number, cands)?;
            whole &= !newest.lost && newest.put.is_some();
            let Some((start, item)) = newest.put else { continue };
            let Some(rec) = read_keyed(&item, *id) else {
                whole = false;
                continue;
            };
            if let (Some(value), true) = (rec.value, rec.key.starts_with(prefix)) {
                keys.insert(rec.key.to_vec(), KeyValue { start, value: value.to_vec() });
            }
        }
        Ok(Some(KeysAt { keys, whole }))
    }

    /// The value of key `key` of keyed state track `track` in force at `at`. None when the track is not a keyed state
    /// track or the key is longer than [STATE_KEY_LEN_MAX](ww_tape::STATE_KEY_LEN_MAX), which no put has.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub fn key_at(&self, track: TrackId, key: &[u8], at: Tick) -> Result<Option<KeyAt>, StoreError> {
        let (Some(number), Some(id)) = (keyed_number(self, track), KeyId::of(key)) else {
            return Ok(None);
        };
        let (by_key, mut whole) = self.keyed_puts(number, at.0, |k| *k == id)?;
        let Some(cands) = by_key.get(&id) else {
            return Ok(Some(KeyAt { value: None, whole }));
        };
        let newest = self.newest(number, cands)?;
        whole &= !newest.lost && newest.put.is_some();
        let mut value = None;
        if let Some((start, item)) = newest.put {
            match read_keyed(&item, id) {
                // a key of the same id written after `key` was deleted: `key` has no value
                Some(rec) if rec.key != key => {}
                Some(rec) => value = rec.value.map(|v| KeyValue { start, value: v.to_vec() }),
                None => whole = false,
            }
        }
        Ok(Some(KeyAt { value, whole }))
    }

    /// The puts of keyed state track `number` at or before tick `at` of each key `wants` takes, newest first, and
    /// whether the chain lacks no record that may be one of them.
    fn keyed_puts(&self, number: u32, at: i64, wants: impl Fn(&KeyId) -> bool) -> Result<(BTreeMap<KeyId, Vec<usize>>, bool), StoreError> {
        let puts = self.all_puts(number)?;
        let mut whole = !self.unknown() && self.keys_carried(number);
        let mut by_key: BTreeMap<KeyId, Vec<(i64, usize)>> = BTreeMap::new();
        for (k, p) in puts.iter().enumerate().filter(|(_, p)| p.tick <= at) {
            match p.key {
                Some(id) if wants(&id) => by_key.entry(id).or_default().push((p.tick, k)),
                Some(_) => {}
                // a walked record whose key doesn't read may be any key's
                None => whole = false,
            }
        }
        let newest_first = by_key
            .into_iter()
            .map(|(id, mut cands)| {
                cands.sort_by_key(|c| std::cmp::Reverse(*c));
                (id, cands.into_iter().map(|(_, k)| k).collect())
            })
            .collect();
        Ok((newest_first, whole))
    }

    /// The newest put of `cands` (puts of track `number`, newest first) that reads.
    fn newest(&self, number: u32, cands: &[usize]) -> Result<Newest, StoreError> {
        let puts = self.all_puts(number)?;
        let mut gone: Option<(i64, ItemHash)> = None;
        for &k in cands {
            let Some(p) = puts.get(k) else { continue };
            match self.put_item(number, &puts, k)? {
                Some(item) => {
                    // a cut's carry copies a put with its tick and item: a lost put read through its copy is no loss
                    let lost = gone.is_some_and(|g| g != (p.tick, p.hash));
                    return Ok(Newest { put: Some((p.tick, item.to_vec())), lost });
                }
                None => gone = gone.or(Some((p.tick, p.hash))),
            }
        }
        Ok(Newest { put: None, lost: gone.is_some() })
    }

    /// Whether the first piece held carries every live key of keyed state track `number` from the pieces before it:
    /// true for a chain's first piece; false where its head doesn't read.
    fn keys_carried(&self, number: u32) -> bool {
        let Some((head, starts)) = self.piece_info(self.pieces.first()).and_then(|p| p.head_read()?.head.as_ref()) else {
            return false;
        };
        if head.prev.is_none() {
            return true;
        }
        match starts.iter().find(|s| s.track_number.get() == number) {
            Some(s) => s.keys_carried,
            // no row: the track has no record before the piece, unless damage before it may hide one
            None => !head.unlisted_keys_unknown,
        }
    }
}

/// The keyed item `item`, when it reads and holds a key of id `id`, the one its put's index entry names.
fn read_keyed(item: &[u8], id: KeyId) -> Option<KeyedItem<'_>> {
    let rec = KeyedItem::read(item).ok()?;
    (rec.id() == Some(id)).then_some(rec)
}

/// The number of keyed state track `track`; None for a track that is not one.
fn keyed_number<P: PieceSources>(r: &ChainReader<P>, track: TrackId) -> Option<u32> {
    let def = r.described.track_by_id(track)?;
    (matches!(def.kind, TrackKindOwned::Events(_)) && def.repeat.is_keyed()).then(|| def.number.get())
}
