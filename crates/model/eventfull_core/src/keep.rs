//! Keep rules (CORE-277): what a person sets on one track so that its old data goes, what is kept of it all the same, and
//! what went. Every stretch gone names its rule and its reason, for good.
//!
//! - A rule covers no data recorded before it. An undo can't tell how far the track had got, so a rule set, undone or
//!   redone covers nothing until its writer says from where ([KeepRuleFrom]). A rule turned off ends its cover for good.
//! - An item goes only when every rule set since it was recorded lets it go: a looser rule holds for all that is still
//!   there, a tighter one for what is recorded after it.
//! - A [Dropped] entry is written and safe before the bytes go. From then on they are never read again, also where a kill
//!   left them in the file: a hole is the same at every open. The next writer frees them.
//! - A writer gathers what is due: at most one [Dropped] of a track for each [DROP_BATCH_PIECES] pieces or
//!   [DROP_BATCH_TIME], whichever comes first. The same for [NotKept].
//!
//! Names and texts come from modules and files: a reader cleans them before it shows them, as any other text.

use exact_units::{Bytes, Nanos};
use shrink_wrap::ArrayVec;
use shrink_wrap::prelude::*;

use crate::entry::FactRef;
use crate::ids::{ItemRef, RunId, TrackId};
use crate::keep_overview::OverviewChange;
#[cfg(feature = "std")]
use crate::keep_overview::OverviewChangeOwned;
use crate::user::ActorId;
use eventfull_time::{Tick, TickSpan};

/// Pieces due that a writer names in one [Dropped] at most before their bytes go: they add to the memory a rule bounds.
pub const DROP_BATCH_PIECES: usize = 8;
/// The longest a writer waits for more after the first piece came due, or the first stretch was not kept.
pub const DROP_BATCH_TIME: Nanos<u64> = Nanos::new(10_000_000_000);
/// Spans of one [Dropped].
pub const DROPPED_SPANS_MAX: usize = 256;
/// Spans of one [KeptStretch].
pub const KEPT_SPANS_MAX: usize = 256;
/// Kept stretches of one run. One more takes the place of the oldest whose data is all gone; else it is refused, and
/// counted by a [NotKept].
pub const KEPT_STRETCHES_MAX: usize = 4096;
/// Bytes of the name of a judge or a trigger.
pub const KEEP_NAME_BYTES_MAX: usize = 256;
/// Bytes of why a stretch is kept.
pub const KEEP_WHY_BYTES_MAX: usize = 1024;
/// Judges one reason names.
pub const JUDGES_MAX: usize = 16;
/// Holes of one track told apart by rule and reason. Past it a hole joins the one it touches by item number and tick, whose
/// [Hole::also] says so.
pub const HOLES_MAX: usize = 4096;
/// Counts of one track's [NotKept]s; what more names ask for is counted under [NamedBy::Others].
pub const NOT_KEPT_COUNTS_MAX: usize = 64;
/// Entries of one rule's [KeepRule::around].
pub const KEEP_AROUND_MAX: usize = 8;
/// The longest margin of a [KeepAround]: an hour. A longer one would hold a track's data back for as long.
pub const KEEP_MARGIN_MAX: Nanos<u64> = Nanos::new(3_600_000_000_000);
/// Rules of one track that data still there may be under. Past it the oldest is forgotten: what only it covered stays.
pub const KEEP_RULES_MAX: usize = 256;

/// What is held of a track: its newest part always, older data only where it is kept.
///
/// The bytes a track takes never pass the window, [Self::wait_max] and [Self::kept_max] together, one batch of pieces due, the
/// piece being written and one more: the oldest is held whole while a part of it is in the window. Pieces count with the
/// definitions each starts with. A track's late items are held by the same rule apart from it, so it may take twice that.
///
/// Kept stretches are held by whole pieces, which [Self::kept_max] counts: one at the edge of it may be kept in part. What was
/// recorded before the track's rule is in none of these bounds, as no rule covers it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct KeepRule {
    pub window: KeepWindow,
    /// Most bytes past the window that wait for a judge; never 0.
    pub wait_max: Bytes<u64>,
    /// Most bytes of kept stretches; 0 keeps none.
    pub kept_max: Bytes<u64>,
    pub hung: OnHungJudge,
    pub full: OnKeptFull,
    /// A thin overview of what goes stays ([OverviewPart](crate::OverviewPart)): a few values for each stretch. Turned off,
    /// nothing more is made; what was made stays.
    pub overview: bool,
    pub disk: KeepOnDisk,
    /// What a decoder of the track calls an error or a warning keeps the data around it, as each of these asks: the
    /// stretch is what they ask for together. Empty, the default, keeps nothing by itself. At most
    /// [KEEP_AROUND_MAX](crate::KEEP_AROUND_MAX).
    #[default = Default::default()]
    #[since = "w4.28"]
    pub around: ArrayVec<KeepAround, KEEP_AROUND_MAX>,
}

impl KeepRule {
    /// The rule of these bounds with every setting at its default.
    pub const fn new(window: KeepWindow, wait_max: Bytes<u64>, kept_max: Bytes<u64>) -> Self {
        Self {
            window,
            wait_max,
            kept_max,
            hung: OnHungJudge::DropAndTell,
            full: OnKeptFull::KeepFirst,
            overview: true,
            disk: KeepOnDisk::KeptWhileRecording,
            around: ArrayVec::new(),
        }
    }

    /// How far before an item its stretch may begin, as the widest of [Self::around] asks: a judge's mark stays that far
    /// behind what it has looked at.
    pub fn before_max(&self) -> Nanos<u64> {
        self.around.iter().map(|a| a.before).max().unwrap_or(Nanos::new(0))
    }
}

/// Items of a decoder that keep the data around them, and how much of it ([KeepRule::around]).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct KeepAround {
    pub what: AroundWhat,
    /// Kept before the item's start, at most [KEEP_MARGIN_MAX](crate::KEEP_MARGIN_MAX).
    pub before: Nanos<u64>,
    /// Kept after the item's end, at most [KEEP_MARGIN_MAX](crate::KEEP_MARGIN_MAX); the item's own length where that is
    /// longer.
    pub after: Nanos<u64>,
}

impl Default for KeepAround {
    /// Errors, with 10 ms before and after them.
    fn default() -> Self {
        let margin = Nanos::new(10_000_000);
        Self { what: AroundWhat::Errors, before: margin, after: margin }
    }
}

/// Which items a [KeepAround] is about, by the flags their decoder set.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum AroundWhat {
    /// Those it calls errors.
    Errors,
    /// Those it calls warnings, and errors too.
    Warnings,
}

/// The newest part of a track, always held: as long and as large as both bounds allow. One of them at least, none of them 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct KeepWindow {
    pub age: Option<Nanos<u64>>,
    pub bytes: Option<Bytes<u64>>,
}

/// What happens when a judge hangs and [KeepRule::wait_max] is reached. A judge is a reader that names what to keep.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum OnHungJudge {
    /// The oldest waiting data goes unjudged, and its hole says so ([DropWhy::Unjudged]).
    DropAndTell,
    /// The run stops recording, and its [Abort](crate::Abort) says why.
    StopRecording,
}

/// What happens when [KeepRule::kept_max] is reached.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum OnKeptFull {
    /// What is kept stays, new stretches are not kept ([DropWhy::KeptFull]).
    KeepFirst,
    /// The oldest kept stretches go for the new ones ([DropWhy::LetGo]).
    KeepNewest,
}

/// What of a track under a rule is written to disk.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum KeepOnDisk {
    /// Kept stretches, while the session itself is recorded to disk; else they stay in memory.
    KeptWhileRecording,
    /// Nothing.
    Nothing,
    /// The window too: all of the track is written once.
    Window,
}

/// The rule of track `track` of run `run` from now on; none turns it off. The rule before undoes it. It covers nothing until
/// a [KeepRuleFrom], and an undo of it brings no data back.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct SetKeepRule {
    pub run: RunId,
    pub track: TrackId,
    pub rule: Option<KeepRule>,
}

/// The newest rule of track `track` covers the items or samples numbered from `next` on. Its writer says so once it has cut a
/// piece there, the first one written under the rule. Nothing undoes it.
///
/// A stretch without an item that ends at `next` has that number too, recorded before the rule or after it: this can't tell
/// which. The writer can, as it cuts there, and lets none from before go.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct KeepRuleFrom {
    pub run: RunId,
    pub track: TrackId,
    pub next: u64,
}

/// Stretches of a run's tracks kept past the window. Its [FactRef] names it; a [HoldKept] undoes it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct KeptStretch<'i> {
    pub run: RunId,
    /// One at least, at most [KEPT_SPANS_MAX](crate::KEPT_SPANS_MAX).
    pub spans: RefVec<'i, KeptSpan>,
    pub by: NamedBy<'i>,
    /// The item it is kept for.
    pub item: Option<ItemRef>,
    /// Why, for people.
    pub why: Option<&'i str>,
    /// The kept stretch, all its data gone, that gives its place to this one in a run with
    /// [KEPT_STRETCHES_MAX](crate::KEPT_STRETCHES_MAX) of them: its writer names one that holds no late item either, which the
    /// state alone can't tell. None takes the oldest whose ticks are all gone.
    pub instead_of: Option<FactRef>,
}

/// Ticks of a track to keep, on its own clock. Margins before and after are in it already: a reader adds none.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct KeptSpan {
    pub track: TrackId,
    pub span: TickSpan,
}

/// What asked to keep a stretch; the entry's actor says for whom.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum NamedBy<'i> {
    /// A person.
    Hand,
    /// A trigger, by its name.
    Trigger(&'i str),
    /// A judge, by its name.
    Judge(&'i str),
    /// Any, once a track counts [NOT_KEPT_COUNTS_MAX](crate::NOT_KEPT_COUNTS_MAX) names.
    Others,
}

/// Kept stretch `of` let go, or held again: the other undoes it. One let go stays for one more window.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HoldKept {
    pub of: FactRef,
    pub held: bool,
}

/// `count` more stretches of a track that were asked for and not kept, all between the ends of `span`. The state adds them
/// up. Nothing undoes it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct NotKept<'i> {
    pub run: RunId,
    pub track: TrackId,
    pub by: NamedBy<'i>,
    pub why: NotKeptWhy,
    pub count: u64,
    pub span: TickSpan,
}

/// Why a stretch asked for is not kept.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum NotKeptWhy {
    /// [KeepRule::kept_max] was reached.
    BudgetFull,
    /// The run has [KEPT_STRETCHES_MAX](crate::KEPT_STRETCHES_MAX) of them.
    TooMany,
    /// The data was gone before it was asked for.
    Gone,
}

/// How far each judge of a track got, in place of what an earlier one says of the track. Nothing undoes it.
///
/// What a judge made up to its mark, and the stretches it named there, are in the files before this is.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct JudgeMarks<'i> {
    pub run: RunId,
    pub track: TrackId,
    /// Each name once, at most [JUDGES_MAX](crate::JUDGES_MAX); none once every one finished.
    pub judges: RefVec<'i, MarkOfJudge<'i>>,
}

/// How far one judge got.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct MarkOfJudge<'i> {
    pub name: &'i str,
    /// The tick of the track's clock before which it names nothing more; none until it said so.
    pub mark: Option<Tick>,
}

/// Which data of track `track` of run `run` is held in memory only, in place of what an earlier one says of the track. Nothing
/// undoes it.
///
/// A writer stopped by a crash leaves it: whoever opens the project next knows by it that what is missing was never in a file,
/// and that the numbers before [InMemory::before] may have been given out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HeldInMemory {
    pub run: RunId,
    pub track: TrackId,
    /// None once all that is left of the track is in its files.
    pub held: Option<InMemory>,
}

/// Data of a track that its keep rule holds in memory: the window, and what waits to be written or to go
/// ([KeepOnDisk::KeptWhileRecording]).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct InMemory {
    /// The entry that put the rule in force.
    pub rule: FactRef,
    /// No item or sample numbered from here on is recorded before the next [HeldInMemory] of the track. Most of the numbers
    /// before it may never have been given out: a writer says it ahead, so that it need not for every chunk.
    pub before: u64,
    /// Where the first item started that was held in memory since the track has data there.
    pub from: Tick,
    /// How far the track had got when this was written.
    pub tick: Tick,
}

/// Data of track `track` of run `run` that goes by rule `rule`, for the reason `why`. Nothing undoes it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Dropped<'i> {
    pub run: RunId,
    pub track: TrackId,
    /// The entry that put the rule in force: its [SetKeepRule], or the undo or redo of one.
    pub rule: FactRef,
    /// In order and apart by item number, at most [DROPPED_SPANS_MAX](crate::DROPPED_SPANS_MAX). Those of late items may
    /// overlap in ticks and come in any order of them; those of an ordered track are in order of both. One without an item and
    /// its neighbour at the same number never overlap, and come in order of tick.
    pub spans: RefVec<'i, DroppedSpan>,
    pub why: DropWhy<'i>,
    /// What stays of it where the rule asks for that ([KeepRule::overview]); none where nothing could be made.
    #[default = None]
    #[since = "w4.30"]
    pub overview: Option<OverviewChange<'i>>,
}

/// One stretch gone: the items or samples numbered `first` up to `end`, not with it. Without an item the two are equal, the
/// number of the next one: a stretch of a bank of digital signals in which no level changed.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct DroppedSpan {
    /// Where they started: from the first up to the next one still there, or to past the last. Of late items from the
    /// earliest start to past the latest: an item still there may start in between. Never empty without an item.
    pub span: TickSpan,
    pub first: u64,
    pub end: u64,
    /// What they took.
    pub bytes: Bytes<u64>,
}

/// Why data went, with the limit that decided: a card tells it without the rule.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum DropWhy<'i> {
    /// Past the window, every judge had passed it, and nothing kept it.
    PastWindow(KeepWindow),
    /// Past the window and [KeepRule::wait_max], before every judge had looked at it.
    Unjudged(Unjudged<'i>),
    /// It was asked for while [KeepRule::kept_max], given here, was reached.
    KeptFull(Bytes<u64>),
    /// It was kept, and went for newer stretches at [KeepRule::kept_max], given here.
    LetGo(Bytes<u64>),
    /// It was held in memory only ([HeldInMemory]) and never reached a file, kept or not.
    #[since = "w4.31"]
    NotOnDisk(NotOnDisk),
}

/// Why data held in memory never reached a file.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum NotOnDisk {
    /// Its writer stopped without closing the run: a crash, a kill or a power cut. Found at the next open to write, so how much
    /// it was is not known: [DroppedSpan::end] is the most there can have been, and [DroppedSpan::bytes] is 0.
    WriterStopped,
    /// The disk refused it while the run was closed: it was full, or failed.
    DiskRefused,
}

/// The judges that were behind.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct Unjudged<'i> {
    pub wait_max: Bytes<u64>,
    /// Their names, each once: one at least, at most [JUDGES_MAX](crate::JUDGES_MAX).
    pub judges: RefVec<'i, &'i str>,
}

/// A rule data still there may be under, as a run's state keeps it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RuleSince {
    /// The entry that put it in force, and who made it, when.
    pub by: FactRef,
    pub actor: ActorId,
    pub wall: Tick,
    pub rule: KeepRule,
    /// The first item it covers; none until its writer said so.
    pub next: Option<u64>,
}

/// A [KeptStretch] as a run's state keeps it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct KeptNow<'i> {
    /// Who made the entry, and when.
    pub actor: ActorId,
    pub wall: Tick,
    /// False once let go.
    pub held: bool,
    pub spans: RefVec<'i, KeptSpan>,
    pub by: NamedBy<'i>,
    pub item: Option<ItemRef>,
    pub why: Option<&'i str>,
}

/// A stretch gone, as a run's state keeps it: neighbouring [Dropped]s of one rule and one reason joined, where
/// no ticks lie between them.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Hole<'i> {
    /// All of it: its numbers, ticks and bytes.
    pub gone: DroppedSpan,
    /// [Dropped::rule].
    pub rule: FactRef,
    /// Why; of several [Unjudged] joined, every judge that was behind in some of it.
    pub why: DropWhy<'i>,
    /// Other reasons in it, one of a kind: only where the track had too many holes to tell them apart.
    pub also: RefVec<'i, DropWhy<'i>>,
    /// The wall times of the first and the last entry of it.
    pub from: Tick,
    pub to: Tick,
}

/// The [NotKept]s of one name and one reason added up.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct NotKeptCount<'i> {
    pub by: NamedBy<'i>,
    pub why: NotKeptWhy,
    pub count: u64,
    /// From the first to the last.
    pub span: TickSpan,
    /// The wall times of the first and the last entry.
    pub from: Tick,
    pub to: Tick,
}

/// Why a call of keep rules is refused.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum KeepRefusal {
    /// The rule has neither an age nor bytes for its window.
    NoWindow,
    /// The setting is 0.
    Zero(KeepSetting),
    /// A setting, a name or a reason of a kind a newer revision writes.
    UnknownKind,
    /// The run is closed: only its writer says this, while it writes.
    Closed { run: RunId },
    /// The track has no rule that waits for its start, or it starts before what an earlier rule covers or a hole.
    NoStart { track: TrackId },
    /// The rule named does not cover item `first`: it was recorded before the rule, or since it was turned off.
    NotCovered { first: u64 },
    /// The reason is not one the rule named gives.
    NotByRule { rule: FactRef },
    /// Stretch `by` keeps data of it.
    Held { by: FactRef },
    /// An item from `first` on is gone already.
    AlreadyGone { first: u64 },
    /// The spans of the call are not in order and apart by item number, or one of them holds neither an item nor a tick.
    BadSpans,
    /// The run has [KEPT_STRETCHES_MAX](crate::KEPT_STRETCHES_MAX) kept stretches, each with data.
    TooManyKept,
    /// A name or a text is empty or too long, or a list is.
    BadText,
    /// A margin of [KeepRule::around] is longer than `max`.
    #[since = "w4.28"]
    LongMargin { max: Nanos<u64> },
    /// The overview of a [Dropped] is not one, or takes the place of a part that is not there.
    #[since = "w4.30"]
    BadOverview,
    /// No [HeldInMemory] in force says that the rule named holds items from `first` on in memory.
    #[since = "w4.31"]
    NotInMemory { first: u64 },
}

/// A setting of a [KeepRule] that may not be 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum KeepSetting {
    /// [KeepWindow::age].
    WindowAge,
    /// [KeepWindow::bytes].
    WindowBytes,
    /// [KeepRule::wait_max].
    WaitMax,
}
