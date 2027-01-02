//! The contract of eventfull: every type a store, a file, a widget and a tool share, as wire_weaver types. The
//! README tells them apart. These lines go into every file, with the types' own docs, as [SNAPSHOT_BUNDLE]: keep them
//! short.
#![cfg_attr(not(feature = "std"), no_std)]

mod blobs;
mod burst;
#[cfg(feature = "std")]
mod carry;
#[cfg(feature = "std")]
mod clocks;
mod ends;
mod entry;
mod head;
mod hints;
mod ids;
mod keep;
#[cfg(feature = "std")]
mod keep_holes;
mod keep_overview;
#[cfg(feature = "std")]
mod keep_state;
#[cfg(feature = "std")]
mod layers;
#[cfg(feature = "std")]
mod lost_steps;
mod map_track;
mod media;
#[cfg(feature = "std")]
mod model;
mod needs;
mod paths;
mod project;
#[cfg(feature = "std")]
mod refs;
mod run;
#[cfg(feature = "std")]
mod show;
mod slots;
#[cfg(feature = "std")]
mod stretches;
#[cfg(feature = "std")]
mod touched;
#[cfg(feature = "std")]
mod undo_bytes;
#[cfg(feature = "std")]
mod undo_kinds;
mod user;
mod wire;

pub use blobs::{ATTACHMENTS_MAX, BLOB_LANES_MAX, BLOBS_MAX, DropBlobs, LARGE_BLOB_BYTES, StoredBlob};
pub use burst::{BURST_PATH, Burst};
pub use ends::{EndStretch, FileEnd, RUN_ENDS_BYTES_MAX, TRACK_END_STRETCHES_MAX, TrackEnd};
pub use entry::{
    Abort, Absorb, Actor, Attach, Call, Combine, Compact, Create, Cut, DeleteItem, Dereference, Detach, DropMapSegment, EditItems,
    EndMirror, Entry, EntryRef, EntryTrack, Evicted, EvictedTrack, Eviction, FactRef, FileId, Frontier, Gap, GapFrom, HeadRef, ItemEdit,
    Keep, KeptClock, MirrorFailed, NewItem, OpenId, Opened, PieceCut, Pin, ProjectId, ProjectRef, Prune, PruneTrack, Put, PutItems,
    PutMapSegment, Reach, Redo, Reference, Relink, RestorePoint, Revert, RunExtent, RunOnly, SHOW_PUTS_MAX, SavedAs, SetMirror, ShowPuts,
    StoreTransaction, Stretch, Tracks, Undo, Unpin, Withdraw,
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
pub use ids::{BlobRef, ClockRef, ContentHash, ItemRef, RunId, TrackId, TrackIdentity};
pub use keep::{
    AroundWhat, DROP_BATCH_PIECES, DROP_BATCH_TIME, DROPPED_SPANS_MAX, DropWhy, Dropped, DroppedSpan, HOLES_MAX, HeldInMemory, HoldKept,
    Hole, InMemory, JUDGES_MAX, JudgeMarks, KEEP_AROUND_MAX, KEEP_MARGIN_MAX, KEEP_NAME_BYTES_MAX, KEEP_RULES_MAX, KEEP_WHY_BYTES_MAX,
    KEPT_SPANS_MAX, KEPT_STRETCHES_MAX, KeepAround, KeepOnDisk, KeepRefusal, KeepRule, KeepRuleFrom, KeepSetting, KeepWindow, KeptNow,
    KeptSpan, KeptStretch, MarkOfJudge, NOT_KEPT_COUNTS_MAX, NamedBy, NotKept, NotKeptCount, NotKeptWhy, NotOnDisk, OnHungJudge,
    OnKeptFull, RuleSince, SetKeepRule, Unjudged,
};
pub use keep_overview::{
    OVERVIEW_HERE_BYTES_MAX, OVERVIEW_PARTS_MAX, OVERVIEW_VALUE_BYTES_MAX, OverviewChange, OverviewHeld, OverviewNodes, OverviewPart,
    OverviewRange,
};
pub use map_track::{
    MAP_FROM_DIMENSION, MAP_ITEM_PATH, MAP_TO_DIMENSION, MAP_TRACK_NAME, MAP_TRACK_ROOT, MapItem, map_track_key, map_track_pair,
};
#[cfg(feature = "std")]
pub use map_track::{clock_hex, map_of_items, map_track_identity};
pub use media::{
    Frame, FrameType, KEY_PATH, Key, MediaRef, MediaStream, PACKET_PADDING, PACKET_PATH, Packet, Ratio32, SideData, SoundParams,
    StreamKind, StreamMedia, StreamParams, StreamSetup, VideoParams,
};
#[cfg(feature = "std")]
pub use needs::NeedOwned;
pub use needs::{NEED_BYTES_MAX, NEEDS_MAX, Need, NeedRefusal};
pub use paths::{
    EDIT_PATHS_MAX, EditPaths, MEDIA_TYPE_BYTES_MAX, PATH_BYTES_MAX, PATH_EDIT_BYTES_MAX, PATH_NAMED_MAX, PATH_VALUE_BYTES_MAX, PathBlob,
    PathContent, PathEdit, PathFault, PathKey, PathRefusal, PathRoot, PathValue, PutPath, RemovePath,
};
pub use project::{Limit, Missing, PutsRefusal, Refusal, UserRefusal};
pub use run::{
    COVERS_PARTS_MAX, ChainEntry, ChainRef, ChunkVerdictKind, ChunkVerdictRecord, CoversPartsRefused, Declared, DefinitionsGathered,
    FeedStretch, InputCheckpoint, InputRead, LeftOut, LeftOutCause, LineageOff, LiveLogMark, OpenRead, OriginStretch, Producer,
    RangeHashed, RepeatedSequence, RunDescribe, RunRecord, StoreNote, TrackRead, Unfolded,
};
pub use slots::{
    AbsorbedSlot, ClocksSlot, CutSlot, EntryMark, HeadSlot, HoleKey, ItemSlot, ItemVersion, JudgesSlot, KeepRulesSlot, Kept, MirrorsSlot,
    NeedsSlot, NextSlot, NotKeptSlot, OverviewKey, PathVersionKey, PathVersionSlot, PinKey, PinSlot, PutHold, PutShows, PutSlot,
    ReferenceSlot, RunSegmentKey, RunSlot, RunTrackKey, SLOT_PATH, SegmentKey, SegmentSlot, Slot, SlotKey, TrackPage, TrackSlot,
    TracksSlot, WithheldSlot,
};
pub use user::{
    ACTOR_NAME_BYTES_MAX, ANCHORS_MAX, ActorDef, ActorId, ActorKind, Anchor, CLIP_EFFECTS_MAX, CLIP_NAME_BYTES_MAX, CLIP_PATH,
    CLIP_SOURCES_MAX, Clip, ClipSource, Colour, Comment, DrawOn, Drawing, EDIT_ITEMS_MAX, Grade, Label, Marker, MarkerKind, On,
    PUT_ITEMS_MAX, Place, Point, Shape, TAG_BYTES_MAX, TAGS_MAX, TEXT_BYTES_MAX, ThreadState, UserItem, ValueSpan,
};

#[cfg(feature = "std")]
pub use blobs::DropBlobsOwned;
#[cfg(feature = "std")]
pub use carry::{PLACE_MAX, PLACE_STEP_MAX};
#[cfg(feature = "std")]
pub use clocks::{KEPT_CLOCKS_MAX, KeptClocks};
#[cfg(feature = "std")]
pub use ends::TrackEndOwned;
#[cfg(feature = "std")]
pub use entry::{
    AbortOwned, AbsorbOwned, AttachOwned, CallOwned, CombineOwned, CompactOwned, CreateOwned, CutOwned, EditItemsOwned, EndMirrorOwned,
    EntryOwned, EvictedOwned, ItemEditOwned, KeepOwned, MirrorFailedOwned, NewItemOwned, OpenedOwned, PieceCutOwned, PruneOwned,
    PutItemsOwned, PutOwned, ReferenceOwned, RelinkOwned, RestorePointOwned, SetMirrorOwned, ShowPutsOwned, StoreTransactionOwned,
    TracksOwned, WithdrawOwned,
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
pub use keep::{
    DropWhyOwned, DroppedOwned, HoleOwned, JudgeMarksOwned, KeptNowOwned, KeptStretchOwned, MarkOfJudgeOwned, NamedByOwned,
    NotKeptCountOwned, NotKeptOwned, UnjudgedOwned,
};
#[cfg(feature = "std")]
pub use keep_holes::Holes;
#[cfg(feature = "std")]
pub use keep_overview::{OverviewChangeOwned, OverviewHeldOwned, OverviewNodesOwned, OverviewPartOwned};
#[cfg(feature = "std")]
pub use keep_state::KeepState;
#[cfg(feature = "std")]
pub use layers::{Hider, Layer, Puts, PutsRevision, Shows, Source};
#[cfg(feature = "std")]
pub use media::{
    MediaRefOwned, MediaStreamOwned, PacketOwned, SideDataOwned, SoundParamsOwned, StreamMediaOwned, StreamParamsOwned, StreamSetupOwned,
    VideoParamsOwned,
};
#[cfg(feature = "std")]
pub use model::{
    CutState, ManualSegment, ProjectModel, ProjectState, PutState, RunState, UNDO_DEPTH_MAX, UNSTATED_INVERSE_BYTES_MAX, add_eviction,
};
#[cfg(feature = "std")]
pub use paths::{
    EditPathsOwned, PathBlobOwned, PathContentOwned, PathEditOwned, PathValueOwned, PathVersion, PutPathOwned, RemovePathOwned,
};
#[cfg(feature = "std")]
pub use refs::{AbsorbedState, ReferenceState};
#[cfg(feature = "std")]
pub use run::{
    ChainEntryOwned, DeclaredOwned, FeedStretchOwned, InputReadOwned, ProducerOwned, RepeatedSequenceOwned, RunDescribeOwned,
    RunRecordOwned, TrackReadOwned,
};
#[cfg(feature = "std")]
pub use slots::{
    AbsorbedSlotOwned, ClocksSlotOwned, CutSlotOwned, ItemSlotOwned, ItemVersionOwned, JudgesSlotOwned, KeepRulesSlotOwned, KeptOwned,
    MirrorsSlotOwned, NeedsSlotOwned, NotKeptSlotOwned, PathVersionSlotOwned, PutShowsOwned, PutSlotOwned, ReferenceSlotOwned,
    RunSlotOwned, SlotOwned, TrackSlotOwned, TracksSlotOwned, WithheldSlotOwned,
};
#[cfg(feature = "std")]
pub use touched::{TOUCHED_TRACKS_MAX, Touched, TouchedTracks};
#[cfg(feature = "std")]
pub use undo_kinds::{UndoKind, UndoKinds, UndoStep};
#[cfg(feature = "std")]
pub use user::{
    ActorDefOwned, AnchorOwned, ClipOwned, CommentOwned, DrawingOwned, GradeOwned, LabelOwned, MarkerOwned, OnOwned, ShapeOwned,
    UserItemOwned, is_clip, is_comment,
};

pub use wire::reads_wire;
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

/// The wire version a [type_ref] states: the oldest that reads whatever these types hold but a blob.
///
/// A project that holds blobs ([Call::PutBlob]) states [WIRE_OF_OWNED_CLOCKS] on its project track, one with paths
/// ([Call::EditPaths]) [WIRE_OF_PATHS], one with a withheld put or a [Call::ShowPuts] [WIRE_OF_WITHHELD_PUTS], one with a
/// keep rule or what one left [WIRE_OF_KEEP_RULES], one with a bank of digital signals [WIRE_OF_BANKS],
/// one with a track in a folder of piece files [WIRE_OF_KEEP_FOLDERS], one with a rule that keeps around items
/// [WIRE_OF_KEEP_AROUND], one with an overview of what a rule let go of [WIRE_OF_KEEP_OVERVIEWS], one whose data was held in
/// memory only while it was recorded [WIRE_OF_HELD_IN_MEMORY], one with a need [WIRE_OF_NEEDS]. One that
/// never did stays readable by a build of this version. A later revision that older readers can't take moves this up, or is stated as blobs are.
pub const WIRE_WITHOUT_BLOBS: WireVersion = WireVersion::new(4, 16);

/// The wire version a run's describe states when the run owns its clocks.
///
/// Each of its clock definitions names the run as owner, so other runs of the file with a clock of the same key change
/// nothing of it.
///
/// A run whose describe states an older one was begun by a build that shared one definition per key among all runs. It
/// keeps that wire when a later build writes it on.
pub const WIRE_OF_OWNED_CLOCKS: WireVersion = WireVersion::new(4, 18);

/// The wire version a project states that holds a blob longer than [LARGE_BLOB_BYTES], or one on a lane above 0
/// ([StoredBlob::lane]).
///
/// A build before it takes no longer blob, and would look for the bytes on lane 0.
pub const WIRE_OF_LARGE_BLOBS: WireVersion = WireVersion::new(4, 19);

/// The wire version a project states once a path was ever changed ([Call::EditPaths]), or once it keeps a clock of places
/// ([KeptClock::places]).
///
/// A build before it would lose the paths.
pub const WIRE_OF_PATHS: WireVersion = WireVersion::new(4, 21);

/// The wire version a project states that holds a withheld put ([Put::withheld]) or a [Call::ShowPuts].
///
/// A build before it would show what is withheld, beside what it replaces.
pub const WIRE_OF_WITHHELD_PUTS: WireVersion = WireVersion::new(4, 22);

/// The wire version a project states once a track of it had a keep rule ([Call::SetKeepRule]), a kept stretch or data
/// dropped by a rule.
///
/// A build before it would take what a rule dropped for lost, and record on without the rule.
pub const WIRE_OF_KEEP_RULES: WireVersion = WireVersion::new(4, 24);

/// The wire version a project states from its first bank of digital signals on, a track of kind
/// [Levels](TrackKindOwned::Levels).
///
/// No type of this crate changed with it. A build before it knows no such track and would leave its data out without a word.
pub const WIRE_OF_BANKS: WireVersion = WireVersion::new(4, 25);

/// The wire version a project states once a track of it lies in a folder of piece files of its own, or the marks of its
/// judges are kept ([Call::JudgeMarks]).
///
/// A build before it looks for one stream file per track and would take the track for lost.
pub const WIRE_OF_KEEP_FOLDERS: WireVersion = WireVersion::new(4, 27);

/// The wire version a project states once a keep rule of it keeps the data around items ([KeepRule::around]).
///
/// A build before it would show the rule without that, and keep nothing around what a decoder calls an error.
pub const WIRE_OF_KEEP_AROUND: WireVersion = WireVersion::new(4, 28);

/// The wire version a project states once an overview is kept of what a keep rule let go of ([Dropped::overview]).
///
/// A build before it would lose the overview, which nothing can make again.
pub const WIRE_OF_KEEP_OVERVIEWS: WireVersion = WireVersion::new(4, 30);

/// The wire version a project states while data of a track is held in memory only ([Call::HeldInMemory]), and once some of
/// it was lost there ([NotOnDisk]).
///
/// A build before it would take what is not in a file for damage.
pub const WIRE_OF_HELD_IN_MEMORY: WireVersion = WireVersion::new(4, 31);

/// The wire version a project states once it has a need ([Call::Need]).
///
/// A build before it would open the project without asking its host whether it knows the need.
pub const WIRE_OF_NEEDS: WireVersion = WireVersion::new(4, 32);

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
        wire: Some(WIRE_WITHOUT_BLOBS),
    }
}

/// [type_ref], owned.
#[cfg(feature = "std")]
pub fn type_ref_owned(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: crate_version().make_owned(),
        path: path.to_owned(),
        wire: Some(WIRE_WITHOUT_BLOBS),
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
    /// Bytes stored in the project file. Refused past [BLOBS_MAX]. Only the store writes it.
    #[since = "w4.17"]
    fn put_blob(put: StoredBlob) -> Result<EntryRef, Refusal>;
    /// Bytes gone from the project file. Only the store writes it.
    #[since = "w4.17"]
    fn drop_blobs(drop: DropBlobs<'i>) -> Result<EntryRef, Refusal>;
    /// Values put at paths and removed from them, one entry. Refused past [EDIT_PATHS_MAX], for a path or a value that
    /// breaks a rule of paths ([PathFault]), or a run that is hidden; then none is changed.
    #[since = "w4.19"]
    fn edit_paths(edit: EditPaths<'i>) -> Result<EntryRef, Refusal>;
    /// Puts shown and hidden, user items and paths changed, one entry. Refused past [SHOW_PUTS_MAX], for a put to show that
    /// is not withheld or whose run is deleted, a put to hide that is not shown, a put named twice, and for what
    /// [Self::edit_items] and [Self::edit_paths] refuse; then nothing is changed.
    #[since = "w4.22"]
    fn show_puts(show: ShowPuts<'i>) -> Result<EntryRef, Refusal>;
    /// A track's keep rule set or turned off. Refused for a rule without a window, or a window or a wait of 0
    /// ([KeepRefusal]), and for a margin longer than [KEEP_MARGIN_MAX]; setting it is the permission to remove data recorded from its [KeepRuleFrom] on.
    #[since = "w4.24"]
    fn set_keep_rule(set: SetKeepRule) -> Result<EntryRef, Refusal>;
    /// Where the newest rule of a track starts to cover it. Refused before what is covered or gone already. Only the store
    /// writes it.
    #[since = "w4.24"]
    fn keep_rule_from(from: KeepRuleFrom) -> Result<EntryRef, Refusal>;
    /// Stretches kept. Refused past [KEPT_SPANS_MAX], and past [KEPT_STRETCHES_MAX] of a run that each have data.
    #[since = "w4.24"]
    fn kept_stretch(kept: KeptStretch<'i>) -> Result<EntryRef, Refusal>;
    /// A kept stretch let go, or held again.
    #[since = "w4.24"]
    fn hold_kept(hold: HoldKept) -> Result<EntryRef, Refusal>;
    /// Stretches asked for and not kept. Only the store writes it.
    #[since = "w4.24"]
    fn not_kept(not_kept: NotKept<'i>) -> Result<EntryRef, Refusal>;
    /// Data of a track gone by its rule. Refused for data the rule named does not cover, a reason it does not give, data a
    /// stretch holds unless the budget is full, data gone already, and a closed run. Only the store writes it.
    #[since = "w4.24"]
    fn dropped(dropped: Dropped<'i>) -> Result<EntryRef, Refusal>;
    /// How far the judges of a track got, in place of what was told of it. Refused for a name twice and past [JUDGES_MAX].
    /// Only the store writes it.
    #[since = "w4.27"]
    fn judge_marks(marks: JudgeMarks<'i>) -> Result<EntryRef, Refusal>;
    /// Which data of a track is in memory only. Refused under a rule the track does not have, and for a closed run unless it
    /// says that none is. Only the store writes it.
    #[since = "w4.31"]
    fn held_in_memory(held: HeldInMemory) -> Result<EntryRef, Refusal>;
    /// Whoever reads the project must know the need. Refused for a bad name and past [NEEDS_MAX]. Nothing undoes it.
    #[since = "w4.32"]
    fn need(need: Need<'i>) -> Result<EntryRef, Refusal>;
}
