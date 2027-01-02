//! Whether a project's state holds every call its entries make (CORE-207): a check that only reads.
//!
//! A project's entries are its record; its state is what they make, kept beside them as slots (CORE-165). A state can
//! lack calls the file still holds: an index that lists no block of theirs hides them from the open that reads by it,
//! and what that open writes next is made without them. Every later open then takes the poorer state as it stands and
//! says nothing.
//!
//! [check] finds the entries by reading the file block after block, no index asked, applies all of them from the
//! project's first, and holds the state in the file and the state an open reads against the result. How many entries
//! of each track a state took is counted in its slots, so a call lacking shows however little it changed.
//!
//! It is also where a whole project file is checked, the stream files beside it left out: every block is read, so recorded data that is damaged is counted
//! ([Check::damaged_data]) with no one reading its track. An open starts after a closed file's last close and passes no
//! data block (CORE-225): there, damage is told by the first read that touches it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eventfull_core::{CallOwned, EntryMark, EntryOwned, EntryTrack, ProjectId, ProjectModel, RunId, SlotKey, SlotOwned};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

use crate::error::{Refused, StoreError};
use crate::files::FileSystem;
use crate::project::Resolve;
use crate::references::{MissingReferences, Registry, Resolver};
use crate::store::{Follow, StoreOptions};

mod logged;
mod refuse;
mod replay;
mod scan;
mod shared;

use replay::Undos;

pub(crate) use logged::LoggedItems;
pub use logged::{LostItems, LostWhy};
pub use refuse::{LostItemsRule, StateRefused, UnsureState};

/// How far a [check] is, in bytes of the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Step {
    /// The entries are looked for
    Read { read: u64, of: u64 },
    /// The entries are applied and the states compared
    Replay,
}

/// What a [check] found.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Check {
    pub project: ProjectId,
    pub pieces: usize,
    /// Entries the file holds
    pub entries: u64,
    /// Entries no index lists: an eventfull before the fix passes over them when it opens the project
    pub unlisted: u64,
    /// Runs the entries begin
    pub runs: u64,
    /// Runs in the state an open of this build reads
    pub runs_when_opened: u64,
    /// Places in the file with bytes that are no good block, where the entries around them show that none is missing:
    /// recorded data is damaged there
    pub damaged_data: u64,
    /// Indexes and closes of the file that don't read, no data among them: an open finds by a scan what they listed, so
    /// nothing is lost, but takes longer. The verdict is damaged and repairable: a [compact](crate::Store::compact) writes
    /// them again
    pub damaged_indexes: u64,
    /// Items that runs logged and no read shows, though their records are in the file: an eventfull before the fix of
    /// CORE-249 recovered the run. Nothing repairs it, and the verdict is not about it. A file without the log's records,
    /// after a trim say, tells nothing of them
    pub lost_items: Vec<LostItems>,
    /// Bytes of attachments no entry names: of puts a crash or a cancel ended before their entry, or that are still under
    /// way, and of bytes put again. No damage: the next compact frees them
    pub unnamed_bytes: u64,
    /// Runs of an older build that share a clock with other runs, where the clock or a map from it was defined
    /// differently again: their times may be read by what another run said. A definition replaced is still in the
    /// file, as long as the piece it lies in: the newest of its number before the first track of the run
    pub clocks_redefined: Vec<RunId>,
    /// How many objects of each kind the entries make and the states hold
    pub objects: Vec<Objects>,
    /// The calls a state lacks, by the track they are on
    pub lacks: Vec<Lacks>,
    /// The first piece, from 0 in those held, whose slots lack calls at its start
    pub since_piece: Option<usize>,
    /// The objects of a state that are not what the entries make them
    pub differs: Vec<Differs>,
    /// The objects of a state that are what an older build made of the entries, where this one makes something else:
    /// after an undo of what was undone and redone before. No damage; the state holds every call
    pub made_by_older: Vec<Differs>,
    /// Calls that name others in a way that can't be told, or that the full state refuses: made on a poorer state.
    /// A person decides about them
    pub conflicts: Vec<Conflict>,
    /// Why the check can't say the project is whole
    pub undecided: Vec<Undecided>,
    /// The compacts its entries tell of
    pub compacts: Vec<CallAt>,
}

/// What a [Check] comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The state holds every call the project ever took
    Whole,
    /// The state lacks this many calls the file holds, or differs from what they make where none is lacking, or an index
    /// of the file doesn't read ([Check::damaged_indexes]). Repairable when the file still holds every entry
    Damaged { calls: u64, repairable: bool },
    /// Nothing lacking was found, but the file no longer holds or shows all it takes to say so
    Undecidable,
}

/// How many objects of one kind there are.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Objects {
    pub kind: ObjectKind,
    /// That the entries make
    pub made: u64,
    /// In the state written in the file; none when the file holds no state of its newest entry
    pub in_file: Option<u64>,
    /// In the state an open of this build reads; none when the open is refused
    pub when_opened: Option<u64>,
}

/// A kind of object a project's state holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ObjectKind {
    Run,
    /// A run on the timeline, or held back from it
    Put,
    Cut,
    /// A marker, a label, a comment, an application's own
    Item,
    /// A clock map's segment put by hand
    Segment,
    Pin,
    File,
    Actor,
    Reference,
    /// A copy of a referenced project
    Copy,
    /// Bytes kept beside the items: a comment's picture
    Attachment,
    /// A name of a file, a table, a script or a setting
    Path,
    /// The rules that let a track's old data go
    KeepRule,
    /// A stretch kept past its track's rule
    KeptStretch,
    /// A stretch of a track gone by its rule
    Hole,
}

impl ObjectKind {
    /// The kind of the object `slot` is of; none for one that only counts or lists.
    fn of(slot: &SlotKey) -> Option<Self> {
        match slot {
            SlotKey::Run(_) => Some(Self::Run),
            SlotKey::Put(_) | SlotKey::Withheld(_) => Some(Self::Put),
            SlotKey::Cut(_) => Some(Self::Cut),
            SlotKey::Item(_) => Some(Self::Item),
            SlotKey::Segment(_) | SlotKey::RunSegment(_) => Some(Self::Segment),
            SlotKey::Pin(_) => Some(Self::Pin),
            SlotKey::File(_) => Some(Self::File),
            SlotKey::Actor(_) => Some(Self::Actor),
            SlotKey::Reference(_) => Some(Self::Reference),
            SlotKey::Absorbed(_) => Some(Self::Copy),
            SlotKey::Blob(_) => Some(Self::Attachment),
            SlotKey::PathVersion(_) => Some(Self::Path),
            SlotKey::KeepRules(_) => Some(Self::KeepRule),
            SlotKey::KeptStretch(_) => Some(Self::KeptStretch),
            SlotKey::Hole(_) => Some(Self::Hole),
            _ => None,
        }
    }
}

/// The calls of one track a state lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Lacks {
    /// The run they are about; none for the project's own
    pub run: Option<RunId>,
    /// How many the state written in the file lacks
    pub in_file: u64,
    /// How many the state an open of this build reads lacks
    pub when_opened: u64,
    /// The calls: as many as the greater of the two when they are known, else all they may be
    pub among: Vec<CallAt>,
}

impl Lacks {
    /// How many calls are lacking.
    pub fn calls(&self) -> u64 {
        self.in_file.max(self.when_opened)
    }

    /// Whether [Self::among] are the calls lacking, not only what they may be.
    pub fn known(&self) -> bool {
        self.among.len() as u64 == self.calls()
    }
}

/// A call as its entry stands in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallAt {
    /// Its number among the entries the file holds, from 0
    pub entry: u64,
    /// The piece it lies in, from 0 in those held
    pub piece: usize,
    /// Its place among the project's entries as its writer counted; none in a file of an old writer
    pub place: Option<u64>,
    pub wall: Tick,
    /// The call's name, as `Put`
    pub call: String,
    pub run: Option<RunId>,
}

/// An object of a state that is not what the entries make it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Differs {
    pub object: SlotKey,
    /// In the state written in the file
    pub in_file: bool,
    /// In the state an open of this build reads
    pub when_opened: bool,
}

impl Differs {
    /// The kind of the object; none for a count or a list of the project's own.
    pub fn kind(&self) -> Option<ObjectKind> {
        ObjectKind::of(&self.object)
    }
}

/// A call the replay could not take as it was meant.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Conflict {
    pub call: CallAt,
    pub why: String,
}

/// Why a check can't say a project is whole.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Undecided {
    /// The project's first pieces are gone, their entries with them: trimmed or pruned
    FirstPiecesGone,
    /// Of the state that is all there is of those pieces, slots that don't read or break a rule: an open leaves them out
    SlotsLost { slots: u64 },
    /// Bytes that are no good block, with good ones after them
    Damage { places: u64, first: String },
    /// Entries of a newer eventfull, which this one doesn't read
    Unread { entries: u64 },
    /// Entries that were counted are not in the file
    EntriesGone { entries: u64 },
    /// Calls take from these projects what was not found: a project it rests on or references is not there, or is
    /// damaged itself
    OtherProjects { projects: Vec<ProjectId> },
    /// The state differs only where calls name others in a way that can't be told
    Conflicts { objects: u64 },
    /// An open is refused
    Refused { why: String },
}

impl Check {
    /// How many calls the state lacks.
    pub fn calls_lacking(&self) -> u64 {
        self.lacks.iter().map(Lacks::calls).sum()
    }

    /// Whether the state lacks calls or differs from what they make: a rewrite of the file would keep it so.
    pub(crate) fn is_state_poorer(&self) -> bool {
        self.calls_lacking() > 0 || !self.differs.is_empty()
    }

    pub fn verdict(&self) -> Verdict {
        let calls = self.calls_lacking();
        if self.is_state_poorer() || self.damaged_indexes > 0 {
            Verdict::Damaged { calls, repairable: self.undecided.is_empty() }
        } else if self.undecided.is_empty() {
            Verdict::Whole
        } else {
            Verdict::Undecidable
        }
    }
}

/// Check the project at `path`, a file or a folder of pieces, also while another process writes it.
///
/// It is opened to read alone: no lock is taken, nothing is written. The projects it references are found as `options` say, and opened to read;
/// one not found is no error ([Undecided::OtherProjects]).
///
/// Every block is read once, also those of recorded data, a buffer at a time; the entries and the state they make are held in
/// memory, no data is.
pub fn check(path: &Path, options: &StoreOptions) -> Result<Check, StoreError> {
    check_told(path, options, &mut |_| {})
}

/// [check], telling how far it is.
pub fn check_told(path: &Path, options: &StoreOptions, told: &mut dyn FnMut(Step)) -> Result<Check, StoreError> {
    let mut scan = scan::scan(&*options.files, path, &crate::project::structure_of(&options.files, path)?, told)?;
    let lost_items = std::mem::take(&mut scan.logged).into_lost();
    told(Step::Replay);
    let mut options = StoreOptions { missing_references: MissingReferences::Listed, ..options.clone() };
    // it tells whether the bytes are whole and shows no data, which is all a need is about
    options.project.needs_known = crate::KnownNeeds::All;
    let registry = Registry::new(&options, Follow::OnRefresh);
    let resolver = Resolver::root(registry.clone(), path)?;
    let read = || {
        let read = crate::project::read_model(&options.files, path, Some(&*resolver), crate::project::ReadFor::State)?;
        Ok(read.map(|read| read.model))
    };
    let mut check = compare(&scan, Some(&*resolver), read, || registry.not_found().into_iter().collect())?;
    check.lost_items = lost_items;
    Ok(check)
}

/// [check] of the project at `path` that this process writes, against `state`, the one it holds, in place of the one
/// an open would read. The project's writer is held and flushed, so the file holds what `state` was made of.
pub(crate) fn check_open(path: &Path, state: ProjectModel, resolver: Option<&dyn Resolve>) -> Result<Check, StoreError> {
    let mut scan = scan::scan(&FileSystem, path, &crate::project::structure_of(&FileSystem::shared(), path)?, &mut |_| {})?;
    let lost_items = std::mem::take(&mut scan.logged).into_lost();
    let mut check = compare(&scan, resolver, || Ok(Some(state)), Vec::new)?;
    check.lost_items = lost_items;
    Ok(check)
}

/// Hold the state in the file and the one `read` gives against what the entries of `scan` make; `not_found` are the
/// projects `read` did not find.
fn compare(
    scan: &scan::Scan,
    resolver: Option<&dyn Resolve>,
    read: impl FnOnce() -> Result<Option<ProjectModel>, StoreError>,
    not_found: impl FnOnce() -> Vec<ProjectId>,
) -> Result<Check, StoreError> {
    let project = scan.project.ok_or(StoreError::Refused(Refused::NotAProject))?;
    let mut undecided = Vec::new();
    let start = if scan.from_first {
        ProjectModel::new(project)
    } else {
        undecided.push(Undecided::FirstPiecesGone);
        let raw = scan.before.as_ref().unwrap_or(&scan.slots);
        let slots = decoded(raw);
        let unread = raw.len().saturating_sub(slots.len()) as u64;
        let start = ProjectModel::from_held_slots(project, slots);
        let slots = start.slots_left_out().saturating_add(unread);
        if slots > 0 {
            undecided.push(Undecided::SlotsLost { slots });
        }
        start
    };
    let replay = replay::replay(scan, start.clone(), resolver, Undos::AsOpened);
    let damaged = scan.damaged_entries();
    if let Some(first) = damaged.first() {
        undecided.push(Undecided::Damage { places: damaged.len() as u64, first: first.what.clone() });
    }
    if scan.unread > 0 {
        undecided.push(Undecided::Unread { entries: scan.unread });
    }
    if replay.places_gone > 0 {
        undecided.push(Undecided::EntriesGone { entries: replay.places_gone });
    }
    let opened = match read() {
        Ok(Some(model)) => Some(model),
        Ok(None) => {
            undecided.push(Undecided::Refused { why: "an open finds no entry in it".to_owned() });
            None
        }
        Err(e) => {
            undecided.push(Undecided::Refused { why: e.to_string() });
            None
        }
    };
    let not_found: BTreeSet<ProjectId> = replay.not_found.iter().copied().chain(not_found()).collect();
    // slots short of the newest entries are torn: an open puts them whole from the entries
    let in_file = (!scan.slots.is_empty() && scan.head_after == scan.entries.len()).then(|| decoded(&scan.slots));
    let mut check = Check {
        project,
        pieces: scan.pieces,
        entries: scan.entries.len() as u64,
        unlisted: scan.entries.iter().filter(|e| e.hidden_at(u64::MAX)).count() as u64,
        objects: objects(&replay.model, in_file.as_ref(), opened.as_ref()),
        lacks: lacks(scan, &replay, in_file.as_ref(), opened.as_ref()),
        since_piece: since_piece(scan),
        runs: scan.entries.iter().filter(|e| matches!(e.entry.call, CallOwned::Began(_))).count() as u64,
        runs_when_opened: opened.as_ref().map_or(0, |m| m.state.runs.len() as u64),
        damaged_data: (scan.damage.iter().filter(|b| !b.is_index).count() - damaged.len()) as u64,
        damaged_indexes: scan.damage.iter().filter(|b| b.is_index).count() as u64,
        lost_items: Vec::new(),
        unnamed_bytes: scan.parts.unnamed_bytes(replay.model.state.blobs.values()),
        clocks_redefined: scan.shared.redefined(),
        differs: Vec::new(),
        made_by_older: Vec::new(),
        conflicts: replay
            .unsettled
            .iter()
            .filter_map(|u| {
                Some(Conflict {
                    call: call_at(u.entry, scan.entries.get(u.entry)?),
                    why: u.why.clone(),
                })
            })
            .collect(),
        undecided,
        compacts: scan
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.entry.call, CallOwned::Compact(_)))
            .map(|(i, e)| call_at(i, e))
            .collect(),
    };
    let mut differs = differs(&replay, in_file.as_ref(), opened.as_ref());
    if !differs.is_empty() {
        let older = replay::replay(scan, start, resolver, Undos::AsOlderBuilds);
        (check.made_by_older, differs) = split_older(differs, &self::differs(&older, in_file.as_ref(), opened.as_ref()));
    }
    // what an open lacks for want of another project is not lost, and what the state holds of entries the file lost
    // is no fault of the state
    let refused: BTreeSet<u64> = check.conflicts.iter().map(|c| c.call.entry).collect();
    let short_alike = |l: &Lacks| l.in_file == 0 && l.known() && l.among.iter().all(|c| refused.contains(&c.entry));
    let others: Vec<ProjectId> = replay.model.base().into_iter().chain(replay.model.state.references.keys().copied()).collect();
    let from_others = !others.is_empty()
        && check.unlisted == 0
        && (if not_found.is_empty() {
            !check.lacks.is_empty() && check.lacks.iter().all(short_alike)
        } else {
            check.lacks.iter().all(|l| l.in_file == 0)
        });
    let gone = |u: &Undecided| matches!(u, Undecided::Damage { .. } | Undecided::Unread { .. } | Undecided::EntriesGone { .. });
    if from_others && (!check.lacks.is_empty() || !differs.is_empty()) {
        check.lacks.clear();
        let projects = if not_found.is_empty() {
            others
        } else {
            not_found.into_iter().collect()
        };
        check.undecided.push(Undecided::OtherProjects { projects });
    } else if check.lacks.is_empty() && !differs.is_empty() && !check.conflicts.is_empty() {
        check.undecided.push(Undecided::Conflicts { objects: differs.len() as u64 });
    } else if !(check.lacks.is_empty() && check.undecided.iter().any(gone)) {
        check.differs = differs;
    }
    Ok(check)
}

/// The slots of `raw` that read, by key.
fn decoded(raw: &BTreeMap<Vec<u8>, Vec<u8>>) -> BTreeMap<SlotKey, SlotOwned> {
    raw.iter()
        .filter_map(|(k, v)| Some((SlotKey::from_ww_bytes(k).ok()?, SlotOwned::from_ww_bytes_owned(v).ok()?)))
        .collect()
}

/// How many objects of each kind `made` holds, the state in the file and the one an open reads.
fn objects(made: &ProjectModel, in_file: Option<&BTreeMap<SlotKey, SlotOwned>>, opened: Option<&ProjectModel>) -> Vec<Objects> {
    let count = |keys: &mut dyn Iterator<Item = SlotKey>| -> BTreeMap<ObjectKind, u64> {
        let mut n = BTreeMap::new();
        // a path has a slot for each of its versions
        let mut paths = BTreeSet::new();
        let first = |k: &SlotKey| !matches!(k, SlotKey::PathVersion(v) if !paths.insert(v.path));
        keys.filter(first).filter_map(|k| ObjectKind::of(&k)).for_each(|k| *n.entry(k).or_insert(0) += 1);
        n
    };
    let of_model = |m: &ProjectModel| count(&mut m.slots().into_iter().map(|(k, _)| k));
    let (made, file, open) = (of_model(made), in_file.map(|s| count(&mut s.keys().copied())), opened.map(of_model));
    let of = |n: &BTreeMap<ObjectKind, u64>, k: &ObjectKind| n.get(k).copied().unwrap_or(0);
    let kinds: BTreeSet<ObjectKind> = made.keys().chain(file.iter().chain(&open).flat_map(|n| n.keys())).copied().collect();
    kinds
        .into_iter()
        .map(|kind| Objects {
            kind,
            made: of(&made, &kind),
            in_file: file.as_ref().map(|n| of(n, &kind)),
            when_opened: open.as_ref().map(|n| of(n, &kind)),
        })
        .collect()
}

/// How many entries of `track` a state counts, from its slots.
fn counted(slots: &BTreeMap<SlotKey, SlotOwned>, track: EntryTrack) -> u64 {
    let key = match track {
        EntryTrack::Facts(run) => SlotKey::Next(run),
        EntryTrack::Project => SlotKey::Head,
    };
    match slots.get(&key) {
        Some(SlotOwned::Head(h)) => h.next,
        Some(SlotOwned::Next(n)) => n.next,
        _ => 0,
    }
}

/// How many entries of `track` `model` took.
pub(crate) fn taken(model: &ProjectModel, track: EntryTrack) -> u64 {
    match model.next_ref(track) {
        eventfull_core::EntryRef::Fact(f) => f.ordinal,
        eventfull_core::EntryRef::Project(p) => p.ordinal,
    }
}

fn lacks(
    scan: &scan::Scan,
    replay: &replay::Replay,
    in_file: Option<&BTreeMap<SlotKey, SlotOwned>>,
    opened: Option<&ProjectModel>,
) -> Vec<Lacks> {
    let mut lacks = Vec::new();
    for track in replay.of_track.keys() {
        let all = taken(&replay.model, *track);
        let in_file = in_file.map_or(0, |s| all.saturating_sub(counted(s, *track)));
        let when_opened = opened.map_or(0, |m| all.saturating_sub(taken(m, *track)));
        if in_file.max(when_opened) == 0 {
            continue;
        }
        let among = replay.lacking(*track, in_file.max(when_opened));
        lacks.push(Lacks {
            run: match track {
                EntryTrack::Facts(run) => Some(*run),
                EntryTrack::Project => None,
            },
            in_file,
            when_opened,
            among: among.into_iter().filter_map(|i| Some(call_at(i, scan.entries.get(i)?))).collect(),
        });
    }
    lacks.sort_by_key(|l| l.among.first().map(|c| c.entry));
    lacks
}

/// The first piece whose slots, at its start, count fewer entries than the pieces before it hold.
fn since_piece(scan: &scan::Scan) -> Option<usize> {
    if !scan.from_first {
        return None;
    }
    let mut held: BTreeMap<EntryTrack, u64> = BTreeMap::new();
    let mut from = 0;
    for (i, (before, counts)) in scan.starts.iter().enumerate() {
        for e in scan.entries.get(from..*before).unwrap_or_default() {
            *held.entry(e.entry.call.track()).or_insert(0) += 1;
        }
        from = *before;
        let short = |(track, n): (&EntryTrack, &u64)| counts.get(track).copied().unwrap_or(0) < *n;
        // no head slot: a writer before slots
        if counts.contains_key(&EntryTrack::Project) && held.iter().any(short) {
            return Some(i + 1);
        }
    }
    None
}

fn call_at(i: usize, found: &scan::Found) -> CallAt {
    CallAt::new(i, found.piece, &found.entry)
}

impl CallAt {
    /// The call of `entry`, number `i` among the entries held, in piece `piece` of those held.
    pub(crate) fn new(i: usize, piece: usize, entry: &EntryOwned) -> Self {
        Self {
            entry: i as u64,
            piece,
            place: entry.place,
            wall: entry.wall,
            call: replay::variant(&entry.call),
            run: entry.call.run().or_else(|| match entry.call.track() {
                EntryTrack::Facts(run) => Some(run),
                EntryTrack::Project => None,
            }),
        }
    }
}

/// `differs` parted into the objects that are as older builds make them and the others; `from_older` are those not as
/// older builds make them.
fn split_older(differs: Vec<Differs>, from_older: &[Differs]) -> (Vec<Differs>, Vec<Differs>) {
    let from_older: BTreeMap<SlotKey, &Differs> = from_older.iter().map(|d| (d.object, d)).collect();
    differs.into_iter().partition(|d| {
        let unlike_both = |o: &Differs| (d.in_file && o.in_file) || (d.when_opened && o.when_opened);
        !from_older.get(&d.object).is_some_and(|o| unlike_both(o))
    })
}

/// The objects of the state in the file and of the one an open reads that are not as `replay` makes them.
fn differs(replay: &replay::Replay, in_file: Option<&BTreeMap<SlotKey, SlotOwned>>, opened: Option<&ProjectModel>) -> Vec<Differs> {
    // places are counted anew where a writer's model lacked calls: they say nothing of the state then
    let normal = |slots: BTreeMap<SlotKey, SlotOwned>| -> BTreeMap<SlotKey, SlotOwned> {
        if replay.places_again {
            slots.into_iter().map(|(k, v)| (k, without_places(v))).collect()
        } else {
            slots
        }
    };
    let mut made = normal(replay.model.slots().into_iter().collect());
    made.retain(|_, v| !is_empty(v));
    let unlike = |state: BTreeMap<SlotKey, SlotOwned>| -> BTreeSet<SlotKey> {
        let mut state = normal(state);
        state.retain(|_, v| !is_empty(v));
        made.keys().chain(state.keys()).filter(|k| made.get(k) != state.get(k)).copied().collect()
    };
    let file = in_file.cloned().map(unlike).unwrap_or_default();
    let open = opened.map(|m| unlike(m.slots().into_iter().collect())).unwrap_or_default();
    file.union(&open)
        .map(|k| Differs {
            object: *k,
            in_file: file.contains(k),
            when_opened: open.contains(k),
        })
        .collect()
}

/// Whether `slot` says what no slot says as well: a project written before a mirror was made may hold none for them.
fn is_empty(slot: &SlotOwned) -> bool {
    matches!(slot, SlotOwned::Mirrors(m) if m.mirrors.is_empty())
}

/// `slot` with every place among the project's entries 0.
fn without_places(mut slot: SlotOwned) -> SlotOwned {
    let clear = |m: &mut EntryMark| m.place = 0;
    match &mut slot {
        SlotOwned::Head(h) => h.applied = 0,
        SlotOwned::Run(r) => {
            (r.began, r.opened) = (0, 0);
            r.last_closed = r.last_closed.map(|_| 0);
        }
        SlotOwned::Put(p) => clear(&mut p.by),
        SlotOwned::Withheld(w) => clear(&mut w.put.by),
        SlotOwned::Cut(c) => clear(&mut c.by),
        SlotOwned::Item(i) => {
            i.made.iter_mut().chain(&mut i.gone_by).for_each(clear);
            i.versions.iter_mut().for_each(|v| clear(&mut v.by));
        }
        SlotOwned::Pin(p) => clear(&mut p.by),
        SlotOwned::PathVersion(v) => clear(&mut v.by),
        SlotOwned::Reference(r) => r.first = r.first.map(|_| 0),
        _ => {}
    }
    slot
}
