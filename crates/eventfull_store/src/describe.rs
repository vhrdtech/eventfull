//! eventfull's model in a ww_tape describe set: clocks, maps, tracks, the run record and the abort reason.
//!
//! Clocks and maps are `eventfull_time`'s, numbered for the file in the order they are added; tracks are ww_tape's
//! `TrackDef`; the [RunRecord](eventfull_core::RunRecord) and an [Abort](eventfull_core::Abort) ride as typed items
//! named by `eventfull_core`'s [type_ref](eventfull_core::type_ref), with `eventfull_core`'s bundle beside them.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{AbortOwned, ChainEntryOwned, ChainRef, RunId, RunManifestOwned, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{
    BlockId, BlockKind, BlockWriter, ClockDefOwned, ClockMapOwned, Describe, DescribeOwned, DescribeSet, Layout, ProducerOwned, Sticky,
    TrackDefOwned, TypeRefOwned, TypedItemOwned,
};

use crate::error::{Refused, StoreError};

/// Path of the run record in `eventfull_core`'s bundle.
pub const RUN_RECORD_PATH: &str = "RunRecord";
/// Path of the abort reason in `eventfull_core`'s bundle.
pub const ABORT_PATH: &str = "Abort";
/// Path of the run manifest in `eventfull_core`'s bundle.
pub const MANIFEST_PATH: &str = "RunManifest";
/// Path of a store note in `eventfull_core`'s bundle.
pub const NOTE_PATH: &str = "StoreNote";

/// ww_tape's clock origin of an `eventfull_time` one.
pub fn origin_to_tape(o: ClockOrigin) -> ww_tape::ClockOrigin {
    match o {
        ClockOrigin::Free => ww_tape::ClockOrigin::Free,
        ClockOrigin::Boot => ww_tape::ClockOrigin::Boot,
        ClockOrigin::UnixEpoch => ww_tape::ClockOrigin::UnixEpoch,
        ClockOrigin::MediaStart => ww_tape::ClockOrigin::MediaStart,
        ClockOrigin::RunStart => ww_tape::ClockOrigin::SessionStart,
        ClockOrigin::Epoch => ww_tape::ClockOrigin::Epoch,
    }
}

/// The `eventfull_time` clock origin of a ww_tape one; None for an origin of a newer writer.
pub fn origin_from_tape(o: ww_tape::ClockOrigin) -> Option<ClockOrigin> {
    Some(match o {
        ww_tape::ClockOrigin::Free => ClockOrigin::Free,
        ww_tape::ClockOrigin::Boot => ClockOrigin::Boot,
        ww_tape::ClockOrigin::UnixEpoch => ClockOrigin::UnixEpoch,
        ww_tape::ClockOrigin::MediaStart => ClockOrigin::MediaStart,
        ww_tape::ClockOrigin::SessionStart => ClockOrigin::RunStart,
        ww_tape::ClockOrigin::Epoch => ClockOrigin::Epoch,
        ww_tape::ClockOrigin::Unknown(_) => return None,
    })
}

/// A clock as ww_tape describes it, numbered `number` in the file.
pub fn clock_to_tape(number: u32, c: &Clock) -> ClockDefOwned {
    ClockDefOwned {
        number: UNib32(number),
        key: c.key().0,
        rate: c.rate(),
        resolution: c.resolution(),
        origin: origin_to_tape(c.origin()),
        label: c.label().to_owned(),
    }
}

/// The clock of a ww_tape clock record, refused where `eventfull_time` refuses it.
pub fn clock_from_tape(c: &ClockDefOwned) -> Result<Clock, StoreError> {
    let origin = origin_from_tape(c.origin).ok_or(StoreError::Refused(Refused::UnknownOrigin))?;
    Clock::new(ClockKey(c.key), origin, c.rate, c.resolution, c.label.clone()).map_err(StoreError::Clock)
}

fn segment_to_tape(s: &MapSegment) -> Option<ww_tape::MapSegment> {
    ww_tape::MapSegment::new(s.a0().0, s.a1().map(|t| t.0), s.b0().0, s.slope(), s.error())
}

fn segment_from_tape(s: &ww_tape::MapSegment) -> Option<MapSegment> {
    MapSegment::new(Tick(s.a0), s.a1.map(Tick), Tick(s.b0), s.slope, s.error)
}

/// The clocks of a describe set by key, with their numbers.
#[derive(Debug, Clone, Default)]
struct Numbers(BTreeMap<ClockKey, u32>);

impl Numbers {
    fn of(&self, key: ClockKey) -> Result<u32, StoreError> {
        self.0.get(&key).copied().ok_or(StoreError::Refused(Refused::UnknownClock { key }))
    }
}

/// Which chain a describe set is for: the shared chain holds every events track and every series without a chain of
/// its own; a series with its own chain holds that track and the aligned layout. Each also holds the run's
/// manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Events,
    Series(u32),
}

/// One addition to a run's describe records, in the order made: what a chain writes as what changed since it last
/// wrote.
#[derive(Debug, Clone, Copy)]
enum Added {
    /// A record every chain carries, by index into the common records
    Common(usize),
    /// A track's definition, by number
    Track(u32),
    /// A chain of the run
    Chain(ChainRef),
    /// A track of the shared chain
    InShared(TrackId),
}

/// What a run writer puts into its describe sets: the whole set at each piece head, and what changed since a
/// chain last wrote between them.
pub(crate) struct DescribeState {
    /// Records every chain carries, encoded: producer, bundles, run record, clocks, maps, notes, abort reason
    common: Vec<Vec<u8>>,
    /// Track definitions by number, encoded, with the chain that holds each
    tracks: BTreeMap<u32, (Scope, Vec<u8>)>,
    clocks: Numbers,
    run: RunId,
    /// The run's chains and the ids of their tracks, in the order added
    manifest: BTreeMap<ChainRef, Vec<TrackId>>,
    /// Every addition after the first records, in order
    added: Vec<Added>,
}

impl DescribeState {
    /// The set of a run: its producer, the run record, when `bundles` (hash, bytes) are given those and
    /// `eventfull_core`'s bundle, and for a backfill run of run `backfill_of` the note saying so.
    pub fn new(
        record: &RunRecordOwned,
        run: RunId,
        bundles: Option<&[(Vec<u8>, Vec<u8>)]>,
        backfill_of: Option<RunId>,
    ) -> Result<Self, StoreError> {
        let mut s = DescribeState {
            common: Vec::new(),
            tracks: BTreeMap::new(),
            clocks: Numbers::default(),
            run,
            manifest: BTreeMap::from([(ChainRef::Events, Vec::new())]),
            added: Vec::new(),
        };
        s.push_common(&DescribeOwned::Producer(ProducerOwned { name: record.producer.id.clone() }))?;
        if let Some(bundles) = bundles {
            s.push_common(&DescribeOwned::Bundle {
                hash: eventfull_core::API_HASH.to_vec(),
                bytes: eventfull_core::BUNDLE.to_vec(),
            })?;
            for (hash, bytes) in bundles {
                s.push_common(&DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.clone() })?;
            }
        }
        s.push_common(&DescribeOwned::Item(eventfull_item(
            RUN_RECORD_PATH,
            record.to_ww_bytes_owned().map_err(StoreError::Encode)?,
        )))?;
        if let Some(of) = backfill_of {
            let value = StoreNote::Backfill { of }.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            s.push_common(&DescribeOwned::Item(eventfull_item(NOTE_PATH, value)))?;
        }
        // the first records are in every chain's first set
        s.added.clear();
        Ok(s)
    }

    /// The state of run `run` as its files hold it, to go on writing after its writer stopped: `shared` the describe
    /// records of the shared chain (each once, any order), `own` each series chain's own track definition by number.
    /// Every chain has written all of it.
    pub fn from_records<'a>(
        run: RunId,
        shared: impl IntoIterator<Item = &'a [u8]>,
        own: impl IntoIterator<Item = (u32, &'a [u8])>,
    ) -> Result<Self, StoreError> {
        let mut s = DescribeState {
            common: Vec::new(),
            tracks: BTreeMap::new(),
            clocks: Numbers::default(),
            run,
            manifest: BTreeMap::from([(ChainRef::Events, Vec::new())]),
            added: Vec::new(),
        };
        for bytes in shared {
            match DescribeOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)? {
                DescribeOwned::Track(t) => {
                    s.tracks.insert(t.number.0, (Scope::Events, bytes.to_vec()));
                }
                DescribeOwned::Item(item) if is_eventfull(&item, MANIFEST_PATH) => {
                    let m = RunManifestOwned::from_ww_bytes_owned(&item.value).map_err(StoreError::Encode)?;
                    for c in m.chains {
                        let ids = s.manifest.entry(c.chain).or_default();
                        for t in c.tracks {
                            if !ids.contains(&t) {
                                ids.push(t);
                            }
                        }
                    }
                }
                DescribeOwned::Clock(c) => {
                    s.clocks.0.insert(clock_from_tape(&c)?.key(), c.number.0);
                    s.common.push(bytes.to_vec());
                }
                // a series chain's own: its whole sets add it
                DescribeOwned::Layout(_) => {}
                _ => s.common.push(bytes.to_vec()),
            }
        }
        for (number, bytes) in own {
            let DescribeOwned::Track(t) = DescribeOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)? else {
                return Err(StoreError::Refused(Refused::WrongKind { number }));
            };
            s.manifest.entry(ChainRef::Series(track_def_id(&t))).or_default();
            s.tracks.insert(number, (Scope::Series(number), bytes.to_vec()));
        }
        Ok(s)
    }

    /// Additions so far: a chain that wrote up to this many has written everything.
    pub fn len(&self) -> usize {
        self.added.len()
    }

    fn push_common(&mut self, d: &DescribeOwned) -> Result<(), StoreError> {
        let bytes = d.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        check_alone(&bytes)?;
        self.common.push(bytes);
        self.added.push(Added::Common(self.common.len() - 1));
        Ok(())
    }

    /// Add a clock under the next number; refused when its key is there already.
    pub fn add_clock(&mut self, c: &Clock) -> Result<u32, StoreError> {
        if self.clocks.0.contains_key(&c.key()) {
            return Err(StoreError::Refused(Refused::ClockTaken { key: c.key() }));
        }
        let number = u32::try_from(self.clocks.0.len() + 1).map_err(|_e| StoreError::Refused(Refused::TooMany))?;
        self.push_common(&DescribeOwned::Clock(clock_to_tape(number, c)))?;
        self.clocks.0.insert(c.key(), number);
        Ok(number)
    }

    /// Add a map between two clocks added before.
    pub fn add_map(&mut self, m: &ClockMap) -> Result<(), StoreError> {
        let from = self.clocks.of(m.from())?;
        let to = self.clocks.of(m.to())?;
        let segments = m
            .segments()
            .iter()
            .map(segment_to_tape)
            .collect::<Option<Vec<_>>>()
            .ok_or(StoreError::Refused(Refused::BadMap))?;
        self.push_common(&DescribeOwned::Map(ClockMapOwned { from: UNib32(from), to: UNib32(to), segments }))
    }

    /// Whether a track has number `number`.
    pub fn has_track(&self, number: u32) -> bool {
        self.tracks.contains_key(&number)
    }

    /// Track numbers, ascending.
    pub fn track_numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.tracks.keys().copied()
    }

    /// Refused when track `def` can't be added: its number taken, its clock not added, its definition refused.
    /// Returns the definition's record.
    pub fn check_track(&self, def: &TrackDefOwned) -> Result<Vec<u8>, StoreError> {
        let number = def.number.0;
        if number == ww_tape::DESCRIBE_TRACK || self.tracks.contains_key(&number) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number }));
        }
        if !self.clocks.0.values().any(|n| *n == def.clock.0) {
            return Err(StoreError::Refused(Refused::UnknownClockNumber { number: def.clock.0 }));
        }
        let bytes = DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        check_alone(&bytes)?;
        Ok(bytes)
    }

    /// Add a track definition held by the chain `scope` names, with `note`; nothing is added when it is refused
    /// ([Self::check_track]).
    pub fn add_track(&mut self, def: &TrackDefOwned, scope: Scope, note: Option<StoreNote>) -> Result<(), StoreError> {
        let number = def.number.0;
        let bytes = self.check_track(def)?;
        let note = match note {
            Some(n) => {
                let value = n.to_ww_bytes_owned().map_err(StoreError::Encode)?;
                let record = DescribeOwned::Item(eventfull_item(NOTE_PATH, value))
                    .to_ww_bytes_owned()
                    .map_err(StoreError::Encode)?;
                check_alone(&record)?;
                Some(record)
            }
            None => None,
        };
        self.tracks.insert(number, (scope, bytes));
        self.added.push(Added::Track(number));
        let id = track_def_id(def);
        match scope {
            Scope::Series(_) => {
                self.manifest.entry(ChainRef::Series(id)).or_default();
                self.added.push(Added::Chain(ChainRef::Series(id)));
            }
            Scope::Events => {
                self.manifest.entry(ChainRef::Events).or_default().push(id);
                self.added.push(Added::InShared(id));
            }
        }
        if let Some(record) = note {
            self.common.push(record);
            self.added.push(Added::Common(self.common.len() - 1));
        }
        Ok(())
    }

    /// Add the reason of an aborted run.
    pub fn add_abort(&mut self, reason: &str) -> Result<(), StoreError> {
        let value = AbortOwned { reason: reason.to_owned() }.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        self.push_common(&DescribeOwned::Item(eventfull_item(ABORT_PATH, value)))
    }

    /// The whole describe set of the chain `scope` is for.
    fn set(&self, scope: Scope) -> Result<DescribeSet, StoreError> {
        let mut set = DescribeSet::new();
        let insert = |set: &mut DescribeSet, bytes: &[u8]| {
            let d = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)?;
            set.insert(&d).map_err(StoreError::Describe)
        };
        for r in &self.common {
            insert(&mut set, r)?;
        }
        // a series chain names the chains; the shared chain's tracks are in the shared chain's sets
        let manifest = self.manifest.iter().map(|(c, t)| (*c, if scope == Scope::Events { t.clone() } else { Vec::new() }));
        for r in manifest_records(self.run, manifest)? {
            insert(&mut set, &r)?;
        }
        if let Scope::Series(_) = scope {
            insert(&mut set, &DescribeOwned::Layout(Layout::ALIGNED).to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
        }
        for (s, bytes) in self.tracks.values() {
            if *s == scope {
                insert(&mut set, bytes)?;
            }
        }
        Ok(set)
    }

    /// The whole set of chain `scope` as describe blocks with ids from `id` on, the newest items of sticky tracks after it.
    pub fn blocks(&self, scope: Scope, id: BlockId, sticky: &[Sticky<'_>]) -> Result<Vec<Vec<u8>>, StoreError> {
        let mut out = Vec::new();
        let mut id = id;
        self.set(scope)?
            .write_blocks(&mut id, DESCRIBE_BLOCK_BYTES, sticky, |b| out.push(b.to_vec()))
            .map_err(StoreError::Describe)?;
        Ok(out)
    }

    /// What chain `scope` has not written of the additions from `from` on, as describe blocks with ids from `id` on:
    /// the common records, its own new tracks and what the manifest gained (the shared chain: new chains and its new
    /// tracks; a series chain: new chains only, its whole sets carry the rest). The blocks are not marked as a whole
    /// set: a reader takes them over the set before, and the writer keeps copying that one.
    pub fn delta_blocks(&self, scope: Scope, from: usize, id: BlockId) -> Result<Vec<Vec<u8>>, StoreError> {
        let mut records: Vec<&[u8]> = Vec::new();
        let mut chains: BTreeMap<ChainRef, Vec<TrackId>> = BTreeMap::new();
        for a in self.added.get(from..).unwrap_or_default() {
            match *a {
                Added::Common(i) => records.push(self.common.get(i).expect("additions name common records made").as_slice()),
                Added::Track(n) => {
                    let (s, bytes) = self.tracks.get(&n).expect("additions name tracks added");
                    if *s == scope {
                        records.push(bytes);
                    }
                }
                Added::Chain(c) => {
                    chains.entry(c).or_default();
                }
                Added::InShared(t) => {
                    if scope == Scope::Events {
                        chains.entry(ChainRef::Events).or_default().push(t);
                    }
                }
            }
        }
        let manifest = manifest_records(self.run, chains.into_iter())?;
        records.extend(manifest.iter().map(Vec::as_slice));
        describe_blocks(&records, id)
    }
}

/// A describe record checked as a describe set checks it, alone: a track's dimensions and kind, a clock's
/// resolution, a map's order.
fn check_alone(bytes: &[u8]) -> Result<(), StoreError> {
    let d = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)?;
    DescribeSet::new().insert(&d).map_err(StoreError::Describe)
}

/// Most track ids in one manifest record: a record stays well inside a block, and a reader takes the union.
const MANIFEST_TRACKS_MAX: usize = 2048;

/// The manifest records of run `run` naming `chains`: none for no chains, several where the tracks are many.
fn manifest_records(run: RunId, chains: impl Iterator<Item = (ChainRef, Vec<TrackId>)>) -> Result<Vec<Vec<u8>>, StoreError> {
    let mut out = Vec::new();
    let mut entries: Vec<ChainEntryOwned> = Vec::new();
    let mut ids = 0usize;
    let mut emit = |entries: &mut Vec<ChainEntryOwned>| -> Result<(), StoreError> {
        let value = RunManifestOwned { run, chains: std::mem::take(entries) }
            .to_ww_bytes_owned()
            .map_err(StoreError::Encode)?;
        out.push(
            DescribeOwned::Item(eventfull_item(MANIFEST_PATH, value))
                .to_ww_bytes_owned()
                .map_err(StoreError::Encode)?,
        );
        Ok(())
    };
    for (chain, tracks) in chains {
        if tracks.is_empty() {
            entries.push(ChainEntryOwned { chain, tracks });
            continue;
        }
        for part in tracks.chunks(MANIFEST_TRACKS_MAX) {
            if ids + part.len() > MANIFEST_TRACKS_MAX {
                emit(&mut entries)?;
                ids = 0;
            }
            ids += part.len();
            entries.push(ChainEntryOwned { chain, tracks: part.to_vec() });
        }
    }
    if !entries.is_empty() {
        emit(&mut entries)?;
    }
    Ok(out)
}

/// `records` as describe blocks of at most [DESCRIBE_BLOCK_BYTES] (a longer record gets a block of its own), with ids
/// from `id` on, not marked as a whole set.
fn describe_blocks(records: &[&[u8]], id: BlockId) -> Result<Vec<Vec<u8>>, StoreError> {
    let mut out = Vec::new();
    let mut id = id;
    let mut rest = records;
    while let Some((first, _)) = rest.split_first() {
        let size = DESCRIBE_BLOCK_BYTES.max(BLOCK_OVERHEAD + first.len());
        let mut buf = vec![0u8; size];
        let mut w = BlockWriter::new(&mut buf, BlockKind::Describe, id, &[])?;
        let mut taken = 0;
        for r in rest {
            if w.push_describe(&[r]).is_err() {
                break;
            }
            taken += 1;
        }
        if taken == 0 {
            return Err(StoreError::Refused(Refused::TooMany));
        }
        id = id.next();
        let len = w.finish();
        buf.truncate(len);
        out.push(buf);
        rest = rest.get(taken..).expect("taken counts records of rest");
    }
    Ok(out)
}

/// Bytes of a block besides one record's: header, record head, CRC.
const BLOCK_OVERHEAD: usize = ww_tape::HEADER_LEN + ww_tape::MAX_RECORD_HEAD + ww_tape::CRC_LEN + ww_tape::MAX_CLOCK_TABLE;

/// Most bytes of a describe block a run writer makes (a record longer than that gets a block of its own).
pub const DESCRIBE_BLOCK_BYTES: usize = 64 << 10;

/// A typed item of `eventfull_core`'s type at `path`.
fn eventfull_item(path: &str, value: Vec<u8>) -> TypedItemOwned {
    let ty = TypeRefOwned {
        bundle: eventfull_core::API_HASH.to_vec(),
        krate: eventfull_core::crate_version().make_owned(),
        path: path.to_owned(),
    };
    TypedItemOwned { ty, value }
}

/// Whether a typed item is of `eventfull_core`'s type at `path`, of whatever version.
fn is_eventfull(item: &TypedItemOwned, path: &str) -> bool {
    item.ty.krate.crate_id == eventfull_core::crate_version().crate_id && item.ty.path == path
}

/// What a run's describe records say, merged in file order: a record replaces an earlier one of the same key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    /// The producer's name.
    pub producer: Option<String>,
    /// Clocks by number.
    pub clocks: BTreeMap<u32, Clock>,
    /// Maps by (from, to) clock number.
    pub maps: BTreeMap<(u32, u32), ClockMap>,
    /// Tracks by number.
    pub tracks: BTreeMap<u32, TrackDefOwned>,
    pub run: Option<RunRecordOwned>,
    /// Some when the run was aborted.
    pub abort: Option<AbortOwned>,
    /// The run's chains and their tracks: the union of every manifest read.
    pub manifest: BTreeMap<ChainRef, BTreeSet<TrackId>>,
    /// Hashes of the API bundles.
    pub bundles: Vec<Vec<u8>>,
    /// Typed items not of `eventfull_core`, and of it where they don't decode; in file order, each once.
    pub items: Vec<TypedItemOwned>,
    /// What the store noted about the run, each once.
    pub notes: Vec<StoreNote>,
    /// The newest sticky record of each track by number: its start tick and item.
    pub sticky: BTreeMap<u32, (i64, Vec<u8>)>,
    /// The number of each track by identity id
    by_id: BTreeMap<eventfull_core::TrackId, u32>,
}

impl Described {
    /// Take one describe record; records of variants this reader doesn't know are skipped.
    pub fn take(&mut self, record: &[u8]) -> Result<(), StoreError> {
        let d = DescribeOwned::from_ww_bytes_owned(record).map_err(StoreError::Encode)?;
        match d {
            DescribeOwned::Producer(p) => self.producer = Some(p.name),
            DescribeOwned::Bundle { hash, .. } => {
                if !self.bundles.contains(&hash) {
                    self.bundles.push(hash);
                }
            }
            DescribeOwned::Clock(c) => {
                self.clocks.insert(c.number.0, clock_from_tape(&c)?);
            }
            DescribeOwned::Map(m) => {
                let from = self.clocks.get(&m.from.0).map(Clock::key);
                let to = self.clocks.get(&m.to.0).map(Clock::key);
                let (Some(from), Some(to)) = (from, to) else {
                    return Err(StoreError::Refused(Refused::UnknownClockNumber { number: m.from.0.max(m.to.0) }));
                };
                let segments = m
                    .segments
                    .iter()
                    .map(segment_from_tape)
                    .collect::<Option<Vec<_>>>()
                    .ok_or(StoreError::Refused(Refused::BadMap))?;
                let map = ClockMap::new(from, to, segments).map_err(|_e| StoreError::Refused(Refused::BadMap))?;
                self.maps.insert((m.from.0, m.to.0), map);
            }
            DescribeOwned::Track(t) => {
                let number = t.number.0;
                if let Some(old) = self.tracks.get(&number)
                    && self.by_id.get(&track_def_id(old)) == Some(&number)
                {
                    self.by_id.remove(&track_def_id(old));
                }
                self.by_id.insert(track_def_id(&t), number);
                self.tracks.insert(number, t);
            }
            DescribeOwned::Item(item) => self.take_item(item),
            _ => {}
        }
        Ok(())
    }

    fn take_item(&mut self, item: TypedItemOwned) {
        if is_eventfull(&item, RUN_RECORD_PATH)
            && let Ok(run) = RunRecordOwned::from_ww_bytes_owned(&item.value)
        {
            self.run = Some(run);
        } else if is_eventfull(&item, ABORT_PATH)
            && let Ok(abort) = AbortOwned::from_ww_bytes_owned(&item.value)
        {
            self.abort = Some(abort);
        } else if is_eventfull(&item, MANIFEST_PATH)
            && let Ok(m) = RunManifestOwned::from_ww_bytes_owned(&item.value)
        {
            for c in m.chains {
                self.manifest.entry(c.chain).or_default().extend(c.tracks);
            }
        } else if is_eventfull(&item, NOTE_PATH)
            && let Ok(note) = StoreNote::from_ww_bytes(&item.value)
        {
            if !self.notes.contains(&note) {
                self.notes.push(note);
            }
        } else if !self.items.contains(&item) {
            self.items.push(item);
        }
    }

    /// The track with identity id `id`.
    pub fn track_by_id(&self, id: eventfull_core::TrackId) -> Option<&TrackDefOwned> {
        self.by_id.get(&id).and_then(|n| self.tracks.get(n))
    }
}

/// The identity id of a ww_tape track definition.
pub fn track_def_id(def: &TrackDefOwned) -> eventfull_core::TrackId {
    let dims = def.dimensions.iter().map(|d| ww_tape::Dimension { name: &d.name, value: &d.value });
    eventfull_core::TrackId(ww_tape::track_id(def.key, dims))
}
