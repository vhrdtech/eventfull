//! Why a call of the [Project](crate::Project) trait is refused.

use shrink_wrap::prelude::*;

use crate::entry::{EntryRef, FactRef, FileId, ProjectId};
use crate::ids::{RunId, TrackId};
use crate::keep::KeepRefusal;
use crate::needs::NeedRefusal;
use crate::paths::PathRefusal;
use eventfull_time::Tick;

/// Why a call is refused; nothing is written.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Refusal {
    /// The call names something the project doesn't hold.
    Missing(Missing),
    /// The run began already.
    BeganAlready { run: RunId },
    /// The run is hidden.
    Hidden { run: RunId },
    /// The run is not hidden.
    NotHidden { run: RunId },
    /// A compact, a prune or a memory bound removed bytes of the run.
    Removed { run: RunId },
    /// A range on another clock than the track's.
    OtherClock { run: RunId, track: TrackId },
    /// Another process writes the run.
    WrittenElsewhere { run: RunId },
    /// A put of the run is shown; or, refusing a [Dereference](crate::Dereference), a put or a pin of the run, reached
    /// through the project it names, is in force; or a path's value names the run.
    Shown { run: RunId },
    /// The entry has no inverse, is undone already, or ends a chain of undos as long as one may be (`UNDO_DEPTH_MAX`).
    NotUndoable { of: EntryRef },
    /// A list of the call is longer than its limit.
    TooMany,
    /// A session writes the run: it began or was reopened, and is not closed since.
    Open { run: RunId },
    /// An undo, a redo or a revert would change back what entry `by`, made after the entry named and in force, changed
    /// since: undo `by` first.
    ChangedSince { of: EntryRef, by: EntryRef },
    /// An undo or a redo names an entry of another actor: that is a revert.
    OtherActor { of: EntryRef },
    /// A manual map segment overlaps another of the same two clocks, which starts at `a0`.
    MapOverlap { a0: Tick },
    /// Track `track` of the run is pruned: its data is gone.
    Pruned { run: RunId, track: TrackId },
    /// A user item or an actor's definition breaks a rule of user items.
    User(UserRefusal),
}

/// Why a user item or an actor's definition is refused, and a call of a kind added since [Refusal] was full.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum UserRefusal {
    /// The parent named is not a user item the project holds: never put, or deleted.
    ParentGone { parent: EntryRef },
    /// The item would sit two levels deep: its parent has a parent, or it has children of its own.
    Nested { parent: EntryRef },
    /// A list or a text is longer than its limit.
    OverLimit(Limit),
    /// The payload names eventfull's [Comment](crate::Comment) but does not decode as one.
    Malformed,
    /// An item of a [PutItems](crate::PutItems), or a new item of an [EditItems](crate::EditItems), has not the id its
    /// place in the entry gives it.
    #[since = "w2.1"]
    ForeignId { id: EntryRef },
    /// A [Clip](crate::Clip) that does not decode, plays no source, names an anchor its item lacks, a range that is an
    /// instant, or sits on an anchor that is not a span of a track.
    #[since = "w4.1"]
    BadClip,
    /// An edit of an [EditItems](crate::EditItems) of a kind a newer revision writes.
    #[since = "w4.2"]
    UnknownEdit,
    /// An edit of an [EditPaths](crate::EditPaths) breaks a rule of paths.
    #[since = "w4.19"]
    Path(PathRefusal),
    /// A [ShowPuts](crate::ShowPuts) names a put it can't show or hide.
    #[since = "w4.22"]
    Puts(PutsRefusal),
    /// A call of keep rules breaks one of theirs.
    #[since = "w4.24"]
    Keep(KeepRefusal),
    /// A [Need](crate::Need) breaks a rule of needs.
    #[since = "w4.32"]
    Need(NeedRefusal),
}

/// Why a [ShowPuts](crate::ShowPuts) is refused for the puts it names.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum PutsRefusal {
    /// A put to show is not withheld: it is shown, or withdrawn from every track.
    NotWithheld { put: FactRef },
    /// A put to hide is not shown: it is withheld, or withdrawn from every track.
    NotShown { put: FactRef },
    /// The call names the put twice.
    Twice { put: FactRef },
}

/// A limit of user items and actors.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Limit {
    /// [ANCHORS_MAX](crate::ANCHORS_MAX) anchors of one item.
    Anchors,
    /// [TEXT_BYTES_MAX](crate::TEXT_BYTES_MAX) bytes of a comment's text.
    TextBytes,
    /// [TAGS_MAX](crate::TAGS_MAX) tags of one comment.
    Tags,
    /// [TAG_BYTES_MAX](crate::TAG_BYTES_MAX) bytes of one tag.
    TagBytes,
    /// [ACTOR_NAME_BYTES_MAX](crate::ACTOR_NAME_BYTES_MAX) bytes of an actor's name, or of an item's credit.
    ActorNameBytes,
    /// [PUT_ITEMS_MAX](crate::PUT_ITEMS_MAX) items of one [PutItems](crate::PutItems).
    #[since = "w2.1"]
    Items,
    /// [CLIP_SOURCES_MAX](crate::CLIP_SOURCES_MAX) sources of one clip.
    #[since = "w4.1"]
    ClipSources,
    /// [CLIP_EFFECTS_MAX](crate::CLIP_EFFECTS_MAX) effects of one clip.
    #[since = "w4.1"]
    ClipEffects,
    /// [CLIP_NAME_BYTES_MAX](crate::CLIP_NAME_BYTES_MAX) bytes of a clip's name.
    #[since = "w4.1"]
    ClipNameBytes,
    /// [EDIT_ITEMS_MAX](crate::EDIT_ITEMS_MAX) edits of one [EditItems](crate::EditItems).
    #[since = "w4.2"]
    EditItems,
    /// [ATTACHMENTS_MAX](crate::ATTACHMENTS_MAX) blobs one item names.
    #[since = "w4.17"]
    Attachments,
    /// Bytes of one blob: given by builds before [WIRE_OF_LARGE_BLOBS](crate::WIRE_OF_LARGE_BLOBS), which has no such limit.
    #[since = "w4.17"]
    BlobBytes,
    /// [BLOBS_MAX](crate::BLOBS_MAX) blobs of one project.
    #[since = "w4.17"]
    Blobs,
    /// [KEPT_CLOCKS_MAX](crate::KEPT_CLOCKS_MAX) clocks that the entries of a project keep of one run
    /// ([Entry::clocks](crate::Entry::clocks)).
    #[since = "w4.18"]
    KeptClocks,
    /// [SHOW_PUTS_MAX](crate::SHOW_PUTS_MAX) puts shown, or as many hidden, by one [ShowPuts](crate::ShowPuts).
    #[since = "w4.22"]
    ShowPuts,
}

/// What a refused call names that the project doesn't hold.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Missing {
    Run(RunId),
    Track {
        run: RunId,
        track: TrackId,
    },
    Entry(EntryRef),
    File(FileId),
    /// A project the project does not reference ([Reference](crate::Reference)).
    #[since = "w4.4"]
    Reference(ProjectId),
    /// An entry before the state the project was read from ([Slot](crate::Slot)): its call is not held, so it is
    /// neither undone, redone nor reverted.
    #[since = "w4.6"]
    BeforeSnapshot(EntryRef),
    /// Bytes an item names that the project was not given ([PutBlob](crate::Call::PutBlob)).
    #[since = "w4.17"]
    Blob(crate::BlobRef),
    /// The entries before the place that an entry of a file states: past [PLACE_MAX](crate::PLACE_MAX), or more than
    /// [PLACE_STEP_MAX](crate::PLACE_STEP_MAX) after the entry before it, where no project gets.
    #[since = "w4.20"]
    EntriesBefore {
        place: u64,
    },
    /// What takes an entry back: longer than its file says, and with that of others more than a model holds
    /// ([UNSTATED_INVERSE_BYTES_MAX](crate::UNSTATED_INVERSE_BYTES_MAX)).
    #[since = "w4.20"]
    Inverse(EntryRef),
}
