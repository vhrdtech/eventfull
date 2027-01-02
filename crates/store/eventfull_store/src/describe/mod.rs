//! eventfull's model as ww_tape definitions: clocks, maps, tracks and the run record.
//!
//! Clocks and maps are `eventfull_time`'s, numbered for the file in the order they are added; tracks are ww_tape's
//! `TrackDef`. Each chain holds them in a [ww_tape::Definitions] beside its writer, which puts each before the data
//! that needs it. The [RunDescribe](eventfull_core::RunDescribe) (run id, record, store notes, manifest) is a typed item
//! named by `eventfull_core`'s [type_ref](eventfull_core::type_ref), put in every piece of every chain, with
//! `eventfull_core`'s bundle before it. A run's facts are entries of its project ([project](crate::project)).

mod looks;

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use eventfull_core::{ChainEntryOwned, ChainRef, RunDescribeOwned, RunId, RunRecordOwned, StoreNote, TrackId, WireVersion};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::open::DescribeError;
use ww_tape::{
    ClockDefOwned, ClockMapOwned, ClockNum, Describe, DescribeOwned, DimensionOwned, ItemsOwned, TrackDefOwned, TrackNum, TypedItemOwned,
};

use crate::error::{Refused, StoreError};
use crate::held_bytes::{of_item, of_list, of_map, of_map_with, of_nodes, of_part, of_record, of_track};
use crate::livelog::{LIVE_LOG_CLOCK, LIVE_LOG_TRACK};

pub(crate) use looks::is_look;
pub use looks::{RUN_LOOKS_BYTES_MAX, RUN_LOOKS_MAX};

/// Path of a run's describe item in `eventfull_core`'s bundle.
pub const RUN_DESCRIBE_PATH: &str = "RunDescribe";
/// Path of [LineageOff](eventfull_core::LineageOff): a run that read inputs and kept no lineage.
pub const LINEAGE_OFF_PATH: &str = "LineageOff";
/// Path of [HintedTrack](eventfull_core::HintedTrack): a producer's hints for one of its tracks.
pub const HINTS_PATH: &str = "HintedTrack";
/// Path of [TrackNote](eventfull_core::TrackNote): a producer's note on where one of its tracks holds nothing.
pub const TRACK_NOTE_PATH: &str = "TrackNote";
/// Path of [TrackOrigin](eventfull_core::TrackOrigin): where the items of one of a producer's tracks come from.
pub const TRACK_ORIGIN_PATH: &str = "TrackOrigin";
/// Path of [Declared](eventfull_core::Declared) in `eventfull_core`'s bundle.
pub const DECLARED_PATH: &str = "Declared";
/// Path of [DefinitionsGathered](eventfull_core::DefinitionsGathered): a piece that holds the definitions of those before it.
pub const DEFINITIONS_GATHERED_PATH: &str = "DefinitionsGathered";
/// Path of a live log mark in `eventfull_core`'s bundle.
pub const LIVE_LOG_MARK_PATH: &str = "LiveLogMark";

/// The key of the store's own track or clock `name`: a name path under `eventfull_store`.
pub(crate) fn store_key(name: &str) -> ww_tape::TrackKey {
    ww_tape::track_key(ww_tape::api_root_id("eventfull_store"), &[ww_tape::Segment::Name(name)])
}

/// Whether `key` is an entry track's ([crate::project]).
pub(crate) fn is_entry_key(key: &ww_tape::TrackKey) -> bool {
    *key == store_key(crate::project::PROJECT_TRACK) || *key == store_key(crate::project::FACTS_TRACK)
}

/// Hold `defs` in `held` as one batch, each track and clock under the number it names; none is held when one is
/// refused.
///
/// ww_tape numbers a track or a clock by its identity ([ww_tape::Numbers]) and takes no number from a definition, so
/// the numbers `defs` name are taken first and the definitions held before are held again under them.
pub(crate) fn hold(held: &mut ww_tape::Definitions, defs: &[Describe<'_>]) -> Result<(), DescribeError> {
    if !defs.iter().any(|d| matches!(d, Describe::Track(_) | Describe::Clock(_))) {
        return held.define_all(defs);
    }
    let mut numbers = held.numbers().clone();
    for d in defs {
        match d {
            Describe::Track(t) => numbers.take_track(t.number, t.id(), t.owner),
            Describe::Clock(c) => numbers.take_clock(c.number, c.key, c.owner),
            _ => {}
        }
    }
    let before: Vec<Vec<u8>> = held.definitions().map(|(_, bytes)| bytes.to_vec()).collect();
    let mut all = before
        .iter()
        .map(|b| Describe::from_ww_bytes(b).map_err(DescribeError::Decode))
        .collect::<Result<Vec<_>, _>>()?;
    all.extend(defs.iter().cloned());
    let mut fresh = ww_tape::Definitions::with_numbers(numbers);
    define_numbered(&mut fresh, all)?;
    *held = fresh;
    Ok(())
}

/// Define `all` in `defs`, whose numbers name each track and clock of `all`: bundles and other definitions first, then
/// the clocks (an epoch clock with its links, once the clocks they lead to are held), the maps, the tracks.
fn define_numbered(defs: &mut ww_tape::Definitions, all: Vec<Describe<'_>>) -> Result<(), DescribeError> {
    let mut clocks = Vec::new();
    let mut maps = Vec::new();
    let mut tracks = Vec::new();
    let mut rest = Vec::new();
    for d in all {
        match d {
            Describe::Clock(c) => clocks.push(c),
            Describe::Map(m) => maps.push(m),
            Describe::Track(t) => tracks.push(t),
            d => rest.push(d),
        }
    }
    defs.define_all(&rest)?;
    let numbered = |want: u32, got: u32| if want == got { Ok(()) } else { Err(DescribeError::Numbered) };
    while !clocks.is_empty() {
        let before = clocks.len();
        let mut waiting = Vec::new();
        for c in clocks {
            let links: Vec<_> = maps.iter().filter(|m| m.from == c.number && m.is_epoch_link()).collect();
            if links.iter().any(|m| !defs.has_clock(m.to)) {
                waiting.push(c);
                continue;
            }
            let segments: Vec<Vec<ww_tape::MapSegment>> = links
                .iter()
                .map(|m| m.segments.iter().collect::<Result<Vec<_>, _>>())
                .collect::<Result<_, _>>()
                .map_err(DescribeError::Decode)?;
            let with: Vec<(ClockNum, &[ww_tape::MapSegment])> = links.iter().zip(&segments).map(|(m, s)| (m.to, s.as_slice())).collect();
            numbered(c.number.get(), defs.define_clock_with_maps(c.spec(), &with)?.get())?;
        }
        if waiting.len() == before {
            // a link to a clock not held: refused as a lone clock would be
            let c = waiting.swap_remove(0);
            defs.define_clock(c.spec())?;
            return Err(DescribeError::Numbered);
        }
        clocks = waiting;
    }
    let held_links = |m: &ww_tape::ClockMap<'_>| m.is_epoch_link();
    let maps: Vec<Describe<'_>> = maps.into_iter().filter(|m| !held_links(m)).map(Describe::Map).collect();
    defs.define_all(&maps)?;
    for t in tracks {
        numbered(t.number.get(), defs.define_track(t.spec())?.get())?;
    }
    Ok(())
}

/// A track of the store's own (the live log, the journal) numbered `number`: instants on clock `clock` whose items
/// are of `eventfull_core`'s type at `item`, keyed by `name`.
pub(crate) fn store_track(number: u32, clock: u32, name: &str, item: &str) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: store_key(name),
        clock: ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(item)),
        label: name.to_owned(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(ww_tape::EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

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

/// The `eventfull_time` clock origin of a ww_tape one; None for an origin of a newer writer, and for `Order`, whose clock
/// is [Clock::places].
pub fn origin_from_tape(o: ww_tape::ClockOrigin) -> Option<ClockOrigin> {
    Some(match o {
        ww_tape::ClockOrigin::Free => ClockOrigin::Free,
        ww_tape::ClockOrigin::Boot => ClockOrigin::Boot,
        ww_tape::ClockOrigin::UnixEpoch => ClockOrigin::UnixEpoch,
        ww_tape::ClockOrigin::MediaStart => ClockOrigin::MediaStart,
        ww_tape::ClockOrigin::SessionStart => ClockOrigin::RunStart,
        ww_tape::ClockOrigin::Epoch => ClockOrigin::Epoch,
        ww_tape::ClockOrigin::Order | ww_tape::ClockOrigin::Unknown(_) => return None,
    })
}

/// A clock as ww_tape describes it, numbered `number` in the file, of the owner of the piece it is in.
pub fn clock_to_tape(number: u32, c: &Clock) -> ClockDefOwned {
    ClockDefOwned {
        number: ClockNum::new(number),
        key: ww_tape::ClockKey::new(c.key().0),
        rate: c.rate().unwrap_or(Clock::PLACES_RATE),
        resolution: c.resolution().unwrap_or(Clock::PLACES_RESOLUTION),
        origin: if c.counts_time() {
            origin_to_tape(c.origin())
        } else {
            ww_tape::ClockOrigin::Order
        },
        label: c.label().to_owned(),
        owner: [0; 32],
    }
}

/// The clock of a ww_tape clock record, refused where `eventfull_time` refuses it.
pub fn clock_from_tape(c: &ClockDefOwned) -> Result<Clock, StoreError> {
    if c.origin == ww_tape::ClockOrigin::Order {
        return if (c.rate, c.resolution) == (Clock::PLACES_RATE, Clock::PLACES_RESOLUTION) {
            Ok(Clock::places(ClockKey(c.key.get()), c.label.clone()))
        } else {
            Err(StoreError::Clock(eventfull_time::ClockError::PlacesRate))
        };
    }
    let origin = origin_from_tape(c.origin).ok_or(StoreError::Refused(Refused::UnknownOrigin))?;
    Clock::new(ClockKey(c.key.get()), origin, c.rate, c.resolution, c.label.clone()).map_err(StoreError::Clock)
}

/// A segment of a clock map as ww_tape describes it; None where ww_tape refuses it.
pub fn segment_to_tape(s: &MapSegment) -> Option<ww_tape::MapSegment> {
    ww_tape::MapSegment::new(s.a0().0, s.a1().map(|t| t.0), s.b0().0, s.slope(), s.error())
}

/// The segment of a ww_tape clock map; None where `eventfull_time` refuses it.
pub fn segment_from_tape(s: &ww_tape::MapSegment) -> Option<MapSegment> {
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

/// Which chain a definition is for: the shared chain (the project file) holds every track without a chain of its own;
/// a stream file holds its one track, by number, and has the aligned layout. Each puts the run's manifest. A memory
/// chain holds its one track as a stream file does, in memory only: no manifest of the files names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Shared,
    Stream(u32),
    Memory(u32),
    /// A memory chain of a memory project that holds one track, which the project's own pieces define: its manifest names the
    /// track with those of the shared chain, whose it is once the project is a file
    Pieces(u32),
}

/// How much of a [DescribeState] a chain or a reader took. It only grows, so of two the greater took more.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Seen {
    /// Additions taken.
    pub added: usize,
    /// Changes of maps taken: each replaced the map of its two clocks.
    pub replaced: u64,
}

/// Where the map of two clocks is in a [DescribeState], which holds the newest one alone.
#[derive(Debug, Clone, Copy)]
struct HeldMap {
    /// Its index into the definitions
    def: usize,
    /// Its index into the additions
    added: usize,
    /// The state's count of changed maps when it took another's place; 0 for a pair's first map
    replaced: u64,
}

/// One addition to a run's describe records, in the order made: what a chain takes since it last looked.
#[derive(Debug, Clone, Copy)]
enum Added {
    /// A definition every chain holds (bundle, clock, map), by index into the definitions
    Def(usize),
    /// A typed item every chain puts (lineage off, hints), by index into the items
    Item(usize),
    /// A store note, by index into the notes
    Note(usize),
    /// A track's definition, by number
    Track(u32),
    /// A chain of the run
    Chain(ChainRef),
    /// A track of the shared chain
    InShared(TrackId),
}

/// A run's definitions and typed items, the [ww_tape::Definitions] each chain holds beside its writer made from
/// them: a chain takes what was added since it last looked ([Self::take]) and puts the run's typed items in each of
/// its pieces ([Self::whole_items]).
pub(crate) struct DescribeState {
    /// Definitions every chain holds, encoded: bundles, clocks, maps
    defs: Vec<Vec<u8>>,
    /// Typed items every chain puts in each piece, encoded, but for the run's describe: lineage off, hints
    items: Vec<Vec<u8>>,
    /// The run record, in every [RunDescribeOwned] item; none for a run whose files hold none, which gets no describe
    record: Option<RunRecordOwned>,
    /// What the store noted about the run, each once
    notes: Vec<StoreNote>,
    /// Track definitions by number, encoded, with the chain that holds each
    tracks: BTreeMap<u32, (Scope, Vec<u8>)>,
    clocks: Numbers,
    /// Those of `clocks` that count places, not time: no map is from or to one
    places: BTreeSet<ClockKey>,
    run: RunId,
    /// The run's chains and the ids of their tracks, in the order added
    manifest: BTreeMap<ChainRef, Vec<TrackId>>,
    /// Every addition, in order; a map that takes another's place is none
    added: Vec<Added>,
    /// The one map held from a clock to another, by their numbers
    maps: BTreeMap<(u32, u32), HeldMap>,
    /// How often a map took another's place
    replaced: u64,
    /// Encoded bytes of the maps that took another's place
    replaced_bytes: u64,
    /// The producer's hints by track, each given once and written with the track's definition
    hints: BTreeMap<TrackId, eventfull_core::TrackHints>,
    /// The revision the next note on a track takes, by track; 0 for a track without one
    note_revisions: BTreeMap<TrackId, u32>,
    /// The revision the next origin of a track takes, by track; 0 for a track without one
    origin_revisions: BTreeMap<TrackId, u32>,
    /// The looks of its items among `items`
    looks: looks::Looks,
    /// Whether the run was begun by a build that gives each run clocks of its own, which its describe states
    owns_clocks: bool,
}

/// A run's describe state made again from its project file ([DescribeState::resumed]).
pub(crate) struct Resumed {
    pub describe: DescribeState,
    /// The producer's tracks as added: the file's numbers, the clocks' new ones
    pub tracks: Vec<TrackDefOwned>,
    /// The clocks in the order added, numbered from 1
    pub clocks: Vec<Clock>,
    pub maps: Vec<ClockMap>,
    /// The maps as held, on the new clock numbers
    pub held_maps: Vec<ClockMapOwned>,
}

/// What a chain takes of a [DescribeState] since it last looked: definitions to hold, typed items to put.
#[derive(Debug, Default)]
pub(crate) struct Taken {
    pub defs: Vec<Vec<u8>>,
    pub items: Vec<Vec<u8>>,
}

impl DescribeState {
    fn empty(run: RunId, record: Option<RunRecordOwned>) -> Self {
        Self {
            defs: Vec::new(),
            items: Vec::new(),
            record,
            notes: Vec::new(),
            tracks: BTreeMap::new(),
            clocks: Numbers::default(),
            places: BTreeSet::new(),
            run,
            manifest: BTreeMap::from([(ChainRef::Shared, Vec::new())]),
            added: Vec::new(),
            maps: BTreeMap::new(),
            replaced: 0,
            replaced_bytes: 0,
            hints: BTreeMap::new(),
            note_revisions: BTreeMap::new(),
            origin_revisions: BTreeMap::new(),
            looks: looks::Looks::default(),
            owns_clocks: true,
        }
    }

    /// The state of a run: the run record, when `bundles` (hash, bytes) are given those and `eventfull_core`'s bundle,
    /// and the store's `note` about the run (a backfill run, a straightened one).
    ///
    /// A chain writes a bundle with the track or the typed item that names it. No track names the bundle of the record's
    /// settings or of what the application keeps in it, so each is a typed item of the run too where `bundles` hold its.
    pub fn new(
        record: &RunRecordOwned,
        run: RunId,
        bundles: Option<&[(Vec<u8>, Vec<u8>)]>,
        note: Option<StoreNote>,
    ) -> Result<Self, StoreError> {
        let mut s = Self::empty(run, Some(record.clone()));
        if let Some(bundles) = bundles {
            s.push_def(&DescribeOwned::Bundle {
                hash: eventfull_core::SNAPSHOT_API_HASH.to_vec(),
                bytes: eventfull_core::SNAPSHOT_BUNDLE.to_vec(),
            })?;
            for (hash, bytes) in bundles {
                s.push_def(&DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.clone() })?;
            }
            for item in own_items(record).filter(|i| bundles.iter().any(|(hash, _)| *hash == i.ty.bundle)) {
                s.push_typed(item)?;
            }
        }
        if let Some(note) = note {
            s.push_note(note);
        }
        Ok(s)
    }

    /// The state of run `run` of record `record` as its tracks in a project file `d` say, written on again: its clocks
    /// (renumbered from 1, as [Self::add_clock] numbers them), maps, notes, hints and typed items, and the producer's
    /// tracks of `tracks` (the store's own left out), each with the clock it is on and put on that clock's new number,
    /// in the chain the manifest names. `bundles` are the new session's ([Self::new]).
    pub(crate) fn resumed(
        record: &RunRecordOwned,
        run: RunId,
        d: &Described,
        tracks: &[(TrackDefOwned, Clock)],
        bundles: Option<&[(Vec<u8>, Vec<u8>)]>,
    ) -> Result<Resumed, StoreError> {
        let mut s = Self::new(record, run, bundles, None)?;
        // a run of an older build stays one: its earlier tracks are on clocks without an owner
        s.owns_clocks = d.owns_clocks;
        let (mut clocks, mut maps, mut held_maps) = (Vec::new(), Vec::new(), Vec::new());
        for note in &d.notes {
            if !s.notes.contains(note) {
                s.push_note(*note);
            }
        }
        // the clocks the tracks are on, in the project file's order, then those only stream files hold in the order
        // of their tracks: the mux writes a clock only once a track uses it. Of a key the run owns and shares too, its
        // own: defined later, under the higher number
        let by_key: BTreeMap<ClockKey, u32> = d.clocks.iter().map(|(n, c)| (c.key(), *n)).collect();
        let mut used: Vec<&Clock> = Vec::new();
        for (_, c) in tracks {
            if !used.iter().any(|u| u.key() == c.key()) {
                let own = by_key.get(&c.key()).filter(|n| d.shared_clock(**n).is_none());
                used.push(own.and_then(|n| d.clocks.get(n)).unwrap_or(c));
            }
        }
        used.sort_by_key(|c| by_key.get(&c.key()).copied().unwrap_or(u32::MAX));
        let mut renumbered: BTreeMap<ClockKey, u32> = BTreeMap::new();
        for c in used {
            renumbered.insert(c.key(), s.add_clock(c)?);
            clocks.push(c.clone());
        }
        // one map per pair: the run's own, defined later, before the one it shares
        let pairs: BTreeMap<(ClockKey, ClockKey), &ClockMap> = d.maps.values().map(|m| ((m.from(), m.to()), m)).collect();
        for ((from, to), map) in pairs {
            if renumbered.contains_key(&from) && renumbered.contains_key(&to) {
                held_maps.extend(s.add_map(map, u64::MAX)?);
                maps.push(map.clone());
            }
        }
        s.hints.clone_from(&d.hints);
        let shared = d.manifest.get(&ChainRef::Shared);
        let mut added = Vec::with_capacity(tracks.len());
        for (t, c) in tracks {
            let id = track_def_id(t);
            let mut def = t.clone();
            let clock = renumbered.get(&c.key()).expect("every track's clock is renumbered above");
            def.clock = ClockNum::new(*clock);
            // the run's own definitions name no owner: its project run gives it
            def.owner = [0; 32];
            let scope = if shared.is_some_and(|ids| ids.contains(&id)) || !d.manifest.contains_key(&ChainRef::Stream(id)) {
                Scope::Shared
            } else {
                Scope::Stream(def.number.get())
            };
            s.add_track(&def, scope, None)?;
            added.push(def);
        }
        if let Some(off) = &d.lineage_off {
            s.add_lineage_off(off.run, off.track)?;
        }
        // each at the revision the file holds, so the session's next one is above it
        for note in d.track_notes.values() {
            s.note_revisions.insert(note.track, note.revision);
            s.add_track_note(note.track, note.span, &note.text)?;
        }
        for (track, rows) in &d.track_origins {
            s.origin_revisions.insert(*track, d.origin_revisions.get(track).copied().unwrap_or(0));
            s.add_track_origin(*track, rows)?;
        }
        // of other crates' items only its own record's: those of the project's other runs are theirs to put
        for item in d.items.iter().filter(|i| is_of_eventfull(i) || own_items(record).any(|own| own == *i)) {
            s.push_typed(item)?;
        }
        s.resume_looks(run, d, bundles.is_some())?;
        Ok(Resumed { describe: s, tracks: added, clocks, maps, held_maps })
    }

    /// Takes over the looks of `run` from `d`, with their bundles where the run holds bundles.
    fn resume_looks(&mut self, run: RunId, d: &Described, holds_bundles: bool) -> Result<(), StoreError> {
        for item in d.items.iter().filter(|i| looks::run_of(i) == Some(run)) {
            // no track names the bundle of a look, and the new session gives none
            if let Some(bytes) = d.bundles.get(&item.ty.bundle).filter(|_| holds_bundles) {
                self.add_bundle(&item.ty.bundle, bytes)?;
            }
            self.add_look(item)?;
        }
        Ok(())
    }

    /// Additions so far.
    pub fn len(&self) -> usize {
        self.added.len()
    }

    /// Additions and changed maps so far: a chain that took up to this has taken everything.
    pub fn seen(&self) -> Seen {
        Seen { added: self.added.len(), replaced: self.replaced }
    }

    /// The bundles the run's data names, encoded: [Self::new]'s.
    pub(crate) fn bundle_defs(&self) -> impl Iterator<Item = &[u8]> {
        self.defs
            .iter()
            .filter(|d| matches!(ww_tape::Describe::from_ww_bytes(d), Ok(ww_tape::Describe::Bundle { .. })))
            .map(Vec::as_slice)
    }

    fn push_def(&mut self, d: &DescribeOwned) -> Result<(), StoreError> {
        let bytes = d.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        check_alone(&bytes)?;
        self.defs.push(bytes);
        self.added.push(Added::Def(self.defs.len() - 1));
        Ok(())
    }

    /// Add those of `notes` the run has not; whether there was one.
    pub(crate) fn add_notes(&mut self, notes: &[StoreNote]) -> bool {
        let had = self.notes.len();
        for note in notes {
            if !self.notes.contains(note) {
                self.push_note(*note);
            }
        }
        self.notes.len() > had
    }

    /// Whether the run is noted as a module's ([StoreNote::ByModule]).
    pub(crate) fn by_module(&self) -> bool {
        self.notes.contains(&StoreNote::ByModule)
    }

    fn push_note(&mut self, note: StoreNote) {
        self.notes.push(note);
        self.added.push(Added::Note(self.notes.len() - 1));
    }

    /// Add the typed item of `eventfull_core`'s type at `path` with `value`.
    fn push_item(&mut self, path: &str, value: Vec<u8>) -> Result<(), StoreError> {
        let bytes = item_record(path, value)?;
        self.items.push(bytes);
        self.added.push(Added::Item(self.items.len() - 1));
        Ok(())
    }

    /// Add typed item `item`, once.
    fn push_typed(&mut self, item: &TypedItemOwned) -> Result<(), StoreError> {
        let bytes = DescribeOwned::Item(item.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        if !self.items.contains(&bytes) {
            self.items.push(bytes);
            self.added.push(Added::Item(self.items.len() - 1));
        }
        Ok(())
    }

    /// Add `item`, the look of the items of one output, as this run's, whatever run it names; whether the run had it not.
    /// Refused for any other typed item, for a second look of the same tracks, and past [RUN_LOOKS_MAX] and
    /// [RUN_LOOKS_BYTES_MAX].
    pub(crate) fn add_look(&mut self, item: &TypedItemOwned) -> Result<bool, StoreError> {
        let (item, key) = looks::of_run(item, self.run)?;
        let bytes = DescribeOwned::Item(item).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        if self.items.contains(&bytes) {
            return Ok(false);
        }
        self.looks.count(key, bytes.len())?;
        self.items.push(bytes);
        self.added.push(Added::Item(self.items.len() - 1));
        Ok(true)
    }

    /// The looks of the run's items ([Self::add_look]).
    pub(crate) fn looks(&self) -> Vec<TypedItemOwned> {
        let items = self.items.iter().filter_map(|bytes| match DescribeOwned::from_ww_bytes_owned(bytes) {
            Ok(DescribeOwned::Item(item)) => Some(item),
            _ => None,
        });
        items.filter(is_look).collect()
    }

    /// Add the live log's own clock and track, which every chain holds and only the shared chain writes on; both
    /// definitions.
    pub fn add_live_log(&mut self) -> Result<(ClockDefOwned, TrackDefOwned), StoreError> {
        let name = crate::livelog::LIVE_LOG_NAME;
        let clock = Clock::with_tick_resolution(
            ClockKey(store_key(name).get()),
            ClockOrigin::Free,
            eventfull_time::Rate::new(ww_tape::Magnitude::pow10(9)),
            name.to_owned(),
        )
        .map_err(StoreError::Clock)?;
        let track = store_track(LIVE_LOG_TRACK, LIVE_LOG_CLOCK, name, LIVE_LOG_MARK_PATH);
        let clock = clock_to_tape(LIVE_LOG_CLOCK, &clock);
        self.push_def(&DescribeOwned::Clock(clock.clone()))?;
        self.push_def(&DescribeOwned::Track(track.clone()))?;
        Ok((clock, track))
    }

    /// Add a clock under the next number; refused when its key is there already.
    pub fn add_clock(&mut self, c: &Clock) -> Result<u32, StoreError> {
        if self.clocks.0.contains_key(&c.key()) {
            return Err(StoreError::Refused(Refused::ClockTaken { key: c.key() }));
        }
        let number = u32::try_from(self.clocks.0.len() + 1)
            .ok()
            .filter(|n| *n < LIVE_LOG_CLOCK)
            .ok_or(StoreError::Refused(Refused::TooMany))?;
        self.push_def(&DescribeOwned::Clock(clock_to_tape(number, c)))?;
        self.clocks.0.insert(c.key(), number);
        if !c.counts_time() {
            self.places.insert(c.key());
        }
        Ok(number)
    }

    /// [Refused::MapOfPlaces] where one of `clocks` was added as a clock that counts places.
    pub(crate) fn check_mapped(&self, clocks: [ClockKey; 2]) -> Result<(), StoreError> {
        let places = clocks.into_iter().find(|c| self.places.contains(c));
        places.map_or(Ok(()), |clock| Err(StoreError::Refused(Refused::MapOfPlaces { clock })))
    }

    /// Add API bundle `bytes` of hash `hash`; the definition as held, or None where the run has one of that hash.
    pub(crate) fn add_bundle(&mut self, hash: &[u8], bytes: &[u8]) -> Result<Option<&[u8]>, StoreError> {
        let named = |def: &[u8]| matches!(ww_tape::Describe::from_ww_bytes(def), Ok(ww_tape::Describe::Bundle { hash: held, .. }) if *held == *hash);
        if self.bundle_defs().any(named) {
            return Ok(None);
        }
        self.push_def(&DescribeOwned::Bundle { hash: hash.to_vec(), bytes: bytes.to_vec() })?;
        Ok(self.defs.last().map(Vec::as_slice))
    }

    /// Hold map `m` between two clocks added before, in the place of the one from the same clock to the same one; the
    /// map as held, on the run's clock numbers, or None where it is the one held. A chain gets the newest map alone,
    /// however seldom it looks. Refused ([Refused::MapsReplacedMax]) once the maps that took another's place would
    /// have more than `replaced_bytes_max` bytes: each is written to the run's files.
    pub fn add_map(&mut self, m: &ClockMap, replaced_bytes_max: u64) -> Result<Option<ClockMapOwned>, StoreError> {
        let from = self.clocks.of(m.from())?;
        let to = self.clocks.of(m.to())?;
        self.check_mapped([m.from(), m.to()])?;
        let segments = m
            .segments()
            .iter()
            .map(segment_to_tape)
            .collect::<Option<Vec<_>>>()
            .ok_or(StoreError::Refused(Refused::BadMap))?;
        let map = ClockMapOwned { from: ClockNum::new(from), to: ClockNum::new(to), segments };
        let Some(held) = self.maps.get_mut(&(from, to)) else {
            self.push_def(&DescribeOwned::Map(map.clone()))?;
            let place = HeldMap {
                def: self.defs.len() - 1,
                added: self.added.len() - 1,
                replaced: 0,
            };
            self.maps.insert((from, to), place);
            return Ok(Some(map));
        };
        let bytes = DescribeOwned::Map(map.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let before = self.defs.get_mut(held.def).expect("a held map names a definition made");
        if *before == bytes {
            return Ok(None);
        }
        check_alone(&bytes)?;
        let replaced_bytes = self.replaced_bytes.saturating_add(bytes.len() as u64);
        if replaced_bytes > replaced_bytes_max {
            return Err(StoreError::Refused(Refused::MapsReplacedMax { max: replaced_bytes_max }));
        }
        self.replaced_bytes = replaced_bytes;
        self.replaced += 1;
        held.replaced = self.replaced;
        *before = bytes;
        Ok(Some(map))
    }

    /// The definitions of the maps changed since `from` that were added before it: those added since come with the
    /// additions.
    fn maps_changed(&self, from: Seen) -> impl Iterator<Item = Vec<u8>> + '_ {
        // most looks come after no change: the maps are gone through only after one
        let changed = (self.replaced > from.replaced).then(|| self.maps.values());
        changed
            .into_iter()
            .flatten()
            .filter(move |m| m.replaced > from.replaced && m.added < from.added)
            .map(|m| self.defs.get(m.def).expect("a held map names a definition made").clone())
    }

    /// Track numbers, ascending.
    pub fn track_numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.tracks.keys().copied()
    }

    /// The tracks' definitions, in order of number.
    pub(crate) fn track_defs(&self) -> Vec<TrackDefOwned> {
        let decoded = |(_, bytes): &(Scope, Vec<u8>)| match DescribeOwned::from_ww_bytes_owned(bytes) {
            Ok(DescribeOwned::Track(t)) => Some(t),
            _ => None,
        };
        self.tracks.values().filter_map(decoded).collect()
    }

    /// The run whose late items this one holds, as the store's note says; None for a run that is no backfill run.
    pub(crate) fn backfill_of(&self) -> Option<RunId> {
        self.notes.iter().find_map(|n| if let StoreNote::Backfill { of } = n { Some(*of) } else { None })
    }

    /// Whether eventfull wrote track `id` about another track of the run ([Described::own_tracks]).
    pub(crate) fn is_own(&self, id: TrackId) -> bool {
        self.notes.iter().any(|n| own_track(n) == Some(id))
    }

    /// Refused when track `def` can't be added: its number taken, its clock not added, its definition refused.
    /// Returns the definition's record.
    pub fn check_track(&self, def: &TrackDefOwned) -> Result<Vec<u8>, StoreError> {
        let number = def.number.get();
        if self.tracks.contains_key(&number) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number }));
        }
        if !self.clocks.0.values().any(|n| *n == def.clock.get()) {
            return Err(StoreError::Refused(Refused::UnknownClockNumber { number: def.clock.get() }));
        }
        let bytes = DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        check_alone(&bytes)?;
        Ok(bytes)
    }

    /// Add a track definition held by the chain `scope` names, with `note`; nothing is added when it is refused
    /// ([Self::check_track]).
    pub fn add_track(&mut self, def: &TrackDefOwned, scope: Scope, note: Option<StoreNote>) -> Result<(), StoreError> {
        let number = def.number.get();
        let bytes = self.check_track(def)?;
        let id = track_def_id(def);
        let hinted = match self.hints.get(&id) {
            Some(&hints) => {
                let value = eventfull_core::HintedTrack { run: self.run, track: id, hints }
                    .to_ww_bytes_owned()
                    .map_err(StoreError::Encode)?;
                Some(item_record(HINTS_PATH, value)?)
            }
            None => None,
        };
        self.tracks.insert(number, (scope, bytes));
        self.added.push(Added::Track(number));
        match scope {
            Scope::Stream(_) => {
                self.manifest.entry(ChainRef::Stream(id)).or_default();
                self.added.push(Added::Chain(ChainRef::Stream(id)));
            }
            // its chain is the store's in memory: the files' manifest never names it
            Scope::Memory(_) => {}
            Scope::Shared | Scope::Pieces(_) => {
                self.manifest.entry(ChainRef::Shared).or_default().push(id);
                self.added.push(Added::InShared(id));
            }
        }
        if let Some(note) = note {
            self.push_note(note);
        }
        if let Some(record) = hinted {
            self.items.push(record);
            self.added.push(Added::Item(self.items.len() - 1));
        }
        Ok(())
    }

    /// Records that the run reads inputs and keeps no lineage of them, the first opened track `track` of run `run`.
    pub fn add_lineage_off(&mut self, run: RunId, track: TrackId) -> Result<(), StoreError> {
        let off = eventfull_core::LineageOff { of: self.run, run, track };
        let value = off.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        self.push_item(LINEAGE_OFF_PATH, value)
    }

    /// Add the producer's note `text` on track `track` of the run, added before or after: why it holds nothing over
    /// `span` of its clock. A later note on the track replaces it. Refused for a text longer than
    /// [TRACK_NOTE_MAX](eventfull_core::TRACK_NOTE_MAX) bytes.
    pub fn add_track_note(&mut self, track: TrackId, span: TickSpan, text: &str) -> Result<(), StoreError> {
        if text.len() > eventfull_core::TRACK_NOTE_MAX {
            return Err(StoreError::Refused(Refused::NoteTooLong { track }));
        }
        let revision = next_revision(&mut self.note_revisions, track)?;
        let note = eventfull_core::TrackNoteOwned { run: self.run, track, span, text: text.to_owned(), revision };
        let value = note.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        self.push_item(TRACK_NOTE_PATH, value)
    }

    /// Add where the items of track `track` of the run come from, added before or after: name and value `rows`, in
    /// the producer's order. A later origin of the track replaces it. Refused ([Refused::BadOrigin]) for rows past
    /// the limits of [TrackOrigin](eventfull_core::TrackOrigin).
    pub fn add_track_origin(&mut self, track: TrackId, rows: &[(String, String)]) -> Result<(), StoreError> {
        if !origin_fits(rows) {
            return Err(StoreError::Refused(Refused::BadOrigin { track }));
        }
        let rows = rows
            .iter()
            .map(|(name, value)| DimensionOwned { name: name.clone(), value: value.clone() })
            .collect();
        let revision = next_revision(&mut self.origin_revisions, track)?;
        let origin = eventfull_core::TrackOriginOwned { run: self.run, track, rows, revision };
        let value = origin.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        self.push_item(TRACK_ORIGIN_PATH, value)
    }

    /// Keep the producer's `hints` for track `track`, added later: [Self::add_track] writes them right after its
    /// definition, so no reader sees the track without them. Refused for a track given hints before; the caller
    /// refuses a track added before.
    pub fn add_hints(&mut self, track: TrackId, hints: eventfull_core::TrackHints) -> Result<(), StoreError> {
        if self.hints.contains_key(&track) {
            return Err(StoreError::Refused(Refused::HintedBefore { id: track }));
        }
        self.hints.insert(track, hints);
        Ok(())
    }

    /// The producer's hints for track `track`, when it gave any.
    pub fn hints(&self, track: TrackId) -> Option<eventfull_core::TrackHints> {
        self.hints.get(&track).copied()
    }

    /// The typed items chain `scope` puts in each of its pieces: the run's items and its describe with every note and
    /// the manifest (a series chain's names the chains; the shared chain's tracks are in the shared chain's).
    pub fn whole_items(&self, scope: Scope) -> Result<Vec<Vec<u8>>, StoreError> {
        let mut out = self.items.clone();
        let manifest = self.manifest.iter().map(|(c, t)| (*c, if scope == Scope::Shared { t.clone() } else { Vec::new() }));
        out.extend(self.describe_records(&self.notes, manifest)?);
        Ok(out)
    }

    /// Track `number`, which a run taken up again lists in the shared chain, is in memory pieces of its own.
    pub(crate) fn in_pieces(&mut self, number: u32) {
        if let Some((scope, _)) = self.tracks.get_mut(&number) {
            *scope = Scope::Pieces(number);
        }
    }

    /// The tracks in the run's shared chain, which its project file defines.
    pub(crate) fn shared_tracks(&self) -> &[TrackId] {
        self.manifest.get(&ChainRef::Shared).map_or(&[], Vec::as_slice)
    }

    /// The definitions of the tracks `ids` of the run, each with its clock's.
    pub(crate) fn tracks_of<'a>(&self, ids: impl Iterator<Item = &'a TrackId>) -> Result<Vec<(TrackDefOwned, ClockDefOwned)>, StoreError> {
        let ids: BTreeSet<TrackId> = ids.copied().collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut clocks = BTreeMap::new();
        for bytes in &self.defs {
            if let DescribeOwned::Clock(clock) = DescribeOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)? {
                clocks.insert(clock.number, clock);
            }
        }
        let mut defs = Vec::with_capacity(ids.len());
        for (_, bytes) in self.tracks.values() {
            if let DescribeOwned::Track(def) = DescribeOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)?
                && ids.contains(&track_def_id(&def))
            {
                let clock = clocks.get(&def.clock).cloned();
                let clock = clock.ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: def.clock.get() }))?;
                defs.push((def, clock));
            }
        }
        Ok(defs)
    }

    /// The records of every addition from `from` on, whatever chain holds them, for a reader in the writer's
    /// process ([Described::take]): the run's describe with the notes added, the manifest left out.
    pub fn records_since(&self, from: Seen, out: &mut Vec<Vec<u8>>) -> Result<(), StoreError> {
        let mut notes = Vec::new();
        out.extend(self.maps_changed(from));
        for a in self.added.get(from.added..).unwrap_or_default() {
            match *a {
                Added::Def(i) => out.push(self.defs.get(i).expect("additions name definitions made").clone()),
                Added::Item(i) => out.push(self.items.get(i).expect("additions name items made").clone()),
                Added::Note(i) => notes.push(*self.notes.get(i).expect("additions name notes made")),
                Added::Track(n) => out.push(self.tracks.get(&n).expect("additions name tracks added").1.clone()),
                Added::Chain(_) | Added::InShared(_) => {}
            }
        }
        if from.added == 0 || !notes.is_empty() {
            out.extend(self.describe_records(&notes, core::iter::empty())?);
        }
        Ok(())
    }

    /// What chain `scope` takes of the additions from `from` on: the definitions it holds (bundles, clocks, maps, its
    /// own tracks) and the typed items it puts (the run's items, its describe with the notes added and what the
    /// manifest gained: the shared chain its new chains and tracks, a series chain new chains only).
    pub fn take(&self, scope: Scope, from: Seen) -> Result<Taken, StoreError> {
        let mut out = Taken { defs: self.maps_changed(from).collect(), items: Vec::new() };
        let mut chains: BTreeMap<ChainRef, Vec<TrackId>> = BTreeMap::new();
        let mut notes = Vec::new();
        for a in self.added.get(from.added..).unwrap_or_default() {
            match *a {
                Added::Def(i) => out.defs.push(self.defs.get(i).expect("additions name definitions made").clone()),
                Added::Item(i) => out.items.push(self.items.get(i).expect("additions name items made").clone()),
                Added::Note(i) => notes.push(*self.notes.get(i).expect("additions name notes made")),
                Added::Track(n) => {
                    let (s, bytes) = self.tracks.get(&n).expect("additions name tracks added");
                    if *s == scope {
                        out.defs.push(bytes.clone());
                    }
                }
                Added::Chain(c) => {
                    chains.entry(c).or_default();
                }
                Added::InShared(t) => {
                    if scope == Scope::Shared {
                        chains.entry(ChainRef::Shared).or_default().push(t);
                    }
                }
            }
        }
        if from.added == 0 || !notes.is_empty() || !chains.is_empty() {
            out.items.extend(self.describe_records(&notes, chains.into_iter())?);
        }
        Ok(out)
    }

    /// One more describe item of the run, as a definition, saying only where its tracks end (`ends`): the run's id and
    /// record unchanged and stating the wire its describe items state, no note and no chain, so a reader that takes it
    /// finds nothing changed. None before the run has its record.
    pub(crate) fn ends_record(&self, ends: Vec<eventfull_core::TrackEndOwned>) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(record) = self.record.clone() else { return Ok(None) };
        Self::ends_item(self.run, record, self.owns_clocks, ends).map(Some)
    }

    /// [Self::ends_record] of run `run` with record `record`, which owns its clocks or not.
    pub(crate) fn ends_item(
        run: RunId,
        record: RunRecordOwned,
        owns_clocks: bool,
        ends: Vec<eventfull_core::TrackEndOwned>,
    ) -> Result<Vec<u8>, StoreError> {
        let d = RunDescribeOwned { id: run, record, notes: Vec::new(), manifest: Vec::new(), ends };
        describe_record(&d, owns_clocks)
    }

    /// The describe records of the run with `notes` and a manifest naming `chains`: one, or several where the tracks
    /// are many, each with the run's id and record, the notes in the first.
    fn describe_records(
        &self,
        notes: &[StoreNote],
        chains: impl Iterator<Item = (ChainRef, Vec<TrackId>)>,
    ) -> Result<Vec<Vec<u8>>, StoreError> {
        let mut out = Vec::new();
        let Some(record) = &self.record else { return Ok(out) };
        let mut notes = notes.to_vec();
        let mut emit = |manifest: Vec<ChainEntryOwned>| -> Result<(), StoreError> {
            let d = RunDescribeOwned {
                id: self.run,
                record: record.clone(),
                notes: std::mem::take(&mut notes),
                manifest,
                ends: Vec::new(),
            };
            out.push(describe_record(&d, self.owns_clocks)?);
            Ok(())
        };
        let mut entries: Vec<ChainEntryOwned> = Vec::new();
        let mut ids = 0usize;
        for (chain, tracks) in chains {
            if tracks.is_empty() {
                entries.push(ChainEntryOwned { chain, tracks });
                continue;
            }
            for part in tracks.chunks(MANIFEST_TRACKS_MAX) {
                if ids + part.len() > MANIFEST_TRACKS_MAX {
                    emit(std::mem::take(&mut entries))?;
                    ids = 0;
                }
                ids += part.len();
                entries.push(ChainEntryOwned { chain, tracks: part.to_vec() });
            }
        }
        emit(entries)?;
        Ok(out)
    }
}

/// A definition checked alone, as [ww_tape::Definitions] checks it: a track's dimensions and kind, a clock's
/// resolution, a map's order.
fn check_alone(bytes: &[u8]) -> Result<(), StoreError> {
    let d = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)?;
    ww_tape::open::check_definition(&d).map_err(StoreError::Describe)?;
    // a chain refuses to hold a relation it can't build yet (values for an index only, R4), and with it every later
    // flush: refused here, before the track is added
    match d {
        Describe::Track(t) if !t.relations_built() => {
            Err(StoreError::Describe(ww_tape::open::DescribeError::RelationNotBuilt { track: t.number }))
        }
        _ => Ok(()),
    }
}

/// The typed items of other crates that `record` holds: its settings and what the application keeps with the run.
fn own_items(record: &RunRecordOwned) -> impl Iterator<Item = &TypedItemOwned> {
    record.settings.iter().chain(&record.application)
}

/// The encoded typed item of `declared`, which a chain puts at its close ([Chain::declare](crate::chain::Chain::declare)).
pub(crate) fn declared_record(declared: &eventfull_core::DeclaredOwned) -> Result<Vec<u8>, StoreError> {
    item_record(DECLARED_PATH, declared.to_ww_bytes_owned().map_err(StoreError::Encode)?)
}

/// The definition that says piece `piece` holds every definition of the pieces before it.
pub(crate) fn gathered_record(piece: ww_tape::PieceId) -> Result<Vec<u8>, StoreError> {
    let said = eventfull_core::DefinitionsGathered { piece: piece.0 };
    item_record(DEFINITIONS_GATHERED_PATH, said.to_ww_bytes_owned().map_err(StoreError::Encode)?)
}

/// The piece that definition `record` says holds every definition of those before it; None for any other definition.
pub(crate) fn gathered_in(record: &[u8]) -> Option<ww_tape::PieceId> {
    let Ok(Describe::Item(item)) = Describe::from_ww_bytes(record) else {
        return None;
    };
    if item.ty.path != DEFINITIONS_GATHERED_PATH || item.ty.krate.crate_id != eventfull_core::crate_version().crate_id {
        return None;
    }
    eventfull_core::DefinitionsGathered::from_ww_bytes(item.value.as_slice())
        .ok()
        .map(|g| ww_tape::PieceId(g.piece))
}

/// Where a run's describe items say its tracks end, by track and chain; None where two of them say differently.
type StatedEnds = BTreeMap<(TrackId, ChainRef), Option<eventfull_core::TrackEndOwned>>;

/// The definition that puts describe item `d` of a run, one whose clocks are its own when `owns_clocks`.
pub(crate) fn describe_record(d: &RunDescribeOwned, owns_clocks: bool) -> Result<Vec<u8>, StoreError> {
    let mut item = eventfull_item(RUN_DESCRIBE_PATH, d.to_ww_bytes_owned().map_err(StoreError::Encode)?);
    if owns_clocks {
        item.ty.wire = Some(eventfull_core::WIRE_OF_OWNED_CLOCKS);
    }
    DescribeOwned::Item(item).to_ww_bytes_owned().map_err(StoreError::Encode)
}

impl Described {
    /// About how many bytes the definitions and typed items take.
    pub(crate) fn held_bytes(&self) -> usize {
        let of_maps = |c: &BTreeMap<u32, Clock>, m: &BTreeMap<(u32, u32), ClockMap>| of_map(c) + of_map(m);
        let clocks = of_maps(&self.clocks, &self.maps) + of_maps(&self.shared.clocks, &self.shared.maps);
        let tracks = of_map_with(&self.tracks, of_track) + of_map(&self.by_id);
        let of_origin = |o: &Vec<(String, String)>| of_list(o) + o.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>();
        let said =
            of_map(&self.hints) + of_map(&self.track_notes) + of_map_with(&self.track_origins, of_origin) + of_map(&self.origin_revisions);
        let manifest = of_map_with(&self.manifest, |t| of_nodes(t.len(), size_of::<TrackId>())) + of_map(&self.others);
        // the readers of a file share a bundle's bytes: each counts its part of them
        let of_bundle = |(hash, b): (&Vec<u8>, &Arc<[u8]>)| hash.len() + of_part(b);
        let bundles = of_map(&self.bundles) + self.bundles.iter().map(of_bundle).sum::<usize>();
        let items = of_list(&self.items) + self.items.iter().map(of_item).sum::<usize>() + self.item_places.held_bytes();
        let run = self.run.as_ref().map_or(0, of_record) + self.ends.as_deref().map_or(0, of_map) + of_list(&self.notes);
        clocks + tracks + said + manifest + bundles + items + run
    }

    /// Where the run's describe items say `track` ends in `chain`, a hint for a reader to hold against the track's
    /// index; None where they say nothing, or two things.
    pub fn stated_end(&self, track: TrackId, chain: ChainRef) -> Option<&eventfull_core::TrackEndOwned> {
        self.ends.as_ref()?.get(&(track, chain))?.as_ref()
    }

    /// Every [Self::stated_end], by track and chain.
    pub fn stated_ends(&self) -> impl Iterator<Item = &eventfull_core::TrackEndOwned> {
        self.ends.iter().flat_map(|ends| ends.values().flatten())
    }
}

/// The definitions of a [Declared](eventfull_core::Declared) typed item; None for another item.
fn declared_of(item: &TypedItemOwned) -> Option<Vec<DescribeOwned>> {
    if !is_eventfull(item, DECLARED_PATH) {
        return None;
    }
    let declared = eventfull_core::DeclaredOwned::from_ww_bytes_owned(&item.value).ok()?;
    // a definition that doesn't decode is left out, as a typed item that doesn't is
    Some(declared.definitions.iter().filter_map(|d| DescribeOwned::from_ww_bytes_owned(d).ok()).collect())
}

/// What a typed item put in a project file belongs to, for a compact that drops removed runs' items.
pub(crate) enum ItemOf {
    /// A run's own item: its describe, a hint of one of its tracks, its lineage-off, a look of its items.
    Run(RunId),
    /// Definitions declared by a chain: the owners of the tracks among them.
    Declared(Vec<[u8; 32]>),
    /// What a gather says of a piece: of no use in another file.
    Gathered,
    /// Any other item: no run's.
    Other,
}

/// What `item` belongs to, see [ItemOf].
pub(crate) fn item_of(item: &TypedItemOwned) -> ItemOf {
    if let Some(definitions) = declared_of(item) {
        let owners = definitions
            .iter()
            .filter_map(|d| match d {
                DescribeOwned::Track(t) => Some(t.owner),
                _ => None,
            })
            .collect();
        return ItemOf::Declared(owners);
    }
    if is_eventfull(item, DEFINITIONS_GATHERED_PATH) {
        return ItemOf::Gathered;
    }
    let run = if is_eventfull(item, RUN_DESCRIBE_PATH) {
        run_described_by(item).map(|d| d.id)
    } else if is_eventfull(item, LINEAGE_OFF_PATH) {
        eventfull_core::LineageOff::from_ww_bytes_owned(&item.value).ok().map(|o| o.of)
    } else if is_eventfull(item, HINTS_PATH) {
        eventfull_core::HintedTrack::from_ww_bytes_owned(&item.value).ok().map(|h| h.run)
    } else if is_eventfull(item, TRACK_NOTE_PATH) {
        eventfull_core::TrackNoteOwned::from_ww_bytes_owned(&item.value).ok().map(|n| n.run)
    } else if is_eventfull(item, TRACK_ORIGIN_PATH) {
        eventfull_core::TrackOriginOwned::from_ww_bytes_owned(&item.value).ok().map(|o| o.run)
    } else {
        looks::run_of(item)
    };
    run.map_or(ItemOf::Other, ItemOf::Run)
}

/// The describe of a run that `item` is; None for another item.
pub(crate) fn run_described_by(item: &TypedItemOwned) -> Option<RunDescribeOwned> {
    is_eventfull(item, RUN_DESCRIBE_PATH).then(|| RunDescribeOwned::from_ww_bytes_owned(&item.value).ok())?
}

/// A definition of a chain holding many owners' tracks, read once for every reader of one owner's tracks: what such
/// a reader takes of it when the definition is another owner's, without decoding it ([Described::pass]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Passed {
    /// A track definition naming `owner` (zeros for the piece's), of number `number` and identity `id`; `entry` for an
    /// entry track's key.
    Track {
        owner: [u8; 32],
        number: u32,
        id: TrackId,
        entry: bool,
    },
    /// A clock definition of number `number` naming `owner`, not one without an owner: every reader decodes those.
    Clock { owner: [u8; 32], number: u32 },
    /// A map between the clocks of these numbers: of the owner of its clocks.
    Map { from: u32, to: u32 },
    /// A run's own typed item: its describe item (`describe`), a lineage-off or a hint.
    Run { run: RunId, describe: bool },
}

impl Passed {
    /// What definition `d` is to a reader of another owner's tracks; None for one every reader decodes.
    pub(crate) fn of_decoded(d: &DescribeOwned) -> Option<Self> {
        match d {
            DescribeOwned::Track(t) => Some(Self::Track {
                owner: t.owner,
                number: t.number.get(),
                id: track_def_id(t),
                entry: is_entry_key(&t.key),
            }),
            DescribeOwned::Clock(c) if c.owner != [0; 32] => Some(Self::Clock { owner: c.owner, number: c.number.get() }),
            DescribeOwned::Map(m) => Some(Self::Map { from: m.from.get(), to: m.to.get() }),
            DescribeOwned::Item(item) => match item_of(item) {
                ItemOf::Run(run) => Some(Self::Run { run, describe: is_eventfull(item, RUN_DESCRIBE_PATH) }),
                ItemOf::Declared(_) | ItemOf::Gathered | ItemOf::Other => None,
            },
            _ => None,
        }
    }
}

/// The tracks a run's describe item says lie in stream files of their own, with the run; None for a definition
/// `record` that is no such item.
pub(crate) fn stream_chains(record: &[u8]) -> Option<(RunId, Vec<TrackId>)> {
    let run = run_describe(record)?;
    let streams = run.manifest.iter().filter_map(|e| match e.chain {
        ChainRef::Stream(track) => Some(track),
        // a kind of chain this build doesn't know is refused by the read of its track, as in a file
        ChainRef::Shared | ChainRef::Unknown(_) => None,
    });
    Some((run.id, streams.collect()))
}

/// The run's describe item that `record` is; None for any other definition.
pub(crate) fn run_describe(record: &[u8]) -> Option<RunDescribeOwned> {
    let Ok(DescribeOwned::Item(item)) = DescribeOwned::from_ww_bytes_owned(record) else {
        return None;
    };
    is_eventfull(&item, RUN_DESCRIBE_PATH).then(|| RunDescribeOwned::from_ww_bytes_owned(&item.value).ok())?
}

/// A track a definition defines, as [tracks_defined] finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Defined {
    /// Its identity id
    pub id: TrackId,
    pub number: u32,
    /// Its owner, zeros for the piece's
    pub owner: [u8; 32],
    /// Whether its key is an entry track's
    pub entry: bool,
    /// Whether it is a series
    pub series: bool,
    /// Whether it is a clock map track ([eventfull_core::map_track_pair]), which an opening reads whole
    pub map: bool,
    /// What the live log's records of it are; None for a track that has none
    pub logged: Option<Logged>,
}

/// What a record of a track is to the live log ([crate::livelog]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logged {
    /// A mark: the live log's own track
    Marks,
    /// An item of an events track
    Items,
}

/// The tracks definition `record` defines, itself or in a [Declared](eventfull_core::Declared) item.
pub(crate) fn tracks_defined(record: &[u8]) -> Vec<Defined> {
    DescribeOwned::from_ww_bytes_owned(record).map_or_else(|_| Vec::new(), |d| tracks_defined_by(&d))
}

/// [tracks_defined] of a definition decoded already.
pub(crate) fn tracks_defined_by(d: &DescribeOwned) -> Vec<Defined> {
    defs_of(d, |t| Defined {
        id: track_def_id(t),
        number: t.number.get(),
        owner: t.owner,
        entry: is_entry_key(&t.key),
        series: matches!(t.kind, ww_tape::TrackKindOwned::Series(_)),
        map: eventfull_core::map_track_pair(t.key.get(), t.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()))).is_some(),
        logged: if t.key == store_key(crate::livelog::LIVE_LOG_NAME) {
            Some(Logged::Marks)
        } else {
            (matches!(t.kind, ww_tape::TrackKindOwned::Events(_)) && !is_entry_key(&t.key)).then_some(Logged::Items)
        },
    })
}

/// `track` of each track definition `d` defines, itself or in a [Declared](eventfull_core::Declared) item.
pub(crate) fn defs_of<T>(d: &DescribeOwned, track: impl Fn(&TrackDefOwned) -> T) -> Vec<T> {
    match d {
        DescribeOwned::Track(t) => vec![track(t)],
        DescribeOwned::Item(item) => declared_of(item)
            .unwrap_or_default()
            .iter()
            .filter_map(|d| match d {
                DescribeOwned::Track(t) => Some(track(t)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The wire version definition `d` states for the `eventfull_core` type whose values it stores, its track's items' or
/// its typed item's (ww_tape's `TypeRef::wire`), checked by [wire_refusal]: None for a definition of no such type, the
/// refusal for a wire this build doesn't read or none stated.
pub(crate) fn own_wire(d: &DescribeOwned) -> Result<Option<WireVersion>, Refused> {
    let core = eventfull_core::crate_version().crate_id;
    let stated = match d {
        DescribeOwned::Track(t) => match &t.items {
            ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. } => (ty.krate.crate_id == core).then_some(ty.wire),
            ItemsOwned::WireWeaver { api, wire, .. } => (api.crate_id == core).then_some(*wire),
            _ => None,
        },
        DescribeOwned::Item(item) => (item.ty.krate.crate_id == core).then_some(item.ty.wire),
        DescribeOwned::Producer(p) => return p.wire.and_then(tape_line_refusal).map_or(Ok(None), Err),
        _ => None,
    };
    match stated {
        None => Ok(None),
        Some(file) => wire_refusal(file).map_or(Ok(file), Err),
    }
}

/// The wire versions a piece's definitions state ([own_wire]), read once for every reader of the file: a reader passes over
/// other owners' definitions, and refuses a file for theirs too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Wires {
    /// The newest this build reads
    newest: Option<WireVersion>,
    /// Why it refuses the first it doesn't read
    refused: Option<Refused>,
}

impl Wires {
    /// What `d` alone states.
    pub(crate) fn of(d: &DescribeOwned) -> Self {
        let mut wires = Self::default();
        wires.take(d);
        wires
    }

    /// Take what definition `d` states.
    pub(crate) fn take(&mut self, d: &DescribeOwned) {
        match own_wire(d) {
            Ok(file) => self.newest = self.newest.max(file),
            Err(refused) => self.refused = self.refused.or(Some(refused)),
        }
    }
}

/// Why this build refuses values of `eventfull_core`'s types stored on wire `file`, by [eventfull_core::reads_wire].
/// None for a wire this build reads.
fn wire_refusal(file: Option<WireVersion>) -> Option<Refused> {
    let reads = eventfull_core::VERSION;
    (!eventfull_core::reads_wire(reads, file)).then_some(Refused::WireLine { krate: eventfull_core::crate_version().crate_id, file, reads })
}

/// Why this build refuses a tape whose producer states ww_tape wire `file`: a newer major line than ww_tape's
/// [WIRE](ww_tape::WIRE), whose definitions may have another shape. An older line reads. None for a line it reads.
pub(crate) fn tape_line_refusal(file: WireVersion) -> Option<Refused> {
    let reads = ww_tape::WIRE;
    (file.line.0 > reads.line.0).then_some(Refused::WireLine { krate: TAPE_CRATE, file: Some(file), reads })
}

/// The crate a tape's own wire line is of, as [Refused::WireLine] names it.
pub(crate) const TAPE_CRATE: &str = "ww_tape";

/// The encoded typed item of `eventfull_core`'s type at `path` with `value`.
fn item_record(path: &str, value: Vec<u8>) -> Result<Vec<u8>, StoreError> {
    DescribeOwned::Item(eventfull_item(path, value)).to_ww_bytes_owned().map_err(StoreError::Encode)
}

/// Most track ids in one describe record: a reader takes the union. The records before the last stay as they were
/// when a track is added, so a project run puts again only the last, at most this many ids.
const MANIFEST_TRACKS_MAX: usize = 64;

/// A typed item of `eventfull_core`'s type at `path`.
fn eventfull_item(path: &str, value: Vec<u8>) -> TypedItemOwned {
    TypedItemOwned { ty: eventfull_core::type_ref_owned(path), value }
}

/// Whether a typed item is of `eventfull_core`'s type at `path`, of whatever version.
fn is_eventfull(item: &TypedItemOwned, path: &str) -> bool {
    is_of_eventfull(item) && item.ty.path == path
}

/// Whether a typed item is of a type of `eventfull_core`, of whatever version.
fn is_of_eventfull(item: &TypedItemOwned) -> bool {
    item.ty.krate.crate_id == eventfull_core::crate_version().crate_id
}

/// What a run's definitions and typed items say, merged in chain order: a definition replaces an earlier one of the
/// same slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    /// The producer's name.
    pub producer: Option<String>,
    /// Clocks by number. A reader of one owner's tracks among many ([TrackOwner::Of]) takes that owner's alone, and in
    /// a run of an older build those without an owner too, which such a build shared among all runs of a file.
    pub clocks: BTreeMap<u32, Clock>,
    /// Maps by (from, to) clock number, between [Self::clocks].
    pub maps: BTreeMap<(u32, u32), ClockMap>,
    /// The clocks without an owner in pieces of another, and the maps between them
    shared: SharedClocks,
    /// Whether the run's describe says that the run owns its clocks: none of [Self::shared] is its own then
    owns_clocks: bool,
    /// Where the run's describe items say its tracks end, by track and chain; None for a track and chain that two of
    /// them say differently: ignored
    ends: Option<Box<StatedEnds>>,
    /// Tracks by number. A closed run lists them in the order they were added in, whatever file holds each: the same
    /// numbers however far the run is open, and those its writer has once the run is reopened, so that the number after
    /// the highest is free there. While this process writes the run, they are the producer's numbers.
    ///
    /// Where the file does not say when a track with a stream file of its own was added (written by an older build, or its
    /// definition refused by the project's writer then), it comes after those the file says it of, in the order of the
    /// numbers the stream files give. A gather, a close or a reopen that writes the order down keeps it; the numbers
    /// themselves may change then.
    pub tracks: BTreeMap<u32, TrackDefOwned>,
    /// The run's id, as its describe holds it.
    pub id: Option<RunId>,
    pub run: Option<RunRecordOwned>,
    /// Some when the run read inputs and kept no lineage: what it read is not known.
    pub lineage_off: Option<eventfull_core::LineageOff>,
    /// The producer's hints by track; a later item for a track replaces an earlier one.
    pub hints: BTreeMap<TrackId, eventfull_core::TrackHints>,
    /// The producer's notes by track ([TRACK_NOTE_PATH]); of a track's notes the one of the highest revision.
    pub track_notes: BTreeMap<TrackId, eventfull_core::TrackNoteOwned>,
    /// Where each track's items come from, name and value in the producer's order ([TRACK_ORIGIN_PATH]); of a track's
    /// origins the one of the highest revision.
    pub track_origins: BTreeMap<TrackId, Vec<(String, String)>>,
    /// The revision of each of [Self::track_origins]
    origin_revisions: BTreeMap<TrackId, u32>,
    /// The run's chains and their tracks: the union of every manifest read.
    pub manifest: BTreeMap<ChainRef, BTreeSet<TrackId>>,
    /// The API bundles by hash, encoded (`ww_self`'s `ApiBundle` in shrink_wrap): what a track's item type names by its
    /// `bundle` hash, for a reader that decodes items by field.
    pub bundles: BTreeMap<Vec<u8>, Arc<[u8]>>,
    /// Typed items not of `eventfull_core`, and of it where they don't decode; in file order, each once.
    pub items: Vec<TypedItemOwned>,
    /// Where each of [Self::items] is
    item_places: ItemPlaces,
    /// What the store noted about the run, each once.
    pub notes: Vec<StoreNote>,
    /// Tracks of other owners it passed over, by identity, with the owner each names: there, but not its to read. A
    /// reader of one owner's tracks among many ([TrackOwner::Of]) lists none: those are the other runs' of the same
    /// project file, which knows them, and a list in each reader would grow with the runs times their tracks.
    pub others: BTreeMap<TrackId, [u8; 32]>,
    /// The number of each track by identity id
    by_id: BTreeMap<eventfull_core::TrackId, u32>,
    /// Records taken that changed what it says
    changes: Changes,
    /// Those of them that may have changed what it says of clocks
    clock_changes: Changes,
    /// Whose tracks it takes
    owner: TrackOwner,
    /// The owner of the piece whose records it takes; none when not known (a piece whose head is lost)
    piece: Option<ww_tape::OwnerId>,
    /// The newest wire version of `eventfull_core`'s types its records stated ([own_wire])
    wire: Option<WireVersion>,
    /// Why this build refuses the first record of `eventfull_core`'s types it met that it doesn't read ([wire_refusal])
    refused: Option<Refused>,
}

/// The clocks of a project file that name no owner, by number, and the maps between them: those of its own entries, and
/// in a file an older build wrote those of its runs, one per key, the last written in force.
#[derive(Debug, Clone, Default, PartialEq)]
struct SharedClocks {
    clocks: BTreeMap<u32, Clock>,
    maps: BTreeMap<(u32, u32), ClockMap>,
}

/// Whose tracks a reader takes from a chain: one chain may hold the tracks of many owners, a ww_tape track definition
/// naming its owner, or none for the piece's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackOwner {
    /// The pieces' own tracks: those naming no owner, or the piece's (a run's own chain, a lone tape).
    #[default]
    Piece,
    /// One owner's tracks among those of many: those naming it, and in its own pieces those naming none (a run in a
    /// project file, by [RunId::to_tape]).
    Of(ww_tape::OwnerId),
    /// The pieces' own tracks, and the entry tracks of every owner ([crate::project]): what a project's open replays.
    /// No run's describe items are taken.
    Entries,
}

/// Whose a clock definition is to a reader of one owner's tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockOf {
    /// The reader's
    Own,
    /// Nobody's: it names no owner, in a piece of another
    Shared,
}

/// A count of changes, not part of what definitions say: any two are equal.
#[derive(Debug, Clone, Copy, Default)]
struct Changes(u64);

impl PartialEq for Changes {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The places of typed items in their list, by hash: a project file with many runs gives the reader of each run the items
/// of all of them, and a search of the list for each would cost the square of their count (CORE-250).
#[derive(Debug, Clone, Default)]
struct ItemPlaces {
    by_hash: HashMap<u64, Vec<usize>>,
    /// Items of the list whose places it has
    known: usize,
}

impl PartialEq for ItemPlaces {
    /// It follows from the list, which is compared by itself.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl ItemPlaces {
    /// About how many bytes the places take: an entry of the table and a list of its own for each.
    fn held_bytes(&self) -> usize {
        // a list of one place has room for four
        self.by_hash.capacity() * (size_of::<(u64, Vec<usize>)>() + 1) + self.by_hash.len() * 4 * size_of::<usize>()
    }

    /// Add `item` to `items` unless it is there; whether it was added.
    fn push_new(&mut self, items: &mut Vec<TypedItemOwned>, item: &TypedItemOwned) -> bool {
        // the list is open to its readers: one changed in length is looked through anew
        if self.known != items.len() {
            self.by_hash.clear();
            for (at, item) in items.iter().enumerate() {
                self.by_hash.entry(hash_of(item)).or_default().push(at);
            }
        }
        let places = self.by_hash.entry(hash_of(item)).or_default();
        let is_new = !places.iter().any(|at| items.get(*at) == Some(item));
        if is_new {
            places.push(items.len());
            items.push(item.clone());
        }
        self.known = items.len();
        is_new
    }
}

fn hash_of(item: &TypedItemOwned) -> u64 {
    let mut hasher = DefaultHasher::new();
    item.hash(&mut hasher);
    hasher.finish()
}

/// Whether `rows` fit a [TrackOrigin](eventfull_core::TrackOrigin): few enough, each name given once, not empty and
/// short enough, each value short enough.
fn origin_fits(rows: &[(String, String)]) -> bool {
    let named = |(at, (name, value)): (usize, &(String, String))| {
        !name.is_empty()
            && name.len() <= eventfull_core::TRACK_ORIGIN_NAME_MAX
            && value.len() <= eventfull_core::TRACK_ORIGIN_VALUE_MAX
            && !rows.iter().take(at).any(|(before, _)| before == name)
    };
    rows.len() <= eventfull_core::TRACK_ORIGIN_ROWS_MAX && rows.iter().enumerate().all(named)
}

/// The revision a note on or an origin of `track` takes, `next` holding the next one of each track. Refused
/// ([Refused::TooMany]) past the last number.
fn next_revision(next: &mut BTreeMap<TrackId, u32>, track: TrackId) -> Result<u32, StoreError> {
    let next = next.entry(track).or_default();
    let revision = *next;
    *next = revision.checked_add(1).ok_or(StoreError::Refused(Refused::TooMany))?;
    Ok(revision)
}

/// Put `value` at `key`; whether that changed the map.
fn put<K: Ord, V: PartialEq>(map: &mut BTreeMap<K, V>, key: K, value: V) -> bool {
    if map.get(&key) == Some(&value) {
        return false;
    }
    map.insert(key, value);
    true
}

/// The track about others that `note` names.
fn own_track(note: &StoreNote) -> Option<TrackId> {
    match note {
        StoreNote::OriginMap { map, .. } | StoreNote::OriginBySource { map, .. } | StoreNote::FeedNumbers { map, .. } => Some(*map),
        StoreNote::FloatSeries { .. }
        | StoreNote::Backfill { .. }
        | StoreNote::Straightened { .. }
        | StoreNote::ReadUpTo { .. }
        | StoreNote::ByModule
        | StoreNote::Unknown(_) => None,
    }
}

impl Described {
    /// The tracks that eventfull wrote about other tracks of the run, as its notes say
    /// ([Store::own_tracks](crate::Store::own_tracks)).
    pub fn own_tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.notes.iter().filter_map(own_track)
    }

    /// Whether a module made the run, or the run it is a copy of ([StoreNote::ByModule]).
    pub fn by_module(&self) -> bool {
        self.notes.contains(&StoreNote::ByModule)
    }

    /// Build the map of the tracks anew with full nodes: definitions come in ascending order of number, and a map that
    /// grows at its end leaves its nodes half empty, each place 800 bytes.
    pub(crate) fn pack(&mut self) {
        self.tracks = core::mem::take(&mut self.tracks).into_iter().collect();
    }

    /// Take one definition or typed item; variants this reader doesn't know are skipped.
    pub fn take(&mut self, record: &[u8]) -> Result<(), StoreError> {
        let d = DescribeOwned::from_ww_bytes_owned(record).map_err(StoreError::Encode)?;
        self.take_decoded(&d)
    }

    /// [Self::take] of a definition decoded already: one decoded once for many readers.
    pub(crate) fn take_decoded(&mut self, d: &DescribeOwned) -> Result<(), StoreError> {
        // a record of eventfull_core's types this build doesn't read is not taken: the reader refuses the file
        match own_wire(d) {
            Ok(file) => self.wire = self.wire.max(file),
            Err(refused) => {
                self.refused = self.refused.or(Some(refused));
                return Ok(());
            }
        }
        let changed = match d {
            DescribeOwned::Producer(p) => {
                let changed = self.producer.as_ref() != Some(&p.name);
                self.producer = Some(p.name.clone());
                changed
            }
            DescribeOwned::Bundle { hash, bytes } => {
                let changed = !self.bundles.contains_key(hash);
                if changed {
                    self.bundles.insert(hash.clone(), Arc::from(bytes.as_slice()));
                }
                changed
            }
            // the live log's own: not the run's
            DescribeOwned::Clock(c) if c.number.get() == LIVE_LOG_CLOCK => false,
            DescribeOwned::Track(t) if t.number.get() == LIVE_LOG_TRACK => false,
            DescribeOwned::Track(t) if !self.owns(&t.owner, &t.key) => {
                let other = self.note_other(track_def_id(t), t.owner);
                self.forget(t.number.get()) || other
            }
            DescribeOwned::Clock(c) => self.take_clock(c)?,
            DescribeOwned::Map(m) => self.take_map(m)?,
            DescribeOwned::Track(t) if self.tracks.get(&t.number.get()) == Some(t) => false,
            DescribeOwned::Track(t) => {
                let number = t.number.get();
                if let Some(old) = self.tracks.get(&number)
                    && self.by_id.get(&track_def_id(old)) == Some(&number)
                {
                    self.by_id.remove(&track_def_id(old));
                }
                self.others.remove(&track_def_id(t));
                self.by_id.insert(track_def_id(t), number);
                self.tracks.insert(number, t.clone());
                true
            }
            DescribeOwned::Item(item) => self.take_item(item)?,
            _ => false,
        };
        self.changes.0 += u64::from(changed);
        // an item may own the clocks, or say who made the run
        let of_clocks = matches!(d, DescribeOwned::Clock(_) | DescribeOwned::Item(_));
        self.clock_changes.0 += u64::from(changed && of_clocks);
        Ok(())
    }

    /// Take clock definition `c` when it is the reader's, or one without an owner; whether that changed anything.
    fn take_clock(&mut self, c: &ClockDefOwned) -> Result<bool, StoreError> {
        let number = c.number.get();
        let whose = match self.owner {
            TrackOwner::Piece | TrackOwner::Entries => ClockOf::Own,
            TrackOwner::Of(o) if o.0 == c.owner => ClockOf::Own,
            TrackOwner::Of(o) if c.owner == [0; 32] && self.piece == Some(o) => ClockOf::Own,
            TrackOwner::Of(_) if c.owner == [0; 32] => ClockOf::Shared,
            TrackOwner::Of(_) => return Ok(self.forget_clock(number)),
        };
        let clock = clock_from_tape(c)?;
        if whose == ClockOf::Own {
            let was_shared = self.shared.clocks.remove(&number).is_some();
            return Ok(put(&mut self.clocks, number, clock) || was_shared);
        }
        if self.owns_clocks {
            // a number an own clock had is that clock's no more
            let had = self.clocks.remove(&number).is_some();
            return Ok(put(&mut self.shared.clocks, number, clock) || had);
        }
        put(&mut self.shared.clocks, number, clock.clone());
        Ok(put(&mut self.clocks, number, clock))
    }

    /// Take map definition `m` when both its clocks are the reader's own, or both without an owner; whether that changed
    /// anything. One between other clocks is another owner's: passed over in a file of many, refused in a chain of one.
    fn take_map(&mut self, m: &ClockMapOwned) -> Result<bool, StoreError> {
        let pair = (m.from.get(), m.to.get());
        let shared = self.shared.clocks.get(&pair.0).zip(self.shared.clocks.get(&pair.1));
        let own = |n: &u32| self.clocks.get(n).filter(|_| !self.shared.clocks.contains_key(n));
        let (from, to, is_shared) = match (shared, own(&pair.0).zip(own(&pair.1))) {
            (Some((from, to)), _) => (from.key(), to.key(), true),
            (None, Some((from, to))) => (from.key(), to.key(), false),
            (None, None) if matches!(self.owner, TrackOwner::Of(_)) => return Ok(false),
            (None, None) => return Err(StoreError::Refused(Refused::UnknownClockNumber { number: pair.0.max(pair.1) })),
        };
        let segments = m
            .segments
            .iter()
            .map(segment_from_tape)
            .collect::<Option<Vec<_>>>()
            .ok_or(StoreError::Refused(Refused::BadMap))?;
        let map = ClockMap::new(from, to, segments).map_err(|_e| StoreError::Refused(Refused::BadMap))?;
        if is_shared {
            let changed = put(&mut self.shared.maps, pair, map.clone());
            return Ok(if self.owns_clocks {
                changed
            } else {
                put(&mut self.maps, pair, map)
            });
        }
        Ok(put(&mut self.maps, pair, map))
    }

    /// Clock number `number` is another owner's: one held under that number is no longer there, nor are its maps;
    /// whether that changed anything.
    fn forget_clock(&mut self, number: u32) -> bool {
        let held = self.clocks.remove(&number).is_some() | self.shared.clocks.remove(&number).is_some();
        if held {
            let others = |(from, to): &(u32, u32), _: &mut ClockMap| *from != number && *to != number;
            self.maps.retain(others);
            self.shared.maps.retain(others);
        }
        held
    }

    /// The run's describe says that it owns its clocks: those without an owner are not its own; whether that changed
    /// anything.
    fn own_clocks(&mut self) -> bool {
        if core::mem::replace(&mut self.owns_clocks, true) {
            return false;
        }
        let shared = &self.shared;
        self.clocks.retain(|n, _| !shared.clocks.contains_key(n));
        self.maps.retain(|pair, _| !shared.maps.contains_key(pair));
        true
    }

    /// Whether the run's describe says that the run owns its clocks: a build before
    /// [WIRE_OF_OWNED_CLOCKS](eventfull_core::WIRE_OF_OWNED_CLOCKS) shared one definition per key among all runs.
    pub fn owns_clocks(&self) -> bool {
        self.owns_clocks
    }

    /// The clock of number `number` when the run, of an older build, shares it with the other runs of the file.
    pub(crate) fn shared_clock(&self, number: u32) -> Option<&Clock> {
        self.shared.clocks.get(&number).filter(|_| !self.owns_clocks)
    }

    /// Whether a clock it knows has number `number`, its own or one without an owner.
    pub(crate) fn holds_clock(&self, number: u32) -> bool {
        self.clocks.contains_key(&number) || self.shared.clocks.contains_key(&number)
    }

    /// The number of the clock of key `key`: the run's own before one it shares.
    pub(crate) fn clock_of_key(&self, key: ClockKey) -> Option<u32> {
        // an own clock is defined after the shared one of its key, under a higher number
        self.clocks.iter().rev().find(|(_, c)| c.key() == key).map(|(n, _)| *n)
    }

    /// [Self::take] of the API bundle of hash `hash` read once for many readers: its bytes are shared, not copied.
    pub(crate) fn take_bundle(&mut self, hash: &[u8], bytes: &Arc<[u8]>) {
        if !self.bundles.contains_key(hash) {
            self.bundles.insert(hash.to_vec(), Arc::clone(bytes));
            self.changes.0 += 1;
        }
    }

    /// Nothing described yet, taking the tracks of `owner`.
    pub fn of(owner: TrackOwner) -> Self {
        Self { owner, ..Self::default() }
    }

    /// Whose tracks it takes.
    pub fn owner(&self) -> TrackOwner {
        self.owner
    }

    /// The records taken next are of a piece of `owner`; none when it is not known.
    /// The number of the entry track `name` of the pieces' own ([crate::project]), when it is held.
    pub fn entry_track(&self, name: &str) -> Option<u32> {
        let key = store_key(name);
        self.tracks.iter().find(|(_, t)| t.key == key && t.owner == [0; 32]).map(|(n, _)| *n)
    }

    /// The wire version of `eventfull_core`'s types that the entry track `name` states ([Self::entry_track]).
    pub(crate) fn entry_track_wire(&self, name: &str) -> Option<WireVersion> {
        let track = self.entry_track(name).and_then(|n| self.tracks.get(&n))?;
        match &track.items {
            ItemsOwned::ShrinkWrap(ty) => ty.wire,
            _ => None,
        }
    }

    /// Whether track `number` is an entry track ([crate::project]): its items are [Entry](eventfull_core::Entry)
    /// records, read in the order written, not an events track's items.
    pub(crate) fn is_entry_track(&self, number: u32) -> bool {
        self.tracks
            .get(&number)
            .is_some_and(|t| t.key == store_key(crate::project::PROJECT_TRACK) || t.key == store_key(crate::project::FACTS_TRACK))
    }

    /// Whether track `number` is the live log's mark track ([crate::livelog]): the store's number for it in a run's
    /// own chain, a track of its key in a project file.
    pub(crate) fn is_log_track(&self, number: u32) -> bool {
        number == LIVE_LOG_TRACK || self.tracks.get(&number).is_some_and(|t| t.key == store_key(crate::livelog::LIVE_LOG_NAME))
    }

    /// What the live log's records of track `number` are; None for a track it holds none of.
    pub(crate) fn logged(&self, number: u32) -> Option<Logged> {
        if self.is_log_track(number) {
            return Some(Logged::Marks);
        }
        let events = self.tracks.get(&number).is_some_and(|t| matches!(t.kind, ww_tape::TrackKindOwned::Events(_)));
        (events && !self.is_entry_track(number)).then_some(Logged::Items)
    }

    pub(crate) fn at_piece(&mut self, owner: Option<ww_tape::OwnerId>) {
        self.piece = owner;
    }

    /// Whether a track definition naming `owner` (zeros for the piece's) under `key` is one it takes.
    fn owns(&self, owner: &[u8; 32], key: &ww_tape::TrackKey) -> bool {
        self.owns_named(owner, is_entry_key(key))
    }

    /// [Self::owns] of a track whose key is an entry track's when `entry`.
    fn owns_named(&self, owner: &[u8; 32], entry: bool) -> bool {
        let piece = self.piece.is_some_and(|p| p.0 == *owner);
        let unnamed = *owner == [0; 32];
        match self.owner {
            TrackOwner::Piece => unnamed || piece,
            TrackOwner::Entries => unnamed || piece || entry,
            // a run's facts track is the project's record of it, read on the project's open
            TrackOwner::Of(o) => (o.0 == *owner || (unnamed && self.piece == Some(o))) && !entry,
        }
    }

    /// Take what the definitions of a piece state of their wires, those it passes over among them.
    pub(crate) fn take_wires(&mut self, wires: &Wires) {
        self.wire = self.wire.max(wires.newest);
        self.refused = self.refused.or(wires.refused);
    }

    /// Take a definition read once for many readers ([Passed]) when it is not of the tracks it takes, as [Self::take]
    /// takes it, without decoding it; false, taking nothing, when it is: [Self::take] it then.
    pub(crate) fn pass(&mut self, passed: &Passed) -> bool {
        let TrackOwner::Of(_) = self.owner else { return false };
        match *passed {
            Passed::Track { owner, number, entry, .. } => {
                if number != LIVE_LOG_TRACK && self.owns_named(&owner, entry) {
                    return false;
                }
                if number != LIVE_LOG_TRACK {
                    let changed = self.forget(number);
                    self.changes.0 += u64::from(changed);
                }
                true
            }
            Passed::Clock { owner, number } => {
                if TrackOwner::Of(ww_tape::OwnerId(owner)) == self.owner {
                    return false;
                }
                let changed = self.forget_clock(number);
                self.changes.0 += u64::from(changed);
                self.clock_changes.0 += u64::from(changed);
                true
            }
            Passed::Map { from, to } => !(self.holds_clock(from) && self.holds_clock(to)),
            Passed::Run { run, .. } => !self.owns_run(run),
        }
    }

    /// Whether an item about run `run` is of the tracks it takes: of its owner, or in a piece of no known owner.
    fn owns_run(&self, run: RunId) -> bool {
        let owner = run.to_tape();
        match self.owner {
            TrackOwner::Piece => self.piece.is_none_or(|p| p == owner),
            TrackOwner::Of(o) => o == owner,
            TrackOwner::Entries => false,
        }
    }

    /// Whether the records and chunks of track number `number` are of the tracks it takes: a track it holds, or one
    /// of the store's own numbers in a run's chain.
    pub(crate) fn reads(&self, number: u32) -> bool {
        self.tracks.contains_key(&number) || (self.owner == TrackOwner::Piece && number >= crate::input::LINEAGE_TRACK)
    }

    /// Whether the chunks of track number `number` go to the reader's lists of chunks: those of a track it reads, but
    /// not of a grid, whose tiles share item numbers and are read by tile ([is_grid]).
    pub(crate) fn lists_chunks(&self, number: u32) -> bool {
        self.reads(number) && !self.tracks.get(&number).is_some_and(is_grid)
    }

    /// Whether track number `number` is a grid the reader reads ([is_grid]): its blocks stay out of the lists of
    /// chunks, and a refresh that finds some names it changed (CORE-178).
    pub(crate) fn reads_grid(&self, number: u32) -> bool {
        self.reads(number) && self.tracks.get(&number).is_some_and(is_grid)
    }

    /// List track `id` of another owner `owner` among [Self::others], unless it takes one owner's tracks among many;
    /// whether that changed the list.
    fn note_other(&mut self, id: TrackId, owner: [u8; 32]) -> bool {
        if matches!(self.owner, TrackOwner::Of(_)) {
            return false;
        }
        self.others.insert(id, owner) != Some(owner)
    }

    /// A definition of another owner's track numbered `number`: a track it holds under that number is no longer
    /// there; whether that changed anything.
    fn forget(&mut self, number: u32) -> bool {
        let Some(old) = self.tracks.remove(&number) else { return false };
        if self.by_id.get(&track_def_id(&old)) == Some(&number) {
            self.by_id.remove(&track_def_id(&old));
        }
        true
    }

    /// Records taken so far that changed what it says: equal counts of one reader say the same.
    pub fn changes(&self) -> u64 {
        self.changes.0
    }

    /// [Self::changes] that may have changed which clocks it defines or whose they are, none for a map or a track alone.
    pub(crate) fn clock_changes(&self) -> u64 {
        self.clock_changes.0
    }

    /// The newest wire version of `eventfull_core`'s types its records state, as each track and typed item states
    /// its type's (ww_tape's `TypeRef::wire`); None in a tape of another writer.
    pub fn wire(&self) -> Option<WireVersion> {
        self.wire
    }

    /// Why a reader refuses the file whose records it took: a record of `eventfull_core`'s types on a wire this build
    /// doesn't read ([Refused::WireLine]). None for a file it reads, and for a tape of another writer.
    pub fn refused(&self) -> Option<Refused> {
        self.refused
    }

    /// Take a typed item; whether that changed anything but what the definitions it declares changed.
    fn take_item(&mut self, item: &TypedItemOwned) -> Result<bool, StoreError> {
        if let Some(definitions) = declared_of(item) {
            // a definition read stands; a later one replaces what this takes
            for d in definitions {
                let held = match &d {
                    DescribeOwned::Clock(c) => self.holds_clock(c.number.get()),
                    DescribeOwned::Map(m) => {
                        let pair = (m.from.get(), m.to.get());
                        self.maps.contains_key(&pair) || self.shared.maps.contains_key(&pair)
                    }
                    DescribeOwned::Track(t) => self.tracks.contains_key(&t.number.get()),
                    _ => false,
                };
                if !held {
                    self.take_decoded(&d)?;
                }
            }
            return Ok(false);
        }
        let changed = if is_eventfull(item, RUN_DESCRIBE_PATH)
            && let Ok(d) = RunDescribeOwned::from_ww_bytes_owned(&item.value)
        {
            let owns_clocks = item.ty.wire.is_some_and(|w| w >= eventfull_core::WIRE_OF_OWNED_CLOCKS);
            // both are taken: neither short-circuits the other
            self.owns_run(d.id) && (self.take_describe(d) | (owns_clocks && self.own_clocks()))
        } else if is_eventfull(item, LINEAGE_OFF_PATH)
            && let Ok(off) = eventfull_core::LineageOff::from_ww_bytes_owned(&item.value)
        {
            if !self.owns_run(off.of) {
                return Ok(false);
            }
            let changed = self.lineage_off.as_ref() != Some(&off);
            self.lineage_off = Some(off);
            changed
        } else if is_eventfull(item, HINTS_PATH)
            && let Ok(h) = eventfull_core::HintedTrack::from_ww_bytes_owned(&item.value)
        {
            self.owns_run(h.run) && put(&mut self.hints, h.track, h.hints)
        } else if is_eventfull(item, TRACK_NOTE_PATH)
            && let Ok(n) = eventfull_core::TrackNoteOwned::from_ww_bytes_owned(&item.value)
        {
            let newest = self.track_notes.get(&n.track).is_none_or(|held| held.revision <= n.revision);
            self.owns_run(n.run) && newest && put(&mut self.track_notes, n.track, n)
        } else if is_eventfull(item, TRACK_ORIGIN_PATH)
            && let Ok(o) = eventfull_core::TrackOriginOwned::from_ww_bytes_owned(&item.value)
        {
            let newest = self.origin_revisions.get(&o.track).is_none_or(|held| *held <= o.revision);
            if !self.owns_run(o.run) || !newest {
                return Ok(false);
            }
            let rows = o.rows.into_iter().map(|d| (d.name, d.value)).collect();
            let revised = put(&mut self.origin_revisions, o.track, o.revision);
            put(&mut self.track_origins, o.track, rows) || revised
        } else if is_eventfull(item, DEFINITIONS_GATHERED_PATH) {
            // of the file's pieces, nothing of a run
            false
        } else if looks::run_of(item).is_some_and(|run| !self.owns_run(run)) {
            false
        } else {
            self.item_places.push_new(&mut self.items, item)
        };
        Ok(changed)
    }

    /// Take a run's describe item: its id and record, the union of its notes and manifest; whether that changed
    /// anything.
    fn take_describe(&mut self, d: RunDescribeOwned) -> bool {
        let mut changed = self.id != Some(d.id) || self.run.as_ref() != Some(&d.record);
        self.id = Some(d.id);
        self.run = Some(d.record);
        for note in d.notes {
            if !self.notes.contains(&note) {
                self.notes.push(note);
                changed = true;
            }
        }
        for c in d.manifest {
            let held = self.manifest.entry(c.chain).or_default();
            for t in c.tracks {
                changed |= held.insert(t);
            }
        }
        // a hint, held against the index by the read that uses it: no change to tell
        for e in d.ends {
            match self.ends.get_or_insert_default().entry((e.track, e.chain)) {
                std::collections::btree_map::Entry::Vacant(v) => _ = v.insert(Some(e)),
                std::collections::btree_map::Entry::Occupied(mut o) => {
                    if o.get().as_ref() != Some(&e) {
                        o.insert(None);
                    }
                }
            }
        }
        changed
    }

    /// The numbers whose chunks it reads that its tracks of identity id `id` have, and whether it reads the store's
    /// own numbers too, which no definition of it names ([Self::reads]).
    pub(crate) fn numbers_of(&self, id: eventfull_core::TrackId) -> (Vec<u32>, bool) {
        let numbers = if self.has_one_number_an_id() {
            let is_listed = |n: &u32| self.tracks.get(n).is_some_and(|d| !is_grid(d));
            self.number_of(id).filter(is_listed).into_iter().collect()
        } else {
            self.tracks.iter().filter(|(_, d)| track_def_id(d) == id && !is_grid(d)).map(|(n, _)| *n).collect()
        };
        (numbers, self.owner == TrackOwner::Piece)
    }

    /// Whether no two tracks are of one identity: [Self::by_id] then holds every track's.
    fn has_one_number_an_id(&self) -> bool {
        self.by_id.len() == self.tracks.len()
    }

    /// The identity ids of its tracks, some more than once.
    pub(crate) fn track_ids(&self) -> impl Iterator<Item = u64> {
        // where two tracks are of one identity, the ids of the others are not all known by it
        let others = self.tracks.values().filter(|_| !self.has_one_number_an_id()).map(|d| track_def_id(d).0);
        self.by_id.keys().map(|id| id.0).chain(others)
    }

    /// The number of the track with identity id `id`.
    pub(crate) fn number_of(&self, id: eventfull_core::TrackId) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// The track with identity id `id`.
    pub fn track_by_id(&self, id: eventfull_core::TrackId) -> Option<&TrackDefOwned> {
        self.by_id.get(&id).and_then(|n| self.tracks.get(n))
    }
}

/// Whether track `def` is a grid: a series with fixed axes beside time (ww_tape's FMT-15), its chunks one tile each.
pub fn is_grid(def: &TrackDefOwned) -> bool {
    matches!(&def.kind, ww_tape::TrackKindOwned::Series(s) if !s.axes.is_empty())
}

/// The dimensions of a track that producer `producer` derives from track `input` as its result `instance`.
///
/// In canonical order: `input` the input's key, `input.NAME` each of the input's dimensions, `instance` unless it is
/// 0, and `producer`.
///
/// The result's identity is so a function of its input's and its instance alone: results of two inputs are two
/// tracks, also of inputs of one label; a rerun of one instance over the same input is the same track. Two instances
/// over one input are two tracks side by side, such as two spectrograms of one sound with other settings. Instance 0
/// adds no dimension, so the first result keeps the identity it had before instances. The label names the result,
/// never tells it apart.
pub fn derived_dimensions(input: &TrackDefOwned, producer: &str, instance: u32) -> Vec<DimensionOwned> {
    let carried = input
        .dimensions
        .iter()
        .map(|d| DimensionOwned { name: format!("input.{}", d.name), value: d.value.clone() });
    let mut dimensions: Vec<DimensionOwned> = carried.collect();
    dimensions.push(DimensionOwned {
        name: "input".to_owned(),
        value: format!("key {:#x}", input.key.0),
    });
    if instance != 0 {
        dimensions.push(DimensionOwned { name: "instance".to_owned(), value: instance.to_string() });
    }
    dimensions.push(DimensionOwned { name: "producer".to_owned(), value: producer.to_owned() });
    dimensions.sort_by(|a, b| a.name.cmp(&b.name));
    dimensions
}

/// The identity id of a ww_tape track definition.
pub fn track_def_id(def: &TrackDefOwned) -> eventfull_core::TrackId {
    let dims = def.dimensions.iter().map(|d| ww_tape::Dimension { name: &d.name, value: &d.value });
    eventfull_core::TrackId(ww_tape::track_id(def.key, dims).get())
}

#[cfg(test)]
mod tests {
    use eventfull_core::{HintedTrack, LineageOff, RunId, TrackHints, TrackId};
    use eventfull_time::{Tick, TickSpan};
    use shrink_wrap::prelude::*;

    use super::{DescribeState, Described, HINTS_PATH, LINEAGE_OFF_PATH, Scope, Seen, TrackOwner, item_record};
    use crate::error::{Refused, StoreError};

    const A: RunId = RunId { record: [0xa1; 16], nonce: 1 };
    const B: RunId = RunId { record: [0xb2; 16], nonce: 2 };

    /// A clock that counts places and no time goes to ww_tape's record and back; one with a rate is refused.
    #[test]
    fn a_clock_of_places_has_no_rate() {
        let rows = eventfull_time::Clock::places(eventfull_time::ClockKey(7), "rows".to_owned());
        let mut def = super::clock_to_tape(1, &rows);
        assert_eq!((def.origin, def.time_rate(), def.time_resolution()), (ww_tape::ClockOrigin::Order, None, None));
        assert_eq!(super::clock_from_tape(&def).expect("reads"), rows);
        def.rate = exact_units::Magnitude::pow10(9).into();
        let refused = super::clock_from_tape(&def).expect_err("a rate");
        assert!(matches!(refused, StoreError::Clock(eventfull_time::ClockError::PlacesRate)), "{refused}");
    }

    /// Settings of value `value` whose type's bundle has the hash `bundle`.
    fn settings(bundle: u8, value: u8) -> ww_tape::TypedItemOwned {
        let krate = ww_version::FullVersionOwned::new("maker".into(), ww_version::VersionOwned::new(0, 1, 0));
        let ty = ww_tape::TypeRefOwned {
            bundle: vec![bundle; 8],
            krate,
            path: "Settings".into(),
            wire: None,
        };
        ww_tape::TypedItemOwned { ty, value: vec![value] }
    }

    /// Typed items stay in file order, each once, also after a reader changed the list; each is compared with those of its
    /// hash alone, not with all before it.
    #[test]
    fn typed_items_are_kept_once_and_found_by_hash() {
        let mut d = Described::of(TrackOwner::Of(A.to_tape()));
        let all: Vec<_> = (0..250).flat_map(|value| [settings(1, value), settings(2, value)]).collect();
        let take = |d: &mut Described, item: &ww_tape::TypedItemOwned| {
            let before = d.changes();
            d.take_decoded(&super::DescribeOwned::Item(item.clone())).expect("taken");
            d.changes() != before
        };
        assert!(all.iter().all(|item| take(&mut d, item)));
        assert!(!all.iter().any(|item| take(&mut d, item)), "each once");
        assert_eq!(d.items, all);
        assert!(d.item_places.by_hash.values().all(|places| places.len() == 1), "no two share a hash");
        d.items.remove(0);
        assert!(take(&mut d, &settings(1, 0)), "no longer in the list");
        assert!(!take(&mut d, &settings(2, 249)), "still in it");
        assert_eq!(d.items.last(), Some(&settings(1, 0)));
    }

    /// The describe item that says where a run's tracks end changes nothing of what a reader holds of the run: no
    /// reader is told of a change, and the ends are there to ask for.
    #[test]
    fn the_describe_item_of_a_runs_ends_tells_no_change() {
        use eventfull_core::{ChainRef, TrackEndOwned};
        let record = eventfull_core::RunRecordOwned {
            producer: eventfull_core::ProducerOwned {
                id: "maker".into(),
                version: ww_version::FullVersionOwned::new("maker".into(), ww_version::VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: Vec::new(),
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let state = DescribeState::new(&record, A, None, Some(eventfull_core::StoreNote::ByModule)).expect("a state");
        let mut d = Described::of(TrackOwner::Of(A.to_tape()));
        for record in state.take(Scope::Shared, Seen::default()).expect("taken").items {
            d.take(&record).expect("taken");
        }
        let held = |d: &Described| (d.changes(), d.id, d.run.clone(), d.notes.clone(), d.manifest.clone());
        let before = held(&d);
        assert_eq!((before.1, before.3.len()), (Some(A), 1), "the run's describe item was taken");
        let end = TrackEndOwned {
            track: TrackId(7),
            chain: ChainRef::Shared,
            first_item: 0,
            end_item: 10,
            last_tick: Some(9),
            latest_end: Some(9),
            stretches: Vec::new(),
            files: Vec::new(),
        };
        let record = state.ends_record(vec![end.clone()]).expect("made").expect("a run with a record");
        d.take(&record).expect("taken");
        assert_eq!(held(&d), before);
        assert_eq!(d.stated_end(TrackId(7), ChainRef::Shared), Some(&end));
    }

    /// The typed items of other crates that `state` puts.
    fn settings_put(state: &DescribeState) -> Vec<ww_tape::TypedItemOwned> {
        let mut d = Described::of(TrackOwner::Of(A.to_tape()));
        for item in &state.items {
            d.take(item).expect("taken");
        }
        d.items
    }

    /// A state of three clocks of keys 1 to 3, with no map.
    fn three_clocks() -> DescribeState {
        let mut s = DescribeState::empty(A, None);
        for key in 1..=3 {
            let rate = eventfull_time::Rate::new(ww_tape::Magnitude::pow10(9));
            let clock = eventfull_time::Clock::with_tick_resolution(
                eventfull_time::ClockKey(key),
                eventfull_time::ClockOrigin::Boot,
                rate,
                format!("clock {key}"),
            );
            s.add_clock(&clock.expect("a clock")).expect("added");
        }
        s
    }

    /// The map from clock `from` to clock `to` whose tick 0 is at `at`.
    fn map(from: u64, to: u64, at: i64) -> eventfull_time::ClockMap {
        let segment = eventfull_time::MapSegment::new(Tick(0), None, Tick(at), eventfull_time::Ratio64::ONE, 0).expect("a segment");
        let clocks = (eventfull_time::ClockKey(from), eventfull_time::ClockKey(to));
        eventfull_time::ClockMap::new(clocks.0, clocks.1, vec![segment]).expect("a map")
    }

    /// Where the maps among `defs` put tick 0, by their clocks.
    fn maps_in(defs: &[Vec<u8>]) -> Vec<(u32, u32, i64)> {
        let maps = defs.iter().filter_map(|d| match ww_tape::DescribeOwned::from_ww_bytes_owned(d) {
            Ok(ww_tape::DescribeOwned::Map(m)) => Some((m.from.get(), m.to.get(), m.segments.first().expect("a segment").b0)),
            _ => None,
        });
        maps.collect()
    }

    /// A module may change a map as often as it likes (FEED-7).
    #[test]
    fn a_map_changed_often_is_held_once() {
        let mut s = three_clocks();
        s.add_map(&map(1, 2, 0), u64::MAX).expect("added");
        s.add_map(&map(1, 3, 7), u64::MAX).expect("added");
        let held = |s: &DescribeState| (s.defs.len(), s.added.len(), s.maps.len());
        let (before, early) = (held(&s), s.seen());
        for at in 1..=5000 {
            assert!(s.add_map(&map(1, 2, at), u64::MAX).expect("added").is_some(), "map {at} is another");
        }
        assert_eq!(held(&s), before, "memory holds one map per pair");
        let late = s.take(Scope::Shared, early).expect("taken");
        assert_eq!(maps_in(&late.defs), [(1, 2, 5000)], "a chain that looks seldom gets the last, and no other pair's");
        let first = s.take(Scope::Shared, Seen::default()).expect("taken");
        assert_eq!(maps_in(&first.defs), [(1, 2, 5000), (1, 3, 7)], "a chain made later gets each pair's last once");
        assert_eq!(maps_in(&s.take(Scope::Shared, s.seen()).expect("taken").defs), [], "nothing is left to take");
        let mut records = Vec::new();
        s.records_since(early, &mut records).expect("read");
        assert_eq!(maps_in(&records), [(1, 2, 5000)], "a reader of the writer's process too");
    }

    #[test]
    fn the_maps_that_replace_others_have_a_limit() {
        let mut s = three_clocks();
        s.add_map(&map(1, 2, 0), 0).expect("the first map of a pair takes no place");
        s.add_map(&map(1, 3, 0), 0).expect("nor does another pair's");
        assert!(s.add_map(&map(1, 2, 0), 0).expect("an equal map costs nothing").is_none());
        let refused = s.add_map(&map(1, 2, 1), 0);
        assert!(matches!(refused, Err(StoreError::Refused(Refused::MapsReplacedMax { max: 0 }))), "{refused:?}");
        let defs = s.take(Scope::Shared, Seen::default()).expect("taken").defs;
        assert_eq!(maps_in(&defs), [(1, 2, 0), (1, 3, 0)], "the map before stays");
    }

    /// A chain writes a bundle only with an item or a track that names it (CORE-216).
    #[test]
    fn a_run_puts_its_settings_where_it_has_their_bundle_and_no_other_runs() {
        let record = eventfull_core::RunRecordOwned {
            producer: eventfull_core::ProducerOwned {
                id: "maker".into(),
                version: ww_version::FullVersionOwned::new("maker".into(), ww_version::VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: Some(settings(1, 5)),
            inputs: Vec::new(),
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let bundles = [(vec![1; 8], vec![0])];
        let state = |bundles| DescribeState::new(&record, A, bundles, None).expect("a state");
        assert_eq!(settings_put(&state(Some(&bundles[..]))), [settings(1, 5)]);
        assert_eq!(settings_put(&state(Some(&[]))), [], "no bundle of theirs given");
        assert_eq!(settings_put(&state(None)), [], "no bundles embedded");

        let kept = eventfull_core::RunRecordOwned { application: Some(settings(1, 7)), ..record.clone() };
        let kept = DescribeState::new(&kept, A, Some(&bundles[..]), None).expect("a state");
        assert_eq!(settings_put(&kept), [settings(1, 5), settings(1, 7)], "what the application keeps too");

        let mut file = Described::of(TrackOwner::Of(A.to_tape()));
        file.items = vec![settings(2, 6), settings(1, 5)];
        for given in [None, Some(&bundles[..])] {
            let resumed = DescribeState::resumed(&record, A, &file, &[], given).expect("resumed").describe;
            assert_eq!(settings_put(&resumed), [settings(1, 5)], "its own, once");
        }
    }

    /// The hints and lineage-off records of runs [A] and [B], A's first: each names its run's track `run.nonce`.
    fn records() -> Vec<Vec<u8>> {
        [A, B]
            .into_iter()
            .flat_map(|run| {
                let track = TrackId(run.nonce);
                let hints = HintedTrack { run, track, hints: TrackHints::default() }.to_ww_bytes_owned().expect("hints");
                let off = LineageOff { of: run, run, track }.to_ww_bytes_owned().expect("lineage off");
                [
                    item_record(HINTS_PATH, hints).expect("item"),
                    item_record(LINEAGE_OFF_PATH, off).expect("item"),
                ]
            })
            .collect()
    }

    /// A track's newest note and origin are in force in whatever order a tape gives the items back (CORE-200, AX-30): it
    /// lists them by hash.
    #[test]
    fn the_newest_note_and_origin_count_in_any_order() {
        let track = TrackId(7);
        let mut state = DescribeState::empty(A, None);
        for n in 0..3 {
            let span = TickSpan::instant(Tick(n));
            state.add_track_note(track, span, &format!("note {n}")).expect("note");
            state.add_track_origin(track, &[("serial".to_owned(), n.to_string())]).expect("origin");
        }
        let mut backwards = state.items.clone();
        backwards.reverse();
        for items in [&state.items, &backwards] {
            let mut d = Described::of(TrackOwner::Of(A.to_tape()));
            for item in items {
                d.take(item).expect("taken");
            }
            assert_eq!(d.track_notes.get(&track).map(|n| n.text.as_str()), Some("note 2"));
            assert_eq!(d.track_origins.get(&track), Some(&vec![("serial".to_owned(), "2".to_owned())]));
        }
    }

    /// What `d` took of [records]: the runs of its hints' tracks and of its lineage-off record.
    fn taken(mut d: Described) -> (Vec<u64>, Option<RunId>) {
        for r in records() {
            d.take(&r).expect("taken");
        }
        (d.hints.keys().map(|t| t.0).collect(), d.lineage_off.map(|o| o.of))
    }

    #[test]
    fn a_reader_by_owner_takes_only_its_runs_items() {
        assert_eq!(taken(Described::of(TrackOwner::Of(A.to_tape()))), (vec![1], Some(A)));
        assert_eq!(taken(Described::of(TrackOwner::Of(B.to_tape()))), (vec![2], Some(B)));
    }

    #[test]
    fn a_reader_of_the_pieces_own_takes_the_piece_owners_items_or_all_when_not_known() {
        let mut d = Described::default();
        d.at_piece(Some(B.to_tape()));
        assert_eq!(taken(d), (vec![2], Some(B)), "the piece's owner's");
        assert_eq!(
            taken(Described::default()),
            (vec![1, 2], Some(B)),
            "no owner known: every run's, the later one standing"
        );
    }

    /// An events track labelled `label` with dimension `file` = `file`.
    fn input(label: &str, file: &str) -> ww_tape::TrackDefOwned {
        ww_tape::TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::TrackKey(0x5eed),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![ww_tape::DimensionOwned { name: "file".into(), value: file.into() }],
            items: ww_tape::ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(eventfull_core::BURST_PATH)),
            label: label.into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(eventfull_core::EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    /// The identity id of the result of producer `producer` over `input`, instance `instance`.
    fn result_id(input: &ww_tape::TrackDefOwned, producer: &str, instance: u32) -> u64 {
        let dimensions = super::derived_dimensions(input, producer, instance);
        let dims = dimensions.iter().map(|d| ww_tape::Dimension { name: &d.name, value: &d.value });
        ww_tape::track_id(ww_tape::TrackKey(0xd0e5), dims).get()
    }

    #[test]
    fn each_instance_of_a_result_is_a_track_of_its_own_and_the_first_keeps_its_identity() {
        let a = input("mic", "a.wav");
        let first = super::derived_dimensions(&a, "spectrogram", 0);
        let names: Vec<&str> = first.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["input", "input.file", "producer"], "instance 0 adds no dimension");
        let [zero, one, two] = [0, 1, 2].map(|instance| result_id(&a, "spectrogram", instance));
        assert_ne!(zero, one, "instances 0 and 1, two tracks");
        assert_ne!(one, two, "instances 1 and 2, two tracks");
        assert_ne!(zero, two, "instances 0 and 2, two tracks");
        assert_eq!(result_id(&a, "spectrogram", 1), one, "an instance is the same track again");
        let b = input("mic", "b.wav");
        assert_ne!(result_id(&b, "spectrogram", 1), one, "instance 1 of another input is another track");
        assert_ne!(result_id(&a, "bursts", 1), one, "instance 1 of another producer is another track");
    }
}
