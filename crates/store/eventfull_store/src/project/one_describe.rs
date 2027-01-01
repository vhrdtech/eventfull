//! One describe item for each closed run, in the piece a gather makes (CORE-248).
//!
//! A run states its describe in several items ([RunDescribe](eventfull_core::RunDescribe)): one as it begins, one more for each
//! thing added later, each with the whole run record. A reader takes the union. A run that is closed gets no more of them, so a
//! gather puts the union itself: one item that says all they say, the record once. The items stay where they are, in the
//! pieces before, for a reader of these.
//!
//! A run whose items don't give one that says exactly the same keeps them: those with several records, those that a newer
//! build wrote, of which this one may not know all, and those too large for one.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{ChainEntryOwned, ChainRef, RunDescribeOwned, RunId, StoreNote, TrackEndOwned, TrackId};
use shrink_wrap::{DeserializeShrinkWrapOwned as _, SerializeShrinkWrapOwned as _};
use ww_tape::{DescribeOwned, ItemHash, Slot, TypedItemOwned};

use crate::describe::{describe_record, run_described_by};
use crate::error::StoreError;

/// Bytes of an item that stands for several, at most: a run of more keeps its own.
const ITEM_BYTES_MAX: usize = 64 << 10;

/// What a reader takes of the describe items of one run.
#[derive(Debug, Clone, Default, PartialEq)]
struct Union {
    /// Each once, as first said
    notes: Vec<StoreNote>,
    /// The tracks of each chain, each once, as first said
    manifest: BTreeMap<ChainRef, Vec<TrackId>>,
    /// Each end said of a track and chain, once: a reader ignores two that differ
    ends: BTreeMap<(TrackId, ChainRef), Vec<TrackEndOwned>>,
}

impl Union {
    fn of<'a>(items: impl IntoIterator<Item = &'a RunDescribeOwned>) -> Self {
        let mut all = Self::default();
        for d in items {
            for note in &d.notes {
                if !all.notes.contains(note) {
                    all.notes.push(*note);
                }
            }
            for c in &d.manifest {
                let tracks = all.manifest.entry(c.chain).or_default();
                for track in &c.tracks {
                    if !tracks.contains(track) {
                        tracks.push(*track);
                    }
                }
            }
            for e in &d.ends {
                let said = all.ends.entry((e.track, e.chain)).or_default();
                if !said.contains(e) {
                    said.push(e.clone());
                }
            }
        }
        all
    }

    /// Whether it says all that `all` says, a union it is a part of.
    fn is_all(&self, all: &Self) -> bool {
        self.notes.len() == all.notes.len()
            && self.manifest.len() == all.manifest.len()
            && self
                .manifest
                .iter()
                .all(|(chain, said)| all.manifest.get(chain).is_some_and(|all| all.len() == said.len()))
            && self.ends.len() == all.ends.len()
            && self.ends.iter().all(|(key, said)| all.ends.get(key).is_some_and(|all| all.len() == said.len()))
    }

    /// The item that says it of the run `of` describes.
    fn item(self, of: &RunDescribeOwned) -> RunDescribeOwned {
        RunDescribeOwned {
            id: of.id,
            record: of.record.clone(),
            notes: self.notes,
            manifest: self.manifest.into_iter().map(|(chain, tracks)| ChainEntryOwned { chain, tracks }).collect(),
            ends: self.ends.into_values().flatten().collect(),
        }
    }
}

/// One describe item of a run among the definitions in force.
struct Item {
    slot: Slot,
    says: RunDescribeOwned,
    /// Whether it says that the run's clocks are its own, by the wire it states; None for a wire that says more
    owns_clocks: Option<bool>,
}

/// Put one describe item in `held`, the definitions in force at the end of a project file, in place of the several of each run
/// of `closed`.
pub(super) fn join(held: &mut BTreeMap<Slot, Vec<u8>>, closed: &BTreeSet<RunId>) -> Result<(), StoreError> {
    let mut of_run: BTreeMap<RunId, Vec<Item>> = BTreeMap::new();
    for (slot, record) in held.iter().filter(|(slot, _)| is_item(slot)) {
        let Ok(DescribeOwned::Item(item)) = DescribeOwned::from_ww_bytes_owned(record) else {
            continue;
        };
        let Some(says) = run_described_by(&item).filter(|d| closed.contains(&d.id)) else {
            continue;
        };
        let wire = item.ty.wire.filter(|w| *w <= eventfull_core::WIRE_OF_OWNED_CLOCKS && is_known(&item, &says));
        let owns_clocks = wire.map(|w| w == eventfull_core::WIRE_OF_OWNED_CLOCKS);
        of_run.entry(says.id).or_default().push(Item { slot: *slot, says, owns_clocks });
    }
    for items in of_run.values() {
        let Some(one) = one_of(items)? else { continue };
        for item in items {
            held.remove(&item.slot);
        }
        held.insert(one.0, one.1);
    }
    Ok(())
}

/// The definition that says all that `items` of one run say, with its slot; None where they stay.
fn one_of(items: &[Item]) -> Result<Option<(Slot, Vec<u8>)>, StoreError> {
    let Some((first, rest)) = items.split_first().filter(|(_, rest)| !rest.is_empty()) else {
        return Ok(None);
    };
    let Some(owns_clocks) = first.owns_clocks else { return Ok(None) };
    if !rest.iter().all(|i| i.owns_clocks == first.owns_clocks && i.says.record == first.says.record) {
        return Ok(None);
    }
    let all = Union::of(items.iter().map(|i| &i.says));
    // one that says all already, as the gather before put it, stands: its notes keep their order
    let whole = items.iter().find(|i| Union::of([&i.says]).is_all(&all));
    let says = whole.map_or_else(|| all.item(&first.says), |i| i.says.clone());
    let record = describe_record(&says, owns_clocks)?;
    let slot = Slot::Own { kind: ww_tape::DefinitionKind::Item, hash: ItemHash::of(&record) };
    Ok((record.len() <= ITEM_BYTES_MAX).then_some((slot, record)))
}

fn is_item(slot: &Slot) -> bool {
    matches!(slot, Slot::Own { kind: ww_tape::DefinitionKind::Item, .. })
}

/// Whether `says`, decoded from `item`, is all that the item says: an older version of `eventfull_core` wrote nothing that this
/// one doesn't know. One of this version may be of a build with fields more: it says no more where it encodes to the same.
fn is_known(item: &TypedItemOwned, says: &RunDescribeOwned) -> bool {
    let own = eventfull_core::crate_version().version;
    let of = &item.ty.krate.version;
    match (of.major, of.minor, of.patch).cmp(&(own.major, own.minor, own.patch)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Equal => says.to_ww_bytes_owned().is_ok_and(|bytes| bytes == item.value),
        std::cmp::Ordering::Greater => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::run_describe;
    use eventfull_core::{ProducerOwned, RunRecordOwned};
    use ww_version::{FullVersionOwned, VersionOwned};

    const RUN: RunId = RunId { record: [7; 16], nonce: 7 };

    fn record(sha: &str) -> RunRecordOwned {
        RunRecordOwned {
            producer: ProducerOwned {
                id: "test".into(),
                version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
                git_sha: sha.into(),
            },
            settings: None,
            inputs: Vec::new(),
            covers: None,
            application: None,
            aliases: vec![RunId { record: [1; 16], nonce: 2 }],
            covers_parts: Vec::new(),
        }
    }

    fn end(track: u64, end_item: u64) -> TrackEndOwned {
        TrackEndOwned {
            track: TrackId(track),
            chain: ChainRef::Shared,
            first_item: 0,
            end_item,
            last_tick: Some(5),
            latest_end: Some(5),
            stretches: Vec::new(),
            files: Vec::new(),
        }
    }

    fn says(sha: &str, tracks: &[u64], ends: Vec<TrackEndOwned>) -> RunDescribeOwned {
        let record = record(sha);
        let tracks = tracks.iter().map(|t| TrackId(*t)).collect();
        RunDescribeOwned {
            id: RUN,
            record,
            notes: tracks_noted(ends.len()),
            manifest: vec![ChainEntryOwned { chain: ChainRef::Shared, tracks }],
            ends,
        }
    }

    fn tracks_noted(n: usize) -> Vec<StoreNote> {
        (0..n as u64).map(|t| StoreNote::FloatSeries { track: TrackId(t) }).collect()
    }

    /// The definitions in force of `items`, each with its clocks its own or not.
    fn held(items: &[(RunDescribeOwned, bool)]) -> BTreeMap<Slot, Vec<u8>> {
        let records = items.iter().map(|(d, owns)| describe_record(d, *owns).expect("encodes"));
        records
            .map(|r| (Slot::Own { kind: ww_tape::DefinitionKind::Item, hash: ItemHash::of(&r) }, r))
            .collect()
    }

    fn joined(items: &[(RunDescribeOwned, bool)]) -> Vec<RunDescribeOwned> {
        let mut held = held(items);
        join(&mut held, &BTreeSet::from([RUN])).expect("joins");
        for (slot, record) in &held {
            assert_eq!(*slot, Slot::of(ww_tape::RecordTrack::Definitions, record, false).expect("a slot"));
        }
        held.values().map(|r| run_describe(r).expect("a describe")).collect()
    }

    /// Two ends of one track that differ are both said: a reader goes on to ignore both.
    #[test]
    fn the_items_of_a_run_are_one_that_says_all_they_say() {
        let items = [
            (says("a", &[1, 2], vec![end(1, 10)]), true),
            (says("a", &[3], vec![end(2, 20), end(1, 11)]), true),
            (says("a", &[2], Vec::new()), true),
        ];
        let [one] = &joined(&items)[..] else { panic!("one item") };
        assert_eq!(one.record, items[0].0.record);
        let all = Union::of(items.iter().map(|(d, _)| d));
        assert!(Union::of([one]).is_all(&all), "{one:?}");
        assert_eq!(all.ends.get(&(TrackId(1), ChainRef::Shared)).map(Vec::len), Some(2));
        // joined again with the items it is of, as the next gather finds them, it stays as it is
        let again: Vec<_> = items.iter().cloned().chain([(one.clone(), true)]).collect();
        assert_eq!(joined(&again), std::slice::from_ref(one));
    }

    #[test]
    fn items_that_one_can_not_stand_for_stay() {
        let other_record = [(says("a", &[1], Vec::new()), true), (says("b", &[2], Vec::new()), true)];
        assert_eq!(joined(&other_record).len(), 2);
        let other_clocks = [(says("a", &[1], Vec::new()), true), (says("a", &[2], Vec::new()), false)];
        assert_eq!(joined(&other_clocks).len(), 2);
        let many: Vec<u64> = (0..9_000).collect();
        let large = [(says("a", &many, Vec::new()), true), (says("a", &[9_000], Vec::new()), true)];
        assert_eq!(joined(&large).len(), 2);
        // a run still open gets more of them
        let mut open = held(&[(says("a", &[1], Vec::new()), true), (says("a", &[2], Vec::new()), true)]);
        join(&mut open, &BTreeSet::new()).expect("joins");
        assert_eq!(open.len(), 2);
    }

    /// A newer build may say what this one doesn't know, and what it would leave out.
    #[test]
    fn items_of_a_newer_build_stay() {
        let mut items = held(&[(says("a", &[1], Vec::new()), true), (says("a", &[2], Vec::new()), true)]);
        for record in items.values_mut() {
            let Ok(DescribeOwned::Item(mut item)) = DescribeOwned::from_ww_bytes_owned(record) else {
                panic!("an item");
            };
            item.ty.krate.version.minor.0 += 1;
            *record = DescribeOwned::Item(item).to_ww_bytes_owned().expect("encodes");
        }
        let before = items.clone();
        join(&mut items, &BTreeSet::from([RUN])).expect("joins");
        assert_eq!(items, before);
    }
}
