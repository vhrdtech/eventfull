//! The contract of eventfull: every type a store, a file, a widget and a tool share, as wire_weaver types.
//!
//! - Identity: a [TrackIdentity] is a key plus declared [Dimension]s, its [TrackId] the same hash ww_tape uses.
//! - Tracks: ww_tape's `TrackDef` defines a track (identity, clock, item type); its [TrackKind] says whether it is
//!   [events](EventsDef) or a fixed-rate [series](GridDef).
//! - Runs: a [RunRecord] says what a producer run was, its [RunId] is the record's hash plus a nonce (R4). A
//!   [RunDescribe] carries both, the [StoreNote]s and the run's chains. ww_tape's close records end each write
//!   session of a file.
//! - The project: the [Project] trait is every change to a project, one call each. A call made is an [Entry], by an
//!   [Actor] at a wall time with its inverse, on the facts track of the run it is about or on the project track
//!   ([Call::track]): a [Put] shows a run over tracks above the puts it names by [FactRef], a [Withdraw] takes one
//!   back, a [Cut] removes stretches, [Call::Closed] ends a writer's session, a [PruneTrack] drops a track's data and
//!   keeps its [TrackHead], a [Gap] says a track recorded nothing over a stretch.
//! - User items: [UserItem]s placed by [Anchor]s on the clock of what they point at, each [On] a time, a track, a
//!   range of items or another user item (R3), with an optional parent; [Marker], [Label], [Grade], [Drawing] and
//!   [Comment] payloads; a [Clip] plays ranges of source tracks over its anchors on edit tracks (TL-163). [ActorDef]s
//!   name the actors.
//! - Hints: [TrackHints] a producer gives one of its tracks (place, shown, size class, colour family), a [HintedTrack] in
//!   its run; a [TrackNote] says why a track holds nothing over a span; a [TrackOrigin] where its items come from.
//! - Time: `eventfull_time`'s own types, which carry their wire form (re-exported here).
//! - Media: [MediaRef], the [Frame] item of a frame index, and a packet track's [Packet] and [Key] items.
//! - Analysis: the [Burst] item of a bursts track, a burst detector's result.
//! - Map tracks: a producer's estimate of a clock map, one [MapItem] per segment, one identity per clock pair
//!   ([map_track_identity]).
//!
//! Item types come from wire_weaver bundles, named by a [TypeRef]; there is no value type model of eventfull's own.
//! The crate does no I/O.
//!
//! The types are saved data, on wire_weaver's wire version [VERSION], the line its `Cargo.toml` declares: they change
//! only as wire_weaver's evolution rules allow, which `just lint` checks against the snapshots saved in
//! `api_snapshots/`. [SNAPSHOT_BUNDLE] is the crate's API bundle, taken from the snapshot of the crate's version, and
//! [SNAPSHOT_API_HASH] its hash, which [type_ref]s to this crate's types name. Each [TypeRef] states [VERSION] in its
//! `wire` field, so every track and typed item of a file the store writes says the wire of the values it holds; a build
//! refuses those of a newer revision or of another wire line.
#![cfg_attr(not(feature = "std"), no_std)]

mod burst;
#[cfg(feature = "std")]
mod carry;
mod entry;
mod head;
mod hints;
mod ids;
#[cfg(feature = "std")]
mod layers;
mod map_track;
mod media;
#[cfg(feature = "std")]
mod model;
mod project;
#[cfg(feature = "std")]
mod refs;
mod run;
mod slots;
mod user;

pub use burst::{BURST_PATH, Burst};
pub use entry::{
    Abort, Absorb, Actor, Attach, Call, Combine, Compact, Create, Cut, DeleteItem, Dereference, Detach, DropMapSegment, EditItems,
    EndMirror, Entry, EntryRef, EntryTrack, Evicted, EvictedTrack, Eviction, FactRef, FileId, Frontier, Gap, GapFrom, HeadRef, ItemEdit,
    Keep, MirrorFailed, NewItem, OpenId, Opened, PieceCut, Pin, ProjectId, ProjectRef, Prune, PruneTrack, Put, PutItems, PutMapSegment,
    Reach, Redo, Reference, Relink, RestorePoint, Revert, RunExtent, RunOnly, SavedAs, SetMirror, StoreTransaction, Stretch, Tracks, Undo,
    Unpin, Withdraw,
};
/// The time model, with its wire forms (feature `shrink_wrap` of `eventfull_time`).
pub use eventfull_time;
pub use eventfull_time::{
    At, ClockDef, ClockKey, ClockMap, ClockMapDef, ClockOrigin, ClockSpan, MapError, MapSegment, Period, Rate, Resolution, Tick, TickSpan,
    Ticks,
};
pub use head::{ByteSpan, HeadBytes, TrackHead};
pub use hints::{
    ColourFamily, ColourHint, HintedTrack, PlaceHint, ShownHint, SizeClass, TRACK_NOTE_MAX, TRACK_ORIGIN_NAME_MAX, TRACK_ORIGIN_ROWS_MAX,
    TRACK_ORIGIN_VALUE_MAX, TrackHints, TrackNote, TrackOrigin,
};
pub use ids::{BlobRef, ContentHash, ItemRef, RunId, TrackId, TrackIdentity};
pub use map_track::{
    MAP_FROM_DIMENSION, MAP_ITEM_PATH, MAP_TO_DIMENSION, MAP_TRACK_NAME, MAP_TRACK_ROOT, MapItem, map_track_key, map_track_pair,
};
#[cfg(feature = "std")]
pub use map_track::{clock_hex, map_of_items, map_track_identity};
pub use media::{
    Frame, FrameType, KEY_PATH, Key, MediaRef, MediaStream, PACKET_PADDING, PACKET_PATH, Packet, Ratio32, SideData, SoundParams,
    StreamKind, StreamMedia, StreamParams, StreamSetup, VideoParams,
};
pub use project::{Limit, Missing, Refusal, UserRefusal};
pub use run::{
    COVERS_PARTS_MAX, ChainEntry, ChainRef, ChunkVerdictKind, ChunkVerdictRecord, CoversPartsRefused, Declared, InputCheckpoint, InputRead,
    LineageOff, LiveLogMark, OpenRead, OriginStretch, Producer, RangeHashed, RepeatedSequence, RunDescribe, RunRecord, StoreNote,
    TrackRead, Unfolded,
};
pub use slots::{
    AbsorbedSlot, CutSlot, EntryMark, HeadSlot, ItemSlot, ItemVersion, Kept, MirrorsSlot, NextSlot, PinKey, PinSlot, PutShows, PutSlot,
    ReferenceSlot, RunSlot, RunTrackKey, SLOT_PATH, SegmentKey, SegmentSlot, Slot, SlotKey, TrackPage, TrackSlot, TracksSlot,
};
pub use user::{
    ACTOR_NAME_BYTES_MAX, ANCHORS_MAX, ActorDef, ActorId, ActorKind, Anchor, CLIP_EFFECTS_MAX, CLIP_NAME_BYTES_MAX, CLIP_PATH,
    CLIP_SOURCES_MAX, Clip, ClipSource, Colour, Comment, DrawOn, Drawing, EDIT_ITEMS_MAX, Grade, Label, Marker, MarkerKind, On,
    PUT_ITEMS_MAX, Place, Point, Shape, TAG_BYTES_MAX, TAGS_MAX, TEXT_BYTES_MAX, ThreadState, UserItem, ValueSpan,
};

#[cfg(feature = "std")]
pub use entry::{
    AbortOwned, AbsorbOwned, AttachOwned, CallOwned, CombineOwned, CompactOwned, CreateOwned, CutOwned, EditItemsOwned, EndMirrorOwned,
    EntryOwned, EvictedOwned, ItemEditOwned, KeepOwned, MirrorFailedOwned, NewItemOwned, OpenedOwned, PieceCutOwned, PruneOwned,
    PutItemsOwned, PutOwned, ReferenceOwned, RelinkOwned, RestorePointOwned, SetMirrorOwned, StoreTransactionOwned, TracksOwned,
    WithdrawOwned,
};
#[cfg(feature = "std")]
pub use eventfull_time::{ClockDefOwned, ClockMapDefOwned};
#[cfg(feature = "std")]
pub use head::{HeadBytesOwned, TrackHeadOwned};
#[cfg(feature = "std")]
pub use hints::{TrackNoteOwned, TrackOriginOwned};
#[cfg(feature = "std")]
pub use ids::TrackIdentityOwned;
#[cfg(feature = "std")]
pub use layers::{Hider, Layer, Shows, Source};
#[cfg(feature = "std")]
pub use media::{
    MediaRefOwned, MediaStreamOwned, PacketOwned, SideDataOwned, SoundParamsOwned, StreamMediaOwned, StreamParamsOwned, StreamSetupOwned,
    VideoParamsOwned,
};
#[cfg(feature = "std")]
pub use model::{CutState, ManualSegment, ProjectModel, ProjectState, PutState, RunState, add_eviction};
#[cfg(feature = "std")]
pub use refs::{AbsorbedState, ReferenceState};
#[cfg(feature = "std")]
pub use run::{
    ChainEntryOwned, DeclaredOwned, InputReadOwned, ProducerOwned, RepeatedSequenceOwned, RunDescribeOwned, RunRecordOwned, TrackReadOwned,
};
#[cfg(feature = "std")]
pub use slots::{
    AbsorbedSlotOwned, CutSlotOwned, ItemSlotOwned, ItemVersionOwned, KeptOwned, MirrorsSlotOwned, PutShowsOwned, PutSlotOwned,
    ReferenceSlotOwned, RunSlotOwned, SlotOwned, TrackSlotOwned, TracksSlotOwned,
};
#[cfg(feature = "std")]
pub use user::{
    ActorDefOwned, AnchorOwned, ClipOwned, CommentOwned, DrawingOwned, GradeOwned, LabelOwned, MarkerOwned, OnOwned, ShapeOwned,
    UserItemOwned, is_clip, is_comment,
};

/// Track kinds as ww_tape defines them: events with ends and flags, or a fixed-rate series.
pub use ww_tape::summary::SeriesSummarySpec;
/// Track and type identity as ww_tape defines it: one definition for a tape and a store.
pub use ww_tape::{Dimension, TypeRef, TypedItem, track_id, track_key};
#[cfg(feature = "std")]
pub use ww_tape::{DimensionOwned, TypeRefOwned, TypedItemOwned};
pub use ww_tape::{Element, ElementDesc, Ends, EventsDef, GridDef, Items, SampleShape, SeriesGrid, TrackKind};
#[cfg(feature = "std")]
pub use ww_tape::{GridDefOwned, ItemsOwned, TrackKindOwned};
pub use ww_version::{FullVersion, Version, WireVersion};

/// Wire version of this crate's types, read from `[package.metadata.wire_weaver]` in its `Cargo.toml` when it compiles.
pub const VERSION: WireVersion = ww_api::wire_version!();

// SNAPSHOT_BUNDLE, this crate's API bundle from its saved snapshot (what a file's describe carries so a reader knows
// eventfull's types without this crate), and SNAPSHOT_API_HASH, its ApiHash, as `ww_tape`'s `Describe::Bundle` and
// `TypeRef` name it
ww_api::own_snapshot!();

/// This crate and its version, as [TypeRef]s to its types name it.
pub fn crate_version() -> FullVersion<'static> {
    FullVersion::new(env!("CARGO_PKG_NAME"), Version::new(MAJOR, MINOR, PATCH))
}

const MAJOR: u32 = parse(env!("CARGO_PKG_VERSION_MAJOR"));
const MINOR: u32 = parse(env!("CARGO_PKG_VERSION_MINOR"));
const PATCH: u32 = parse(env!("CARGO_PKG_VERSION_PATCH"));

const fn parse(s: &str) -> u32 {
    let mut n = 0;
    let mut b = s.as_bytes();
    while let [d, rest @ ..] = b {
        n = n * 10 + (*d - b'0') as u32;
        b = rest;
    }
    n
}

/// A [TypeRef] to the type at `path` in this crate (`RunRecord`, `Marker`).
pub fn type_ref(path: &str) -> TypeRef<'_> {
    TypeRef {
        bundle: RefVec::new_bytes(&SNAPSHOT_API_HASH),
        krate: crate_version(),
        path,
        wire: Some(VERSION),
    }
}

/// [type_ref], owned.
#[cfg(feature = "std")]
pub fn type_ref_owned(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: crate_version().make_owned(),
        path: path.to_owned(),
        wire: Some(VERSION),
    }
}

use shrink_wrap::prelude::RefVec;
use ww_api::ww_trait;

/// Every change to a project: what is said about one of its runs, on that run's facts track, and about the project
/// itself, on the project track.
///
/// The trait is both the API and the record: each method takes the payload of the [Call] of its name, a call made is
/// written as that [Call] in an [Entry] on the track [Call::track] names, and it returns the entry it wrote.
#[ww_trait]
#[effect(edit)]
pub trait Project {
    /// A writer begins run `run` with its first tracks.
    fn began(tracks: Tracks<'i>) -> Result<EntryRef, Refusal>;
    /// Tracks added to a run after it began.
    fn tracks_added(tracks: Tracks<'i>) -> Result<EntryRef, Refusal>;
    /// The run shown over tracks, above the puts it names. Refused for a run that is hidden, aborted or missing a
    /// track, or a range on another clock than a track's.
    fn put(put: Put<'i>) -> Result<EntryRef, Refusal>;
    /// A put taken back for some of its tracks.
    fn withdraw(withdraw: Withdraw<'i>) -> Result<EntryRef, Refusal>;
    /// Stretches of a run's tracks removed.
    fn cut(cut: Cut<'i>) -> Result<EntryRef, Refusal>;
    /// Stretches of a cut kept.
    fn keep(keep: Keep<'i>) -> Result<EntryRef, Refusal>;
    /// The producer stops a run early.
    fn abort(abort: Abort<'i>) -> Result<EntryRef, Refusal>;
    /// A writer ends its session on a run.
    fn closed(run: RunOnly) -> Result<EntryRef, Refusal>;
    /// A recovery ends a run whose writer stopped without closing it.
    fn recovered(run: RunOnly) -> Result<EntryRef, Refusal>;
    /// A writer takes a closed run again to write on. Refused while a session writes it.
    fn reopened(run: RunOnly) -> Result<EntryRef, Refusal>;
    /// A run hidden. Refused while a put of it is shown or another process writes it.
    fn delete_run(run: RunOnly) -> Result<EntryRef, Refusal>;
    /// A hidden run shown again. Refused once a compact or a prune removed its bytes.
    fn restore_run(run: RunOnly) -> Result<EntryRef, Refusal>;
    /// A track of a closed run pruned: its data gone, its head kept. Refused while a session writes the run.
    fn prune_track(prune: PruneTrack) -> Result<EntryRef, Refusal>;
    /// A project made.
    fn create(create: Create<'i>) -> Result<EntryRef, Refusal>;
    /// An open's first action.
    fn opened(opened: Opened<'i>) -> Result<EntryRef, Refusal>;
    /// The project a copy came from.
    fn saved_as(saved_as: SavedAs) -> Result<EntryRef, Refusal>;
    /// A file of another writer attached.
    fn attach(attach: Attach<'i>) -> Result<EntryRef, Refusal>;
    /// An attached file found at another path.
    fn relink(relink: Relink<'i>) -> Result<EntryRef, Refusal>;
    /// An attached file dropped.
    fn detach(detach: Detach) -> Result<EntryRef, Refusal>;
    /// A user item put.
    fn put_item(item: UserItem<'i>) -> Result<EntryRef, Refusal>;
    /// A user item deleted.
    fn delete_item(delete: DeleteItem) -> Result<EntryRef, Refusal>;
    /// A manual map segment put.
    fn put_map_segment(segment: PutMapSegment) -> Result<EntryRef, Refusal>;
    /// A manual map segment dropped.
    fn drop_map_segment(segment: DropMapSegment) -> Result<EntryRef, Refusal>;
    /// A run pinned for a track.
    fn pin(pin: Pin) -> Result<EntryRef, Refusal>;
    /// A pin dropped.
    fn unpin(unpin: Unpin) -> Result<EntryRef, Refusal>;
    /// A store transaction named.
    fn store_transaction(transaction: StoreTransaction<'i>) -> Result<EntryRef, Refusal>;
    /// A restore point made.
    fn restore_point(point: RestorePoint<'i>) -> Result<EntryRef, Refusal>;
    /// Pieces pruned.
    fn prune(prune: Prune<'i>) -> Result<EntryRef, Refusal>;
    /// The file compacted.
    fn compact(compact: Compact<'i>) -> Result<EntryRef, Refusal>;
    /// A mirror set.
    fn set_mirror(mirror: SetMirror<'i>) -> Result<EntryRef, Refusal>;
    /// A mirror ended.
    fn mirror_failed(failed: MirrorFailed<'i>) -> Result<EntryRef, Refusal>;
    /// A mirror turned off.
    fn end_mirror(end: EndMirror<'i>) -> Result<EntryRef, Refusal>;
    /// Files combined.
    fn combine(combine: Combine<'i>) -> Result<EntryRef, Refusal>;
    /// An entry undone. Refused for an entry with no inverse or undone already.
    fn undo(undo: Undo) -> Result<EntryRef, Refusal>;
    /// An undo undone.
    fn redo(redo: Redo) -> Result<EntryRef, Refusal>;
    /// Another actor's entry undone.
    fn revert(revert: Revert) -> Result<EntryRef, Refusal>;
    /// A track of a run recorded nothing over a stretch. Refused for a track the run lacks, or a run whose bytes are
    /// removed.
    #[since = "w1.1"]
    fn gap(gap: Gap) -> Result<EntryRef, Refusal>;
    /// An actor's name and kind. Refused for a name longer than its limit.
    fn define_actor(actor: ActorDef<'i>) -> Result<EntryRef, Refusal>;
    /// New user items, one entry. Refused past [PUT_ITEMS_MAX], for an item with another id than its place gives, or
    /// one that breaks a rule of user items; then none is put.
    #[since = "w2.1"]
    fn put_items(items: PutItems<'i>) -> Result<EntryRef, Refusal>;
    /// User items put and deleted, in order, one entry. Refused past [EDIT_ITEMS_MAX], for a new item with another id
    /// than its edit's place gives, a delete of an item the project lacks, or an item that breaks a rule of user items;
    /// then none is changed.
    #[since = "w4.2"]
    fn edit_items(items: EditItems<'i>) -> Result<EntryRef, Refusal>;
    /// Another project's runs shown here, read from its file: whole, or those a put names `from` it. Refused for the
    /// project itself.
    #[since = "w4.4"]
    fn reference(reference: Reference<'i>) -> Result<EntryRef, Refusal>;
    /// A reference dropped. Refused while a put from its project or a pin of a run only it reaches is in force.
    #[since = "w4.4"]
    fn dereference(dereference: Dereference) -> Result<EntryRef, Refusal>;
    /// Runs of a referenced project copied into this project's file. Refused for a project not referenced.
    #[since = "w4.4"]
    fn absorb(absorb: Absorb<'i>) -> Result<EntryRef, Refusal>;
    /// A piece of the project cut: the first entry of the piece the cut starts. Only the store writes it.
    #[since = "w4.7"]
    fn piece_cut(cut: PieceCut<'i>) -> Result<EntryRef, Refusal>;
    /// Stretches of a run's tracks dropped by a memory bound. Refused for a track the run lacks, a span that is an
    /// instant, or a run whose bytes are removed. Only the store writes it.
    #[since = "w4.11"]
    fn evicted(evicted: Evicted<'i>) -> Result<EntryRef, Refusal>;
    /// A track of a run records nothing from a tick on. Refused for a track the run lacks, or a run whose bytes are
    /// removed.
    #[since = "w4.15"]
    fn gap_from(gap: GapFrom) -> Result<EntryRef, Refusal>;
}
