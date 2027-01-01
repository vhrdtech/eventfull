//! The project's state as keyed slots (CORE-165): the project track's model kept on a keyed state track, a slot per
//! run, put, cut, item, segment, pin, file, actor and reference ([Slot](eventfull_core::Slot)), so that an open
//! reads the newest piece's slots and the entries after them instead of every entry since the project's start.
//!
//! The slots an entry changes are put after the entry, the head slot last, at its place among the project's entries
//! on the [PLACE_CLOCK] ([Entry::place](eventfull_core::Entry)): those at place `p` are the state after the entries
//! `0..=p`. A head slot short of the entries marks slots a crash tore: the next open puts them whole. They are no group
//! of puts: a definition in a group's block costs a read of every state list of its piece.
//! Every cut carries every live slot into the next piece, so a project whose first pieces are gone still opens. An
//! undo of an entry before the slots an open starts from is refused
//! ([Missing::BeforeSnapshot](eventfull_core::Missing)).
//!
//! The slots catch up with the model where this open knows them behind: written by a build before slots, or after a
//! put failed. The next write or cut then puts every slot and deletes every other key.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{CallOwned, EntryOwned, EntryRef, HeadSlot, PLACE_MAX, ProjectId, ProjectModel, SLOT_PATH, SlotKey, SlotOwned};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockNum, ClockOrigin, ClockSpec, EventsDef, Items, KeyedItem, Magnitude, Segment, TrackKind, TrackNum, TrackRepeat, TrackSpec,
};
use ww_tape_mux::{StateHandle, TapeMux};

use crate::describe::store_key;
use crate::error::{Refused, StoreError};
use crate::files::StoreFiles;
use crate::files::away::whole;
use crate::read::ChainReader;
use crate::sink::RunTapes;
use crate::sources::PieceSources;

/// The project's keyed state track: its slots, by [SlotKey].
pub const STATE_TRACK: &str = "state";
/// The clock of the state track: entry places, one tick per entry applied.
pub const PLACE_CLOCK: &str = "place";
/// The clock of the state track: places, counted from the project's first entry.
pub(super) fn place_clock() -> ClockSpec<'static> {
    ClockSpec {
        key: ww_tape::clock_key(ww_tape::api_root_id("eventfull_store"), &[Segment::Name(PLACE_CLOCK)], 1),
        rate: Magnitude::pow10(0).into(),
        resolution: Magnitude::pow10(0).into(),
        origin: ClockOrigin::Free,
        label: PLACE_CLOCK,
        owner: [0; 32],
    }
}

/// The state track, on `clock`.
pub(super) fn state_track(clock: ClockNum) -> TrackSpec<'static> {
    TrackSpec {
        key: store_key(STATE_TRACK),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::ShrinkWrap(eventfull_core::type_ref(SLOT_PATH)),
        label: STATE_TRACK,
        repeat: TrackRepeat::KEYED,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// The identity of the state track.
pub(crate) fn state_id() -> eventfull_core::TrackId {
    eventfull_core::TrackId(ww_tape::track_id(store_key(STATE_TRACK), []).get())
}

/// Room past the limit of a project's state for what goes on when it is reached: what a recording says of its run, an undo,
/// and the one call that passed it. The slots a call changes take at most about twice its entry.
const STATE_RESERVE_BYTES: u64 = 32 << 20;

/// Bytes of the state items a project's writer holds for a cut to carry: the most [StateRoom] lets grow, and the reserve.
pub(super) const KEPT_BYTES_MAX: exact_units::Bytes<u64> = exact_units::Bytes::new(super::STATE_BYTES_CEILING.get() + STATE_RESERVE_BYTES);

/// Bytes of a slot in the file beside its key and value, at most.
const SLOT_HEAD_BYTES: u64 = 16;

/// The most a project's state takes, so that each cut can carry it whole.
#[derive(Debug, Clone, Copy)]
pub(super) struct StateRoom {
    slots_max: u64,
    /// Slots past [Self::slots_max] for what the reserve is for
    slots_reserve: u64,
    bytes_max: u64,
}

impl StateRoom {
    /// The room `options` give a project, one kept in memory within `bound`.
    pub(super) fn of(options: &super::ProjectOptions, bound: Option<super::MemoryBound>) -> Self {
        let entries = options.index.state_entries_max.get();
        let bytes_max = options.state_bytes_max.get().min(super::STATE_BYTES_CEILING.get());
        Self {
            // a piece lists each slot carried, then each put: past half of it the pieces would hold little else
            slots_max: entries / 2,
            slots_reserve: entries / 4,
            bytes_max: bound.map_or(bytes_max, |b| bytes_max.min(b.state_bytes_max())),
        }
    }
}

/// What a call does to the size of the state.
enum Grows {
    /// It adds what a person or a program keeps: refused at the limit
    Adds,
    /// It tells of a run or takes something back: refused only past the reserve
    Tells,
    /// It makes room, or is the store's own: never refused
    Frees,
}

fn grows(call: &CallOwned, model: &ProjectModel) -> Grows {
    match call {
        // bytes stored again, by a trim or over damaged ones: their slot is replaced
        CallOwned::PutBlob(p) if model.state.blobs.contains_key(&p.blob.hash) => Grows::Frees,
        CallOwned::ShowPuts(s) if s.items.is_empty() && s.paths.is_empty() => Grows::Tells,
        CallOwned::EditPaths(_)
        | CallOwned::PutItem(_)
        | CallOwned::PutItems(_)
        | CallOwned::EditItems(_)
        | CallOwned::ShowPuts(_)
        | CallOwned::PutBlob(_)
        | CallOwned::Attach(_)
        | CallOwned::SetMirror(_)
        | CallOwned::Reference(_)
        | CallOwned::PutMapSegment(_)
        | CallOwned::Pin(_)
        | CallOwned::DefineActor(_) => Grows::Adds,
        CallOwned::Create(_)
        | CallOwned::Opened(_)
        | CallOwned::PieceCut(_)
        | CallOwned::Prune(_)
        | CallOwned::Compact(_)
        | CallOwned::DropBlobs(_)
        | CallOwned::DeleteItem(_)
        | CallOwned::Detach(_)
        | CallOwned::EndMirror(_)
        | CallOwned::Unpin(_)
        | CallOwned::DropMapSegment(_) => Grows::Frees,
        _ => Grows::Tells,
    }
}

/// The bytes slot `key` of `value` takes of the state.
fn slot_bytes(key: &[u8], value: &[u8]) -> u64 {
    (key.len() as u64).saturating_add(value.len() as u64).saturating_add(SLOT_HEAD_BYTES)
}

/// What this open knows of the slots in the file.
pub(super) struct SlotsWritten {
    handle: StateHandle<RunTapes>,
    /// Every key that may be live in the file, with the bytes of its slot
    keys: BTreeMap<Vec<u8>, u64>,
    /// The sum of the bytes of [Self::keys]
    bytes: u64,
    /// Those of [Self::keys] the open left out of its model ([Known::left_out])
    left_out: BTreeSet<Vec<u8>>,
    /// The file's slots may differ from the model's: the next write puts every slot
    behind: bool,
}

impl SlotsWritten {
    /// The slots of state track `track` of `mux`, those of the file `known` says.
    pub(super) fn new(mux: &TapeMux<RunTapes>, track: TrackNum, known: Known) -> Result<Self, StoreError> {
        let handle = mux.state(track).map_err(StoreError::Mux)?;
        let bytes = known.keys.values().copied().fold(0, u64::saturating_add);
        Ok(Self {
            handle,
            keys: known.keys,
            bytes,
            left_out: known.left_out,
            behind: known.behind,
        })
    }

    /// The file may lack slots put: the next write puts every slot.
    pub(super) fn fall_behind(&mut self) {
        self.behind = true;
    }

    /// Bytes of the live slots: what a cut carries.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Refused ([Refused::StateFull]) when `call` adds to the state of `model` at the limit of `room`: asked before it
    /// takes the call, so that no entry stands whose slots a cut can't carry.
    pub(super) fn check_room(&self, model: &ProjectModel, call: &CallOwned, room: StateRoom) -> Result<(), StoreError> {
        let slots = self.keys.len() as u64;
        let (slots_max, bytes_max) = match grows(call, model) {
            Grows::Adds => (room.slots_max, room.bytes_max),
            Grows::Tells => (
                room.slots_max.saturating_add(room.slots_reserve),
                room.bytes_max.saturating_add(STATE_RESERVE_BYTES / 2),
            ),
            Grows::Frees => return Ok(()),
        };
        if slots < slots_max && self.bytes < bytes_max {
            return Ok(());
        }
        Err(StoreError::Refused(Refused::StateFull { slots, slots_max, bytes: self.bytes, bytes_max }))
    }

    /// Slot `key` may be live with `bytes`.
    fn hold(&mut self, key: Vec<u8>, bytes: u64) {
        let before = self.keys.insert(key, bytes).unwrap_or(0);
        self.bytes = self.bytes.saturating_sub(before).saturating_add(bytes);
    }

    /// Slot `key` is deleted.
    fn let_go(&mut self, key: &[u8]) {
        self.bytes = self.bytes.saturating_sub(self.keys.remove(key).unwrap_or(0));
    }

    /// The slots now written by `mux`: a compact's copy of the file, ended by the entries `made`, the newest of
    /// `model`. Those they changed are put.
    pub(super) fn moved(&mut self, mux: &TapeMux<RunTapes>, model: &ProjectModel, made: &[EntryRef]) -> Result<(), StoreError> {
        self.handle = mux.state(self.handle.track()).map_err(StoreError::Mux)?;
        if let Some(last) = model.next_place().checked_sub(1).filter(|_| !self.behind) {
            self.after_entries(model, made, last);
        }
        Ok(())
    }

    /// Put the slots entry `at`, applied at place `place`, changed in `model`, or every slot when they are behind.
    /// The entries are the project: slots the mux failed to take stay behind, put whole by the next write or cut,
    /// and the cut reports why they can't be.
    pub(super) fn after_entry(&mut self, model: &ProjectModel, at: EntryRef, place: u64) {
        self.after_entries(model, &[at], place);
    }

    /// [Self::after_entry] of several entries, the last applied at place `place`.
    fn after_entries(&mut self, model: &ProjectModel, made: &[EntryRef], place: u64) {
        // a put refused leaves the slots behind, put whole again by the next write or cut
        let taken = self.put(model, Some(made), place).is_ok();
        debug_assert!(taken || self.behind, "slots the mux failed to take are behind");
    }

    /// Put every slot of `model` when they are behind it, and delete every other key but those the open left out.
    pub(super) fn catch_up(&mut self, model: &ProjectModel) -> Result<(), StoreError> {
        let Some(last) = model.next_place().checked_sub(1).filter(|_| self.behind) else {
            return Ok(());
        };
        self.put(model, None, last)
    }

    /// Put the slots the entries `made` changed in `model`, or every slot when they are behind or `made` is None, at
    /// place `place`.
    fn put(&mut self, model: &ProjectModel, made: Option<&[EntryRef]>, place: u64) -> Result<(), StoreError> {
        let keys: BTreeSet<SlotKey> = match made {
            Some(made) if !self.behind => made.iter().flat_map(|at| model.changed_slots(*at)).collect(),
            _ => model.slots().into_iter().map(|(k, _)| k).collect(),
        };
        let full = self.behind || made.is_none();
        let mut puts: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::with_capacity(keys.len());
        let mut head = None;
        let mut gone_runs = BTreeSet::new();
        for k in keys {
            let key = k.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            let value = model.slot(k).map(|s| s.to_ww_bytes_owned()).transpose().map_err(StoreError::Encode)?;
            if let (SlotKey::Run(run), None) = (k, &value) {
                gone_runs.insert(run);
            }
            if k == SlotKey::Head {
                head = Some((key, value));
            } else {
                puts.push((key, value));
            }
        }
        if !full && !gone_runs.is_empty() {
            // a run gone takes every slot of it along, its tracks' among them
            let named: BTreeSet<Vec<u8>> = puts.iter().map(|(k, _)| k.clone()).collect();
            let of_run = |k: &&Vec<u8>| SlotKey::from_ww_bytes(k).ok().and_then(|k| k.run()).is_some_and(|r| gone_runs.contains(&r));
            let gone: Vec<Vec<u8>> = self.keys.keys().filter(of_run).filter(|k| !named.contains(*k)).cloned().collect();
            puts.extend(gone.into_iter().map(|k| (k, None)));
        }
        if full {
            let live: BTreeSet<&Vec<u8>> = puts.iter().map(|(k, _)| k).chain(head.iter().map(|(k, _)| k)).collect();
            // a slot left out is all there is of what it holds: deleted, no later open could tell it is lost
            let stale = |k: &&Vec<u8>| !live.contains(k) && !self.left_out.contains(*k);
            let gone: Vec<Vec<u8>> = self.keys.keys().filter(stale).cloned().collect();
            puts.extend(gone.into_iter().map(|k| (k, None)));
        }
        puts.extend(head);
        // puts refused or torn leave the keys they put maybe live, and the slots behind until all are taken
        self.behind = true;
        for (k, v) in &puts {
            if let Some(v) = v {
                self.hold(k.clone(), slot_bytes(k, v));
            }
        }
        self.send(ticks(place), &puts)?;
        for (k, v) in &puts {
            if v.is_none() {
                self.let_go(k);
            }
        }
        self.behind = false;
        Ok(())
    }

    /// Put `puts` at `ticks` in order and wait until the mux took them.
    fn send(&self, ticks: i64, puts: &[(Vec<u8>, Option<Vec<u8>>)]) -> Result<(), StoreError> {
        for (k, v) in puts {
            match v {
                Some(v) => self.handle.put_key(ticks, k, v),
                None => self.handle.delete_key(ticks, k),
            }
            .map_err(StoreError::Mux)?;
        }
        self.handle.flush().map_err(StoreError::Mux)
    }
}

/// What an open found of the slots in the file.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// Every key live at the chain's end, with the bytes of its slot
    pub keys: BTreeMap<Vec<u8>, u64>,
    /// Those of [Self::keys] the model the open read was made without ([ProjectModel::slots_left_out]): none while the
    /// first piece is held, whose entries hold the state
    pub left_out: BTreeSet<Vec<u8>>,
    /// The slots at the chain's end are not the model's the open read
    pub behind: bool,
}

/// The slots of the state track at `at`, a model of project `project` made of them and the place of the next entry
/// it takes. None when the chain holds no state track, no head slot at `at`, or a key it lacks may change them.
///
/// A slot that doesn't read, or that breaks a rule, makes them none while the first piece is held: the entries hold the
/// state. Without it the slots are all there is, so the others are taken and the model counts it
/// ([ProjectModel::slots_left_out]).
fn model_at<P: PieceSources>(r: &ChainReader<P>, project: ProjectId, at: i64) -> Result<Option<(ProjectModel, u64)>, StoreError> {
    let Some(keys) = r.keys_at_in_order(state_id(), Tick(at))? else {
        return Ok(None);
    };
    if !keys.whole {
        return Ok(None);
    }
    let mut slots = Vec::with_capacity(keys.keys.len());
    let (mut applied, mut unread) = (None, 0);
    for (key, value) in &keys.keys {
        let (Ok(k), Ok(v)) = (SlotKey::from_ww_bytes(key), SlotOwned::from_ww_bytes_owned(&value.value)) else {
            unread += 1;
            continue;
        };
        if let (SlotKey::Head, SlotOwned::Head(HeadSlot { applied: a, next, .. })) = (k, &v) {
            // a head that no project reaches is none: the slots beside it have no place
            applied = (*a <= PLACE_MAX && *next <= PLACE_MAX).then_some(*a);
        }
        slots.push((k, v));
    }
    let Some(applied) = applied else { return Ok(None) };
    if r.holds_first_piece() {
        let whole = ProjectModel::from_slots(project, slots).ok().filter(|_| unread == 0);
        return Ok(whole.map(|m| (m, applied)));
    }
    let mut m = ProjectModel::from_held_slots(project, slots);
    m.leave_out_slots(unread);
    Ok(Some((m, applied)))
}

/// A model of project `project` made of the slots before entry place `place` in the project at `path` as it is now:
/// where a follower goes on whose next entry is at `place`, those before it not read. None when the pieces held carry
/// no whole slots there: refused ([Refused::StateNotHeld](crate::Refused::StateNotHeld)) unless the first piece is
/// held, whose entries hold the state but for the lost ones.
pub(crate) fn model_before(
    files: &Arc<dyn StoreFiles>,
    path: &std::path::Path,
    project: ProjectId,
    place: u64,
) -> Result<Option<ProjectModel>, StoreError> {
    let r = super::entries_through(files, path)?;
    let before = place.checked_sub(1).ok_or(StoreError::Refused(crate::Refused::StateNotHeld))?;
    match whole(|| model_at(&r, project, read_ticks(before)?))? {
        Some((model, applied)) if applied == place => Ok(Some(model)),
        _ if r.holds_first_piece() => Ok(None),
        _ => Err(StoreError::Refused(crate::Refused::StateNotHeld)),
    }
}

/// The model an open of the project at `path`, of id `project`, starts from when the pieces held lack its first: made
/// of the newest slots before the entries held. None when the first piece is held; refused
/// ([Refused::StateNotHeld](crate::Refused::StateNotHeld)) when no whole slots are.
pub(crate) fn model_held(
    files: &Arc<dyn StoreFiles>,
    path: &std::path::Path,
    project: ProjectId,
) -> Result<Option<ProjectModel>, StoreError> {
    let r = super::entries_through(files, path)?;
    if r.holds_first_piece() {
        return Ok(None);
    }
    match whole(|| start(&r, project))? {
        Some(s) => Ok(Some(s.model)),
        None => Err(StoreError::Refused(crate::Refused::StateNotHeld)),
    }
}

/// The keys live at the chain's end, those `model` was made without, and whether they are behind it. Reads every live
/// slot: only an open to write needs them.
pub(super) fn known_at_end<P: PieceSources>(r: &ChainReader<P>, model: &ProjectModel) -> Result<Known, StoreError> {
    let Some(keys) = r.keys_at_in_order(state_id(), Tick(i64::MAX))? else {
        return Ok(Known { behind: true, ..Known::default() });
    };
    let head = SlotKey::Head.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let at_end = keys.keys.get(&head).and_then(|v| applied_by(&v.value));
    let lost = |key: &[u8], value: &[u8]| match SlotKey::from_ww_bytes(key) {
        Ok(k) => model.is_slot_left_out(k) || SlotOwned::from_ww_bytes_owned(value).is_err(),
        Err(_) => true,
    };
    let left_out = if r.holds_first_piece() {
        BTreeSet::new()
    } else {
        keys.keys.iter().filter(|(k, v)| lost(k, &v.value)).map(|(k, _)| k.clone()).collect()
    };
    Ok(Known {
        behind: !keys.whole || at_end != Some(model.next_place()) || !are_of_model(model, &keys.keys)?,
        left_out,
        keys: keys
            .keys
            .into_iter()
            .map(|(k, v)| {
                let bytes = slot_bytes(&k, &v.value);
                (k, bytes)
            })
            .collect(),
    })
}

/// Whether the live `slots` are those of `model`, each with its value: one that is not would come to stand for what a later
/// entry does, wherever the head stands. One left out of the model, or that does not read, tells nothing.
fn are_of_model(model: &ProjectModel, slots: &BTreeMap<Vec<u8>, crate::read::KeyValue>) -> Result<bool, StoreError> {
    let mut missing = model.slot_keys();
    for (bytes, live) in slots {
        let Ok(key) = SlotKey::from_ww_bytes(bytes) else {
            continue;
        };
        missing.remove(&key);
        if model.is_slot_left_out(key) || SlotOwned::from_ww_bytes_owned(&live.value).is_err() {
            continue;
        }
        let value = model.slot(key).map(|s| s.to_ww_bytes_owned()).transpose().map_err(StoreError::Encode)?;
        if value.as_ref() != Some(&live.value) {
            return Ok(false);
        }
    }
    // a project that never had a mirror has no slot that says so
    let is_empty = |slot: &SlotOwned| matches!(slot, SlotOwned::Mirrors(m) if m.mirrors.is_empty());
    Ok(missing.into_iter().all(|key| model.slot(key).is_none_or(|slot| is_empty(&slot))))
}

/// The place after the entries the slots at the chain's end are the state of, by the head slot, the only one read.
/// None without one, or when a record not known may be a newer one.
pub(super) fn applied_at_end<P: PieceSources>(r: &ChainReader<P>) -> Result<Option<u64>, StoreError> {
    let head = SlotKey::Head.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let at_end = r.key_at_in_order(state_id(), &head, Tick(i64::MAX))?.filter(|k| k.whole);
    Ok(at_end.and_then(|k| k.value).and_then(|v| applied_by(&v.value)))
}

/// Whether the open whose first entry is at place `place` passed over places before it: the head slot in force there counts
/// fewer entries. False when that slot is not known for certain.
pub(super) fn is_passed_over<P: PieceSources>(r: &ChainReader<P>, place: u64) -> Result<bool, StoreError> {
    let Some(before) = place.checked_sub(1) else { return Ok(false) };
    let head = SlotKey::Head.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let slot = r.key_at(state_id(), &head, Tick(read_ticks(before)?))?.filter(|k| k.whole);
    let applied = slot.and_then(|k| k.value).and_then(|v| applied_by(&v.value));
    Ok(applied.is_some_and(|at| at < place))
}

/// The place the head slot of bytes `slot` states; None for another slot, or one that doesn't read.
fn applied_by(slot: &[u8]) -> Option<u64> {
    match SlotOwned::from_ww_bytes_owned(slot) {
        Ok(SlotOwned::Head(h)) => Some(h.applied).filter(|at| *at <= PLACE_MAX),
        _ => None,
    }
}

/// The place after the entries the put `item` of the state track is the state of, when it puts the head slot.
pub(crate) fn head_applied(item: &[u8]) -> Option<u64> {
    let put = KeyedItem::read(item).ok()?;
    match (SlotKey::from_ww_bytes(put.key), SlotOwned::from_ww_bytes_owned(put.value?)) {
        (Ok(SlotKey::Head), Ok(SlotOwned::Head(h))) => Some(h.applied).filter(|at| *at <= PLACE_MAX),
        _ => None,
    }
}

/// The ticks of the state track at the place `place` that an entry of a file states. Refused past [PLACE_MAX]: no slots are
/// there.
fn read_ticks(place: u64) -> Result<i64, StoreError> {
    let near = Some(place).filter(|p| *p <= PLACE_MAX).and_then(|p| i64::try_from(p).ok());
    near.ok_or(StoreError::Refused(crate::Refused::StateNotHeld))
}

/// The ticks of the state track at entry place `place`.
fn ticks(place: u64) -> i64 {
    i64::try_from(place).expect("a model takes no place past 2^62, and counts on from there by one an entry")
}

/// Where an open's read of the entries starts: the model made of the slots before them, the place of the first
/// entry it takes, and where that entry's piece starts in the entry order and in each entry track's records.
#[derive(Debug, Clone)]
pub(crate) struct Start {
    pub model: ProjectModel,
    pub applied: u64,
    pub order: usize,
    pub next: BTreeMap<u32, usize>,
}

impl Start {
    /// At the first entry of project `project`.
    pub(super) fn first(project: ProjectId) -> Self {
        Self {
            model: ProjectModel::new(project),
            applied: 0,
            order: 0,
            next: BTreeMap::new(),
        }
    }
}

/// The place of a piece's first entry. The least of several tracks' is the piece's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FirstPlace {
    /// An entry states none: a writer before slots
    Unstated,
    At(u64),
}

/// The place of the first entry of piece `piece` of the chain `r`, whose entry tracks are `tracks`; None for a piece
/// holding no entry.
fn first_place<P: PieceSources>(r: &ChainReader<P>, tracks: &BTreeSet<u32>, piece: usize) -> Option<FirstPlace> {
    let firsts = tracks.iter().filter_map(|&t| r.piece_records(piece, t).first());
    let places = firsts.map(|(_, bytes)| {
        let place = EntryOwned::from_ww_bytes_owned(bytes).ok().and_then(|e| e.place);
        // one that no project reaches starts nothing
        place.filter(|p| *p <= PLACE_MAX).map_or(FirstPlace::Unstated, FirstPlace::At)
    });
    places.min()
}

/// The model of project `project` before the first entry the chain `r` holds, and that entry's place: every entry held
/// is still to apply. None when no entry is held, or no whole slots before the first.
pub(super) fn before_held<P: PieceSources>(r: &ChainReader<P>, project: ProjectId) -> Result<Option<(ProjectModel, u64)>, StoreError> {
    if r.holds_first_piece() {
        return Ok(Some((ProjectModel::new(project), 0)));
    }
    let tracks: BTreeSet<u32> = r.entry_order().iter().copied().collect();
    let first = (r.pieces().first()..r.pieces().end()).find_map(|k| first_place(r, &tracks, k));
    let Some(FirstPlace::At(at)) = first else { return Ok(None) };
    match at.checked_sub(1) {
        Some(before) => model_at(r, project, read_ticks(before)?),
        None => Ok(None),
    }
}

/// Where an open of the chain `r` of project `project` starts reading its entries: at the newest piece holding one,
/// from the slots in force before it. None when it can't start from slots: the chain holds no whole slots before that
/// piece, its entries state no place (a writer before slots), or the first entry it needs is not held.
pub(super) fn start<P: PieceSources>(r: &ChainReader<P>, project: ProjectId) -> Result<Option<Start>, StoreError> {
    let tracks: BTreeSet<u32> = r.entry_order().iter().copied().collect();
    let first_place = |piece: usize| first_place(r, &tracks, piece);
    let held = r.pieces().first()..r.pieces().end();
    let (newest, at) = match held.clone().rev().find_map(|i| Some((i, first_place(i)?))) {
        Some((newest, FirstPlace::At(at))) => (newest, at),
        Some((_, FirstPlace::Unstated)) => return Ok(None),
        // no piece held holds an entry: the newest slots hold the whole state
        None => return end(r, project),
    };
    // the project's first entry: nothing before it to take from slots
    let Some(before) = at.checked_sub(1) else { return Ok(None) };
    let Some((model, applied)) = model_at(r, project, read_ticks(before)?)? else {
        return Ok(None);
    };
    // the piece holding the entry at `applied`: the newest whose first entry is at or before it
    let mut from = newest;
    loop {
        if let Some(p) = first_place(from)
            && p <= FirstPlace::At(applied)
        {
            break;
        }
        if from == held.start {
            return Ok(None);
        }
        from -= 1;
    }
    let next: BTreeMap<u32, usize> = tracks.iter().map(|&t| (t, r.record_mark(from, t))).collect();
    let order = next.values().sum();
    Ok(Some(Start { model, applied, order, next }))
}

/// The model of the newest slots of the chain `r` of project `project`, every entry held still to walk: those before
/// it are passed by their places. None when they are not whole.
pub(super) fn end<P: PieceSources>(r: &ChainReader<P>, project: ProjectId) -> Result<Option<Start>, StoreError> {
    let model = model_at(r, project, i64::MAX)?;
    Ok(model.map(|(model, applied)| Start { model, applied, order: 0, next: BTreeMap::new() }))
}
