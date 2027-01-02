//! Compact (CORE-134): the project file written again without the blocks of its removed runs.
//!
//! A compact removes every hidden run whose bytes are still there, but those a version of a path names (CORE-236), or the
//! runs an app names ([super::runs_to_remove]), hidden by entries of the same copy where they are not hidden yet.
//! The file's blocks are copied in file order into a new chain at a hidden name beside it
//! ([compact_part](crate::layout::compact_part)), its pieces joined ([super::old_cuts]). Left out are the data
//! blocks of the removed runs' tracks, their track definitions, their clocks with the maps between them, and their own
//! typed items (describe, hints, lineage-off). Their facts tracks stay, with the whole project track: the model reads the same. Track and clock
//! numbers stay as they were: a chain never gives a number twice. Attachments nothing needs ([super::attachments]) are left out too, and
//! named in a [DropBlobs](eventfull_core::Call::DropBlobs) entry after the compact's; those kept keep their item numbers.
//! The heads track ([crate::head]) stays whole, its
//! item numbers being positional. Of the puts of a slot of the project's state ([super::state]) each piece keeps the
//! newest (CORE-212).
//!
//! Before the copy the writer makes a cut in the old file. Only that writer holds the summary trees of the runs closed since its
//! last cut, and a cut places their last blocks. A writer resumed on the copy can't make them again as they were: the copy joins
//! pieces, so a run in two of them would get a second tree over the first. A copy that fails leaves the old file with that cut.
//! A disk too full for the cut fails the compact, and a new writer goes on in the old file ([ProjectInner::go_on_after_cut]).
//!
//! A copy of the project to another place ([ProjectInner::copy_to]) makes the same cut, but only where the newest piece holds
//! chunks written since its last end, and no run is being written: a file copied twice is cut once, and a full disk under a copy
//! never stops a recording. Beside one, the piece is ended in a copy of the whole file ([copy_without]).
//!
//! The copy ends with the entries that hide runs and the [Compact](eventfull_core::Call::Compact) entry, is closed and synced, and is renamed over
//! the project file: that rename is the commit. A kill before it leaves the old file whole and a part file the next
//! open removes; a kill after it leaves the new file whole, and the next open removes the removed runs' stream files
//! still there. The old file is never written the entry.
//!
//! A memory project spilled to a file ([super::spill]) is compacted there as one of a file is. Its pieces get other seqs
//! and other bytes, so the copy becomes a new set of pieces ([MemTapes](crate::sink::MemTapes)): a reader opened before
//! holds the old set, whose file stays open, and never looks for a piece of it in the new one.
//!
//! Between the rename and the new writer's lock, another process may open the new file to write and take its lock
//! first: the compact is committed then, and the project is left closed in this process with the lock's error.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    Actor, BlobRef, CallOwned, CompactOwned, DropBlobsOwned, EntryOwned, EntryRef, EntryTrack, KeptClock, OpenedOwned, ProjectId,
    ProjectModel, RunId, RunOnly, TrackId,
};
use shrink_wrap::prelude::*;
use ww_tape::{
    Block, BlockKind, BlockWriter, ChainOptions, CutPolicy, Definitions, DescribeOwned, FileBlocks, FileError, ItemHash, KeyedItem,
    NearPolicy, OwnerId, PieceChain, PieceTapes, RecordTrack, Recovery, Slot,
};
use ww_tape_fs::FilePieces;
use ww_tape_mux::TapeMux;

use super::attachments::NamedParts;
use super::hook::HookVerdict;
use super::old_cuts::{self, OldCuts, PiecePolicy};
use super::runs_to_remove::{ToRemove, Which};
use super::spill::WholeFile;
use super::{EntryTracks, Home, ProjectInner, ProjectOptions, RunHole, chain_options, entry_block, torn_piece};
use crate::check::{Check, LostItemsRule, StateRefused, Undecided, UnsureState, check_open};
use crate::describe::{ItemOf, is_entry_key, item_of, track_def_id};
use crate::error::{Refused, StoreError, io};
use crate::files::{FileSystem, StoreFiles};
use crate::gaps::{Gaps, Structure};
use crate::paths::of_writer::STORE_ACTOR;
use crate::read::Damage;
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, PieceFile};
use crate::spill_file::SpillFile;
use crate::stream_place::StreamPlace;

/// Why a compact is refused when the host's hook adjusts it: it removes every run it may or none.
pub const COMPACT_ADJUSTED: &str = "a compact is made as asked or vetoed, never adjusted";

/// Bytes of a block rebuilt without some of its records, at most: a block's own limit.
const BLOCK_BYTES_MAX: usize = ww_tape::MAX_BLOCK_LEN;

/// Bytes of a record's head, and of a clock a block names, at most.
const RECORD_AROUND_BYTES: usize = 64;

/// Bytes of a block's head and end, at most.
const BLOCK_AROUND_BYTES: usize = 1 << 10;

/// What a compact of the project file did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileCompacted {
    /// The runs whose bytes it removed.
    pub runs: Vec<RunId>,
    /// The hidden runs it left.
    pub kept: Vec<RunId>,
    /// The attachments it removed.
    pub attachments: Vec<BlobRef>,
    /// Whether the file was written anew: also for parts of attachments no entry names alone.
    pub rewritten: bool,
    /// The project file's length before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// The damaged indexes of the file before that the new one has whole.
    pub repaired: Vec<Damage>,
    /// Why the project's state is not known to be whole.
    pub unsure: Vec<Undecided>,
}

/// What a compact is to do.
pub(super) enum Asked {
    /// Nothing: no run, no attachment and no part of one goes, and every index reads. The hidden runs `kept` stay.
    Nothing {
        kept: Vec<RunId>,
    },
    Go(Going),
}

/// What a compact removes.
pub(super) struct Going {
    pub to: ToRemove,
    pub attachments: Vec<BlobRef>,
    /// The file's pieces and its indexes that don't read, which the copy has whole
    pub structure: Structure,
    /// The calls it makes, each with who makes it
    pub calls: Vec<(CallOwned, Actor)>,
}

/// Remove a compact's part file beside `project` that a kill left; nothing when there is none.
pub(crate) fn remove_part(project: &Path) -> Result<(), StoreError> {
    let part = crate::layout::compact_part(project);
    match std::fs::remove_file(&part) {
        Ok(()) => sync_parent(project),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io("removing a compact's part file", &part)(e)),
    }
}

/// The length of the file at `path`.
fn file_len(path: &Path) -> Result<u64, StoreError> {
    Ok(std::fs::metadata(path).map_err(io("looking at the project file", path))?.len())
}

/// Sync the folder holding `path`, so a rename or removal in it lasts.
fn sync_parent(path: &Path) -> Result<(), StoreError> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => sync_folder(dir),
        _ => sync_folder(Path::new(".")),
    }
}

/// Remove the file at `path` in folder `dir`, for good. False when it is not there.
pub(crate) fn remove_from(dir: &Path, path: &Path) -> Result<bool, StoreError> {
    match std::fs::remove_file(path) {
        Ok(()) => sync_folder(dir).map(|()| true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io("removing a piece's file", path)(e)),
    }
}

/// Sync folder `dir`, so a rename or removal in it lasts.
#[cfg_attr(
    not(unix),
    expect(clippy::unnecessary_wraps, reason = "a folder is synced, and can fail, on unix only")
)]
pub(crate) fn sync_folder(dir: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    std::fs::File::open(dir).and_then(|d| d.sync_all()).map_err(io("syncing a project's folder", dir))?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Refused, unless `rule` lets them go, when a run of `runs`, which a compact of the project at `path` would remove, logged
/// items that no read shows.
fn keeps_lost_items(path: &Path, found: &Check, runs: &[RunId], rule: LostItemsRule) -> Result<(), StoreError> {
    let lost_items: Vec<_> = found.lost_items.iter().filter(|l| runs.contains(&l.run)).cloned().collect();
    if lost_items.is_empty() || rule == LostItemsRule::Drop {
        return Ok(());
    }
    Err(StoreError::State(Box::new(StateRefused {
        what: "a compact",
        path: path.to_path_buf(),
        lacks: Vec::new(),
        differs: Vec::new(),
        undecided: Vec::new(),
        lost_items,
    })))
}

/// End the piece `mux` writes of the project file at `path`, so that a copy finds the last summary blocks of the runs closed
/// since the last cut: only this writer holds them. The piece it goes on in repeats what is before it, and is not copied.
fn end_for_copy(mux: &TapeMux<RunTapes>, path: &Path) -> Result<Source, StoreError> {
    let newest = mux.watch().get().piece;
    // told before the cut: the piece after it is never one an opening starts from
    let is_tail = old_cuts::starts_at_newest(&FileSystem::shared(), path)?;
    mux.cut().map_err(StoreError::Mux)?;
    Ok(Source { newest, is_tail, after: mux.watch().get().piece })
}

/// A compact that found nothing to remove from a file of `bytes` bytes, the hidden runs `kept` left as they are.
fn as_it_was(kept: Vec<RunId>, bytes: u64) -> FileCompacted {
    FileCompacted {
        runs: Vec::new(),
        kept,
        attachments: Vec::new(),
        rewritten: false,
        bytes_before: bytes,
        bytes_after: bytes,
        repaired: Vec::new(),
        unsure: Vec::new(),
    }
}

/// Whether the project's writer takes calls: no write of it failed.
fn mux_goes_on(writer: Option<&TapeMux<RunTapes>>) -> bool {
    writer.is_some_and(|mux| mux.flush().is_ok())
}

/// What a writer of the project file at `path` writes to, and how.
fn in_file(path: &Path, options: &ProjectOptions) -> (RunTapes, ChainOptions) {
    (RunTapes::file(path, options.marks), options.chain(PieceTapes::One))
}

/// The writer of `tapes`, which lie in the file at `path`, of project `project`, that no other writes: it goes on after the last
/// whole block and holds the definitions that the trees of the last piece need.
fn writer_of(
    (tapes, chain): (RunTapes, ChainOptions),
    path: &Path,
    project: ProjectId,
    options: &ProjectOptions,
) -> Result<TapeMux<RunTapes>, StoreError> {
    let (mux, resumed) = TapeMux::resume(tapes, project.to_tape(), 0, chain, options.mux).map_err(StoreError::Mux)?;
    torn_piece::hold_definitions(&mux, &resumed, None, &*newest_of(&FileSystem::shared(), path)?);
    Ok(mux)
}

/// The file at `path` of `files`, opened to read.
fn newest_of(files: &Arc<dyn StoreFiles>, path: &Path) -> Result<Arc<PieceFile>, StoreError> {
    OpenFiles::over(Arc::clone(files), NonZeroUsize::MIN).get(path)
}

impl ProjectInner {
    /// Compact the project file, see the [module docs](self). `check` is asked, with the runs to remove and the
    /// writer held (no call or run can start meanwhile), whether they may go and what the project keeps of their clocks; its
    /// refusal writes nothing, and neither does that of a state that lacks calls ([Self::state_whole]) or, as `lost` says,
    /// of runs to remove with logged items no read shows. With no run, no
    /// attachment and no parts of a put that ended early to remove, nothing is written either, nor where `which` names none.
    pub(crate) fn compact(
        &self,
        which: &Which,
        (unsure, lost): (UnsureState, LostItemsRule),
        check: impl FnOnce(&[RunId]) -> Result<Vec<KeptClock>, StoreError>,
    ) -> Result<FileCompacted, StoreError> {
        let file = self.whole_file("a compact")?;
        let path = file.path.as_path();
        let Some(tracks) = self.tracks else {
            return Err(StoreError::Refused(Refused::ReadOnly));
        };
        self.hold_history()?;
        // one that waits for room goes on first
        drop(self.mux()?);
        let mut writer = self.mux.writing("no panic holds the project's writer");
        let Some(mux) = writer.as_ref() else {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        let Going { to: ToRemove { runs, kept, .. }, attachments, structure, calls } = match self.going(path, which, check)? {
            Asked::Nothing { kept } => return Ok(as_it_was(kept, file_len(path)?)),
            Asked::Go(going) => going,
        };
        let (mut model, opened) = self.compact_asked(&calls)?;
        let calls = self.placed(mux, tracks, !opened, calls)?;
        mux.flush().and_then(|()| mux.sync()).map_err(StoreError::Mux)?;
        let unsure = self.lets_go(path, &runs, (unsure, lost))?;
        if let Some(spilled) = &file.spilled {
            // its readers read on in it once the copy has its name
            spilled.hold_open(&self.open_files())?;
        }
        let (entries, made) = self.compact_entries(&mut model, tracks, calls)?;
        let source = self.end_to_copy(&mut writer, path)?;
        let copied = self.write_copy(path, (&source, &structure), Removed::new(&runs).attachments_but(&model.state.blobs), &entries)?;
        self.compact_committed(model, (source.newest, copied.tail));
        // the old writer writes only into the file no name reaches now
        drop(writer.take());
        *writer = Some(self.go_on_in_copy(&file, tracks, &made)?);
        Ok(FileCompacted {
            runs,
            kept,
            attachments,
            rewritten: true,
            bytes_before: copied.source_bytes,
            bytes_after: file_len(path)?,
            repaired: structure.indexes,
            unsure,
        })
    }

    /// What a compact of the project file at `path` removes of the runs `which` tells, and the calls it makes; `check` as [Self::compact] says. Refused as
    /// it is but for what a read of the whole file tells.
    pub(super) fn going(
        &self,
        path: &Path,
        which: &Which,
        check: impl FnOnce(&[RunId]) -> Result<Vec<KeptClock>, StoreError>,
    ) -> Result<Asked, StoreError> {
        let to = self.with_model(|m| which.in_model(m))?;
        if which.is_nothing() {
            return Ok(Asked::Nothing { kept: to.kept });
        }
        let attachments = self.attachments_unneeded();
        let structure = super::structure_of(&FileSystem::shared(), path)?;
        if to.runs.is_empty() && attachments.is_empty() && structure.indexes.is_empty() && self.unnamed_blob_bytes()? == 0 {
            return Ok(Asked::Nothing { kept: to.kept });
        }
        self.no_slot_left_out("a compact")?;
        let clocks = check(&to.runs)?;
        let forgets = self.with_model(|m| m.kept_unneeded(&[]));
        let actor = self.options.actor;
        // no person hides them, so no undo of one steps on it
        let hide = to.hide.iter().map(|run| (CallOwned::DeleteRun(RunOnly { run: *run }), STORE_ACTOR));
        let compact = (!to.runs.is_empty()).then(|| CallOwned::Compact(CompactOwned { runs: to.runs.clone(), clocks, forgets }));
        let hashes: Vec<_> = attachments.iter().map(|b| b.hash).collect();
        let drop_blobs = (!hashes.is_empty()).then_some(CallOwned::DropBlobs(DropBlobsOwned { hashes }));
        let calls = hide.chain(compact.into_iter().chain(drop_blobs).map(|call| (call, actor))).collect();
        Ok(Asked::Go(Going { to, attachments, structure, calls }))
    }

    /// The writer of the copy at `path`, its slots with it: the copy ends with the entries `made`, which no slot took yet.
    fn go_on_in_copy(&self, file: &WholeFile<'_>, tracks: EntryTracks, made: &[EntryRef]) -> Result<TapeMux<RunTapes>, StoreError> {
        let mux = self.resume_compacted(file, tracks)?;
        self.held_items().mux_renewed();
        let w = &mut *self.lock();
        if let Some(slots) = w.slots.as_mut() {
            slots.moved(&mux, &w.model, made)?;
        }
        Ok(mux)
    }

    /// Refused when the state is not whole ([Self::state_whole]), or when a run of `runs`, which a compact would remove, has
    /// logged items no read shows and `lost` keeps them; else why the state can't be told whole, if so.
    fn lets_go(&self, path: &Path, runs: &[RunId], (unsure, lost): (UnsureState, LostItemsRule)) -> Result<Vec<Undecided>, StoreError> {
        let state = self.state_whole("a compact", path, unsure)?;
        keeps_lost_items(path, &state, runs, lost)?;
        Ok(state.undecided)
    }

    /// Refused as `what` when the state this open holds, or the one in the project file at `path`, lacks calls the file
    /// holds, and with [UnsureState::Refuse] when that can't be told; else what the check found. The caller holds the
    /// project's writer, flushed.
    fn state_whole(&self, what: &'static str, path: &Path, unsure: UnsureState) -> Result<Check, StoreError> {
        let state = self.with_model(ProjectModel::clone);
        let check = check_open(path, state, self.resolver.as_deref())?;
        // a damaged index alone takes nothing from the state
        let refused = check.is_state_poorer() || (!check.undecided.is_empty() && unsure == UnsureState::Refuse);
        if !refused {
            return Ok(check);
        }
        Err(StoreError::State(Box::new(StateRefused {
            what,
            path: path.to_path_buf(),
            lacks: check.lacks,
            differs: check.differs,
            undecided: check.undecided,
            lost_items: Vec::new(),
        })))
    }

    /// [Self::state_whole] of a project file open to write, its writer flushed and held meanwhile.
    pub(crate) fn state_checked(&self, what: &'static str, unsure: UnsureState) -> Result<Vec<Undecided>, StoreError> {
        let path = self.one_file(what)?;
        let writer = self.mux.writing("no panic holds the project's writer");
        let Some(mux) = writer.as_ref() else {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        mux.flush().map_err(StoreError::Mux)?;
        Ok(self.state_whole(what, path, unsure)?.undecided)
    }

    /// Write the copy of project file `path` without what `removed` names, ended by the blocks `entries`, and rename
    /// it over `path`: the compact's commit.
    fn write_copy(
        &self,
        path: &Path,
        (source, structure): (&Source, &Structure),
        removed: Removed,
        entries: &[Vec<u8>],
    ) -> Result<Copied, StoreError> {
        let part = crate::layout::compact_part(path);
        remove_part(path)?;
        let policy = PiecePolicy::of(&self.options);
        let files = FileSystem::shared();
        let cuts = OldCuts::read(&files, path, policy, Some(source));
        let copied = cuts.and_then(|cuts| copy(&files, (path, structure), &part, (self.id.to_tape(), policy, cuts), removed, entries));
        let copied = copied.inspect_err(|_| {
            // the part file is never the project: a failed copy leaves the old file as it was, and a part file this
            // removal leaves is removed by the next open
            drop(std::fs::remove_file(&part));
        })?;
        sync_parent(&part)?;
        std::fs::rename(&part, path).map_err(io("renaming a compact's copy over the project file", path))?;
        Ok(copied)
    }

    /// The writer of the compacted file that took the place of `file`, its entry tracks those of the old one, `tracks`.
    fn resume_compacted(&self, file: &WholeFile<'_>, tracks: EntryTracks) -> Result<TapeMux<RunTapes>, StoreError> {
        sync_parent(&file.path)?;
        let (tapes, options) = match &file.spilled {
            None => in_file(&file.path, &self.options),
            Some(old) => self.moved_to_copy(old, &file.path)?,
        };
        let (mux, _) = TapeMux::resume(tapes, self.id.to_tape(), 0, options, self.options.mux).map_err(StoreError::Mux)?;
        assert_eq!(
            EntryTracks::define(&mux, self.lock().wire)?,
            tracks,
            "a compact copies every definition under its number"
        );
        Ok(mux)
    }

    /// [end_for_copy] by `writer`, the project's, of the project file at `path`; where the cut fails [Self::go_on_after_cut].
    fn end_to_copy(&self, writer: &mut Option<TapeMux<RunTapes>>, path: &Path) -> Result<Source, StoreError> {
        let mux = writer.as_ref().ok_or(StoreError::Refused(Refused::ProjectClosed))?;
        end_for_copy(mux, path).inspect_err(|_| self.go_on_after_cut(writer))
    }

    /// [Self::cut], after which a project in one file with no run being written goes on where the cut failed, as on a full disk
    /// ([Self::go_on_after_cut]).
    pub(super) fn cut_and_go_on(&self) -> Result<(), StoreError> {
        // a run's writer can't outlive the project's, and is not to wait for this cut
        if self.has_open_writer() {
            return self.cut(|_| Ok(()));
        }
        drop(self.mux()?);
        let mut writer = self.mux.writing("no panic holds the project's writer");
        let mux = writer.as_ref().ok_or(StoreError::Refused(Refused::ProjectClosed))?;
        let cut = self.cut_by(mux, |_| Ok(()));
        if cut.is_err() {
            if let Some(slots) = self.lock().slots.as_mut() {
                // those put since the last entry may be lost with the writer
                slots.fall_behind();
            }
            self.go_on_after_cut(&mut writer);
        }
        cut
    }

    /// A cut by `writer`, the project's, failed, as on a full disk, and stopped it: a new one goes on in the file, which holds
    /// every entry. Where that needs room too, for the head of the next piece, a store spilled to its file goes on at the
    /// next call that finds the room ([Self::mux]); a project of a file stays closed until it is opened again, for another
    /// process may write the file meanwhile.
    ///
    /// The writer stays stopped while a run is written through it, after an entry it did not write, in a project in piece
    /// files and in one with a piece in memory.
    fn go_on_after_cut(&self, writer: &mut Option<TapeMux<RunTapes>>) {
        if mux_goes_on(writer.as_ref()) || self.has_open_writer() || self.lock().unwritten {
            return;
        }
        let is_spilled = match &self.home {
            Home::File(_) => false,
            Home::Pieces(_) => return,
            Home::Memory { .. } => match self.ring().map(|r| r.tapes.whole_file()) {
                Some(Ok(Some(_))) => true,
                _ => return,
            },
        };
        // the lock of a project of a file goes with it
        drop(writer.take());
        *writer = self.go_on_in_file().ok();
        let waits = is_spilled && writer.is_none();
        self.waits_for_room.store(waits, std::sync::atomic::Ordering::Release);
    }

    /// Give a project that waits for room ([Self::go_on_after_cut]) its new writer; nothing where another call did, or closed it.
    pub(super) fn go_on_with_room(&self) -> Result<(), StoreError> {
        let mut writer = self.mux.writing("no panic holds the project's writer");
        if writer.is_none() && self.waits_for_room.load(std::sync::atomic::Ordering::Acquire) {
            *writer = Some(self.go_on_in_file()?);
            self.waits_for_room.store(false, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }

    /// A new writer of the file the project lies in, whose last one stopped, by the same rules.
    fn go_on_in_file(&self) -> Result<TapeMux<RunTapes>, StoreError> {
        let tracks = self.tracks.ok_or(StoreError::Refused(Refused::ReadOnly))?;
        let refused = || StoreError::Refused(Refused::Layout { what: "a new writer in the project's file" });
        let (path, on) = match &self.home {
            Home::File(path) => (path.clone(), in_file(path, &self.options)),
            Home::Pieces(_) => return Err(refused()),
            Home::Memory { .. } => {
                let tapes = self.ring().map(|r| r.tapes.clone()).ok_or_else(refused)?;
                let path = tapes.file().ok_or_else(refused)?.path();
                (path, (RunTapes::Memory(tapes), super::spilled_chain_options(&self.options)))
            }
        };
        let mux = writer_of(on, &path, self.id, &self.options)?;
        if EntryTracks::define(&mux, self.lock().wire)? != tracks {
            return Err(StoreError::Refused(Refused::NotAProject));
        }
        self.held_items().mux_renewed();
        let w = &mut *self.lock();
        w.facts.clear();
        if let Some(slots) = w.slots.as_mut() {
            slots.moved(&mux, &w.model, &[])?;
        }
        Ok(mux)
    }

    /// The pieces of a memory project are those of the copy at `path` from now on, and no longer of `old`, which it was renamed
    /// over: what its writer writes to, and how.
    fn moved_to_copy(&self, old: &SpillFile, path: &Path) -> Result<(RunTapes, ChainOptions), StoreError> {
        let copy = SpillFile::adopt(path, &self.open_files(), self.marks())?;
        let mut ring = self.ring().expect("only a memory project spills");
        let tapes = ring.tapes.compacted(copy);
        ring.compacted(tapes.clone())?;
        drop(ring);
        // no name reaches it: its readers hold it open
        old.release()
            .map_err(crate::spill_file::write_err("closing the file a project was compacted from"))?;
        Ok((RunTapes::Memory(tapes), super::spilled_chain_options(&self.options)))
    }

    /// The model a compact making `calls` starts from, and whether the open's entry is written, once the host's hook let each
    /// through, in the state the ones before it leave. It isn't asked of attachments let go.
    pub(super) fn compact_asked(&self, calls: &[(CallOwned, Actor)]) -> Result<(ProjectModel, bool), StoreError> {
        let w = self.lock();
        if w.unwritten {
            return Err(StoreError::Refused(Refused::EntryUnwritten));
        }
        let mut asked = w.model.clone();
        for (call, actor) in calls {
            if !matches!(call, CallOwned::DropBlobs(_)) {
                self.hooked(call, *actor, &asked)?;
            }
            asked.apply(self.options.wall_now(), *actor, call).map_err(StoreError::Project)?;
        }
        Ok((w.model.clone(), w.opened))
    }

    /// The compact is committed, its copy renamed over the project file: the file holds its entry, and so does the
    /// model from here on, whatever fails after. `newest` was its newest piece, and `tail` is where an opening starts now.
    fn compact_committed(&self, model: ProjectModel, (newest, tail): (u64, Option<u64>)) {
        let mut w = self.lock();
        w.model = model;
        w.tail = w.tail.after_copy(newest, tail);
        (w.opened, w.wrote) = (true, true);
        // the new writer defines a run's facts track again at its next entry, under the same number
        w.facts.clear();
        // noted before anyone sees the model
        self.note_touched(eventfull_core::Touched::all());
        drop(w);
        self.compacts.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// `calls`, after the open's [Opened](eventfull_core::Call::Opened) call when it is to be made (`opened`).
    pub(super) fn with_opened(&self, opened: bool, mut calls: Vec<(CallOwned, Actor)>) -> Vec<(CallOwned, Actor)> {
        if opened {
            let (machine, version) = (self.options.machine.clone(), eventfull_core::crate_version().make_owned());
            calls.insert(0, (CallOwned::Opened(OpenedOwned { machine, version }), self.options.actor));
        }
        calls
    }

    /// The entries of a compact making `calls`, each with the number of the track it goes on: the open's
    /// [Opened](eventfull_core::Call::Opened) entry first when it is not written yet. A closed run's facts track is defined in
    /// the file, so asking `mux` for its number writes nothing.
    fn placed(
        &self,
        mux: &TapeMux<RunTapes>,
        tracks: EntryTracks,
        opened: bool,
        calls: Vec<(CallOwned, Actor)>,
    ) -> Result<Vec<Placed>, StoreError> {
        let placed = self.with_opened(opened, calls).into_iter().map(|(call, actor)| {
            let track = match call.track() {
                EntryTrack::Project => tracks.project,
                EntryTrack::Facts(run) => mux.define_track(super::facts_track(tracks.clock, run)).map_err(StoreError::Mux)?,
            };
            Ok(Placed { call, actor, track })
        });
        placed.collect()
    }

    /// The entry blocks a compact making the calls `made_by` ends its copy with, applied to `model`, with the entries'
    /// names.
    pub(super) fn compact_entries(
        &self,
        model: &mut ProjectModel,
        tracks: EntryTracks,
        made_by: Vec<Placed>,
    ) -> Result<(Vec<Vec<u8>>, Vec<EntryRef>), StoreError> {
        let (mut blocks, mut made) = (Vec::new(), Vec::new());
        for Placed { call, actor, track } in made_by {
            let wall = self.options.wall_now();
            let place = Some(model.next_place());
            let (at, inverse) = model.apply(wall, actor, &call).map_err(StoreError::Project)?;
            let entry = EntryOwned {
                wall,
                actor,
                open: self.open,
                call,
                inverse,
                place,
                clocks: Vec::new(),
            };
            blocks.push(entry_block(tracks.clock, track, &entry)?);
            made.push(at);
        }
        Ok((blocks, made))
    }
}

/// What a compact copies of the old project file: every piece but the one that the cut made for the copy started.
pub(super) struct Source {
    /// The seq of the newest piece before that cut
    pub newest: u64,
    /// Whether an opening started from it
    pub is_tail: bool,
    /// The seq of the piece the cut started, which only repeats what is before it
    pub after: u64,
}

/// What [copy] made.
struct Copied {
    /// The seq of the copy's newest piece where an opening starts from that, as from the old file's
    tail: Option<u64>,
    /// The bytes of the old file up to its last block copied or left out: without what a cut made for the copy ends the piece
    /// with, which the file did not hold before
    source_bytes: u64,
}

/// An entry a compact makes, and the track of the file it goes on.
pub(super) struct Placed {
    pub call: CallOwned,
    pub actor: Actor,
    pub track: ww_tape::TrackNum,
}

impl ProjectInner {
    /// Copy the project file to `to`, closed, with every block written so far, the writer held meanwhile
    /// ([Store::transfer](crate::Store::transfer)).
    pub(crate) fn copy_to(&self, to: &Path) -> Result<(), StoreError> {
        self.copy_without_to(to, &[])
    }

    /// Copy this project's file to a new file at `to` without the blocks of runs `left`, as [Self::copy_to] copies it:
    /// its writer flushed, synced and held meanwhile ([Store::copy_runs](crate::Store::copy_runs)).
    pub(crate) fn copy_without_to(&self, to: &Path, left: &[RunId]) -> Result<(), StoreError> {
        let Home::File(path) = &self.home else {
            return Err(StoreError::Refused(Refused::InMemory { what: "a transfer" }));
        };
        if self.tracks.is_none() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        let mut writer = self.mux.writing("no panic holds the project's writer");
        let Some(mux) = writer.as_ref() else {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        mux.flush().map_err(StoreError::Mux)?;
        mux.sync().map_err(StoreError::Mux)?;
        let files = FileSystem::shared();
        // a cut that fails stops the writer, which a run being written can't outlive: a copy never risks a recording.
        // Without a cut the end is left to the copy, whose place may have the room
        if !self.has_open_writer()
            && torn_piece::lacks_end(&*newest_of(&files, path)?)?
            && let Ok(source) = self.end_to_copy(&mut writer, path)
        {
            // the newest piece only repeats what is before it: the close gathers again what an opening needs
            self.lock().wrote = true;
            return copy_ended((&files, path), to, (self.id, &self.options), left, Some(&source));
        }
        copy_without(&files, path, to, (self.id, &self.options), left)
    }

    /// Ask the host's hook of `call`, made by `actor`, against the state of `model`: a veto, or an adjust that changes the call
    /// ([COMPACT_ADJUSTED]), refuses it.
    fn hooked(&self, call: &CallOwned, actor: Actor, model: &ProjectModel) -> Result<(), StoreError> {
        let hook = self.hook.held("no panic holds the project's hook").clone();
        match hook.map_or(HookVerdict::Accept, |h| h.check(call, actor, &model.state)) {
            HookVerdict::Accept => Ok(()),
            HookVerdict::Adjust(c) if *c == *call => Ok(()),
            HookVerdict::Adjust(_) => Err(StoreError::Refused(Refused::Vetoed { why: COMPACT_ADJUSTED })),
            HookVerdict::Veto(why) => Err(StoreError::Refused(Refused::Vetoed { why })),
        }
    }

    /// Empty the model of a project open to read, whose file another process compacted: its follower reads the new
    /// file from its first block. What was read of the old file is let go ([Self::compacts] counts it).
    pub(crate) fn reset_followed(&self) {
        assert!(self.read_only, "only a project open to read follows a file another process compacts");
        let mut w = self.lock();
        self.path_watches.start_over(&w.model);
        w.model = ProjectModel::new(self.id);
        self.note_touched(eventfull_core::Touched::all());
        drop(w);
        self.compacts.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// How many compacts this open made: a reader of the project file opened before the last one reads a file no
    /// name reaches now.
    pub(crate) fn compacts(&self) -> u64 {
        self.compacts.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// What [remove_stream_files] removed and what it left.
#[derive(Debug, Default)]
pub(crate) struct StreamFilesGone {
    /// The bytes the files removed held
    pub bytes: u64,
    /// The files that failed to be removed, by run: the next open removes them
    pub left: Vec<RunHole>,
}

/// A stream file of a run, or its track's folder of piece files, and its length where it can be told.
struct StreamFile {
    run: RunId,
    place: StreamPlace,
    len: std::io::Result<u64>,
}

/// The stream files of `runs` in the project's folder `files`. A folder not there holds none; one that can't be listed is
/// the error.
fn stream_files(files: &Path, runs: &[RunId]) -> Result<Vec<StreamFile>, StoreError> {
    let runs: BTreeSet<RunId> = runs.iter().copied().collect();
    let entries = match std::fs::read_dir(files) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("listing a project's stream files", files)(e)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io("listing a project's stream files", files))?;
        let name = entry.file_name();
        let run = name
            .to_str()
            .and_then(|n| n.split_once('-'))
            .and_then(|(run, _)| crate::layout::parse_run_name(run));
        if let Some(run) = run.filter(|r| runs.contains(r)) {
            let (path, meta) = (entry.path(), entry.metadata());
            let is_folder = meta.as_ref().is_ok_and(std::fs::Metadata::is_dir);
            let (place, len) = if is_folder {
                let place = StreamPlace::Folder(path);
                let len = folder_len(&place);
                (place, len)
            } else {
                (StreamPlace::File(path), meta.map(|m| m.len()))
            };
            found.push(StreamFile { run, place, len });
        }
    }
    Ok(found)
}

/// The bytes of the piece files at `place`.
fn folder_len(place: &StreamPlace) -> std::io::Result<u64> {
    let files = place.files(&crate::files::FileSystem).map_err(std::io::Error::other)?;
    files.iter().try_fold(0, |sum: u64, f| Ok(sum.saturating_add(std::fs::metadata(f)?.len())))
}

/// The bytes the stream files of `runs` in the project's folder `files` hold; a file whose length can't be told is the error.
pub(super) fn stream_bytes(files: &Path, runs: &[RunId]) -> Result<u64, StoreError> {
    stream_files(files, runs)?.into_iter().try_fold(0, |sum: u64, f| {
        let len = f.len.map_err(io("looking at a stream file", f.place.path()))?;
        Ok(sum.saturating_add(len))
    })
}

/// Remove the stream files of `runs` from the project's folder `files`, each let go by `forget` first. A folder not
/// there holds none; one that can't be listed is the error.
pub(crate) fn remove_stream_files(files: &Path, runs: &[RunId], forget: impl Fn(&StreamPlace)) -> Result<StreamFilesGone, StoreError> {
    let mut gone = StreamFilesGone::default();
    let mut removed = false;
    for StreamFile { run, place, len } in stream_files(files, runs)? {
        forget(&place);
        match (place.remove_unsynced(), len) {
            (Ok(true), Ok(len)) => (gone.bytes, removed) = (gone.bytes.saturating_add(len), true),
            (Ok(true), Err(_)) => removed = true,
            (Ok(false), _) => {}
            (Err(why), _) => gone.left.push(RunHole { run, why }),
        }
    }
    if removed {
        sync_folder(files)?;
    }
    Ok(gone)
}

/// Copy the project file of `project` at `from` of `files`, its pieces as `options` say, into a new file at `to` without the
/// blocks of runs `left`: every entry kept, the facts of the runs left among them
/// ([Store::self_contain](crate::Store::self_contain)).
///
/// Where the newest piece lacks its end, as a killed writer, one elsewhere or one with an open run leaves it, its last summary blocks are made in
/// a copy of the whole file beside `to`, never in the file itself. A file that can't be written on there is copied as it is.
pub(crate) fn copy_without(
    files: &Arc<dyn StoreFiles>,
    from: &Path,
    to: &Path,
    (project, options): (ProjectId, &ProjectOptions),
    left: &[RunId],
) -> Result<(), StoreError> {
    if !torn_piece::lacks_end(&*newest_of(files, from)?)? {
        return copy_ended((files, from), to, (project, options), left, None);
    }
    let whole = crate::layout::compact_part(to);
    let made = files
        .fetch(from, &whole)
        .map_err(io("copying a project file to end its last piece", from))
        .and_then(|_| end_for_copy(&writer_of(in_file(&whole, options), &whole, project, options)?, &whole));
    let copied = if let Ok(source) = made {
        copy_ended((&FileSystem::shared(), &whole), to, (project, options), left, Some(&source))
    } else {
        // its room may be what the copy needs
        remove_part(to)?;
        copy_ended((files, from), to, (project, options), left, None)
    };
    let removed = remove_part(to);
    copied.and(removed)
}

/// [copy_without] of a file whose newest piece has its end, or as it is; but for the piece after those `source` tells when given.
fn copy_ended(
    (files, from): (&Arc<dyn StoreFiles>, &Path),
    to: &Path,
    (project, options): (ProjectId, &ProjectOptions),
    left: &[RunId],
    source: Option<&Source>,
) -> Result<(), StoreError> {
    let policy = PiecePolicy::of(options);
    let cuts = OldCuts::read(files, from, policy, source)?;
    copy(files, (from, &Structure::default()), to, (project.to_tape(), policy, cuts), Removed::new(left), &[])?;
    sync_parent(to)
}

/// Copy the project file at `from` of `files` into a new chain at `to` without the blocks of the runs `removed` names, then
/// `entries`; closed and synced. `owner` and `policy` are the project's, `cuts` the cuts of the file.
fn copy(
    files: &Arc<dyn StoreFiles>,
    (from, structure): (&Path, &Structure),
    to: &Path,
    (owner, policy, cuts): (OwnerId, PiecePolicy, OldCuts),
    mut removed: Removed,
    entries: &[Vec<u8>],
) -> Result<Copied, StoreError> {
    let file = files.reader(from).map_err(io("opening the project file to compact it", from))?;
    let mut blocks = FileBlocks::with_recovery(file, Recovery::Resync);
    // cut by the old cuts kept, never by the chain itself: the slots held back go into the piece first
    let never = CutPolicy { bytes: exact_units::Bytes::new(0), ..CutPolicy::default() };
    // no checkpoints: they shorten the scan after a crash, and the copy takes the file's place only once it is closed
    let index = ww_tape::IndexPolicy {
        bytes: exact_units::Bytes::new(0),
        interval: None,
        ..policy.index
    };
    let mut options = chain_options(PieceTapes::One, never, index);
    let mut copies = Copies::new(options.writer.near);
    options.writer.near = copies.of_head(cuts.has_copies(cuts.first()));
    let mut chain = PieceChain::create_on(FilePieces::file(to), owner, 0, &[], options)?;
    let mut defs = Definitions::new();
    let (mut heads, mut buf, mut tail) = (0_u64, Vec::new(), None);
    let mut slots = SlotPuts::default();
    // whether the next block is of the carry of an old piece joined with the one before
    let mut carried = false;
    // where the blocks of the old writer's own that end the file so far start
    let mut ends = None;
    let mut gaps = Gaps::default();
    while let Some(block) = blocks.next_block() {
        let block = match block {
            Ok(block) => block,
            Err(FileError::Io(e)) => return Err(io("reading the project file to compact it", from)(e)),
            Err(e) => {
                gaps.bad(e);
                continue;
            }
        };
        // the copy's writer makes its own indexes: where these alone are missing, no block to copy lay there
        if let Some(gap) = gaps.good(&block)
            && !structure.is_spare(0, &gap)?
        {
            return Err(StoreError::read(gap.why));
        }
        let mut is_own = false;
        match block.kind {
            BlockKind::PieceHead => {
                heads += 1;
                let seq = old_cuts::seq_of(&block);
                if cuts.is_past(seq) {
                    break;
                }
                let w = chain.writer()?;
                let piece = old_cuts::Piece {
                    bytes: w.data_bytes(),
                    carry: w.carried_bytes().saturating_add(w.carried_again_bytes()),
                    carried_again: w.carried_again_bytes(),
                    chunks: w.chunks(),
                    entries: old_cuts::Entries {
                        state: (w.state_entries() + slots.len()) as u64,
                        waiting: (w.pending_entries() + slots.len()) as u64,
                    },
                };
                let is_cut = heads > 1 && (piece.bytes > 0 || slots.len() > 0) && cuts.keeps(seq, &piece);
                carried = !is_cut && block.flags & ww_tape::FLAG_WITH_NEXT != 0;
                if is_cut {
                    slots.write(&mut chain, &mut defs)?;
                    copies.end(&mut chain, &mut defs)?;
                }
                // the piece's own definitions among those held, all where they can't be told
                let own = cuts.carried(seq, &defs)?.unwrap_or_else(|| defs.clone());
                if is_cut {
                    // by the policy without copies: a cut makes those due in the piece it ends, which the old one may not hold
                    chain.cut_now(&own)?;
                    chain.writer()?.set_near_policy(copies.of_head(cuts.has_copies(seq)));
                }
                copies.piece(own);
                tail = seq.filter(|seq| cuts.is_tail(*seq)).map(|_| chain.seq());
            }
            // the writer's own: a piece's index, close, tail and append head, a close's summary; parity is never written
            BlockKind::Index | BlockKind::Close | BlockKind::Tail | BlockKind::AppendHead | BlockKind::CloseSummary | BlockKind::Parity => {
                is_own = true;
            }
            BlockKind::Events
            | BlockKind::Series
            | BlockKind::Levels
            | BlockKind::Records
            | BlockKind::CodedRecords
            | BlockKind::KeyedPuts
            | BlockKind::Summary
            | BlockKind::TileSummary
            | BlockKind::Other(_) => {
                if let Some(kept) = removed.kept(&block, &mut buf)?
                    && !slots.held(&block, &defs, &kept, carried)?
                {
                    copies.relay(&mut chain, &mut defs, kept, carried)?;
                }
                carried = carried && block.flags & ww_tape::FLAG_WITH_NEXT != 0;
            }
        }
        ends = is_own.then(|| ends.unwrap_or(blocks.offset()));
    }
    if let Some(why) = gaps.end() {
        return Err(StoreError::read(why));
    }
    slots.write(&mut chain, &mut defs)?;
    for entry in entries {
        let mut entry = entry.clone();
        ww_tape::set_id(&mut entry, chain.writer()?.next_id()).map_err(StoreError::Block)?;
        chain.write_block(&defs, &entry)?;
    }
    copies.end(&mut chain, &mut defs)?;
    chain.close()?;
    Ok(Copied { tail, source_bytes: ends.unwrap_or(cuts.bytes()) })
}

/// Write the copied block `block` as the next of `chain`.
fn relay(chain: &mut PieceChain<FilePieces>, defs: &mut Definitions, mut block: Vec<u8>) -> Result<(), StoreError> {
    ww_tape::set_id(&mut block, chain.writer()?.next_id()).map_err(StoreError::Block)?;
    chain.relay_block(defs, &block)?;
    Ok(())
}

/// The keys a block puts (true) or deletes, in order.
type Puts = Vec<(Vec<u8>, bool)>;

/// The puts of the project's slots ([super::state]) a copy holds back until its next cut or its end: of each slot only
/// the newest is written there. A project's history puts each slot many times, and every open pays for each put in the
/// piece, while the state at a cut and at the end is all an open starts from.
#[derive(Default)]
struct SlotPuts {
    /// The blocks held in file order, each with the keys it puts (true) or deletes
    blocks: Vec<(Vec<u8>, Puts)>,
    /// Of each key put or deleted in them, the newest block's place in the list and whether it puts the key
    newest: BTreeMap<Vec<u8>, (usize, bool)>,
    /// The keys live in the copy as written so far
    live: BTreeSet<Vec<u8>>,
}

impl SlotPuts {
    /// The slots with a put held back.
    fn len(&self) -> usize {
        self.newest.len()
    }

    /// Hold `kept`, the bytes of `block` to copy, when it puts slots alone; false for any other block, which is to be written
    /// now. `carried`: the block is of what an old piece carried, puts of its writer's own that no group holds together.
    fn held(&mut self, block: &Block<'_>, defs: &Definitions, kept: &[u8], carried: bool) -> Result<bool, StoreError> {
        if block.kind != BlockKind::KeyedPuts {
            return Ok(false);
        }
        // blocks that belong together are copied as they are
        let bound = if carried {
            ww_tape::FLAG_GROUP
        } else {
            ww_tape::FLAG_WITH_NEXT | ww_tape::FLAG_GROUP
        };
        let mut alone = block.flags & bound == 0;
        let mut puts = Puts::new();
        for record in block.records() {
            let record = record.map_err(StoreError::Block)?;
            let slots = match record.track {
                RecordTrack::Data(track) => defs.track_identity(track).is_some_and(|(id, _)| id.get() == super::state::state_id().0),
                RecordTrack::Definitions => false,
            };
            match KeyedItem::read(record.item) {
                Ok(put) if slots => puts.push((put.key.to_vec(), put.value.is_some())),
                _ => alone = false,
            }
        }
        if !alone {
            // written now, so a put held back is older than it
            for (key, live) in puts {
                self.newest.remove(&key);
                self.written(key, live);
            }
            return Ok(false);
        }
        let at = self.blocks.len();
        self.blocks.push((kept.to_vec(), puts.clone()));
        self.newest.extend(puts.into_iter().map(|(k, live)| (k, (at, live))));
        Ok(true)
    }

    /// Slot `key` is put (`live`) or deleted in the copy.
    fn written(&mut self, key: Vec<u8>, live: bool) {
        if live {
            self.live.insert(key);
        } else {
            self.live.remove(&key);
        }
    }

    /// Write the blocks held that hold a slot's newest put into `chain`, in their order.
    fn write(&mut self, chain: &mut PieceChain<FilePieces>, defs: &mut Definitions) -> Result<(), StoreError> {
        for block in self.due() {
            relay(chain, defs, block)?;
        }
        Ok(())
    }

    /// The blocks held that [Self::write] writes, none held after. A slot deleted that the copy never put is left out. A block
    /// is written whole: with the newest put of one slot goes an older one of another, whose deletion is then due.
    fn due(&mut self) -> Vec<Vec<u8>> {
        let newest = std::mem::take(&mut self.newest);
        let mut due = Vec::new();
        for (at, (block, keys)) in std::mem::take(&mut self.blocks).into_iter().enumerate() {
            let is_due = |(k, _): &(Vec<u8>, bool)| newest.get(k).is_some_and(|&(by, live)| by == at && (live || self.live.contains(k)));
            if keys.iter().any(is_due) {
                for (key, live) in keys {
                    self.written(key, live);
                }
                due.push(block);
            }
        }
        due
    }
}

/// How the copy keeps what a file holds more than once against damage around one place.
///
/// A writer makes such copies of each definition itself, in every piece. A piece of a project written in memory has none, so
/// the copy would grow by them: its writer makes none, and an old file's record of what the copy's piece holds already is kept
/// where the first copy is due, or half the usual spacing after a later one: what was removed or held back no longer lies between
/// them. A first copy that comes too early, which one lost sector would take with the record, is held until it is due
/// ([Self::write_held]). So a definition is never in the copy more often than in the old file.
struct Copies {
    /// How the copy's writer spaces copies when the old file has one, and the same without any
    spaced: NearPolicy,
    none: NearPolicy,
    /// The definitions of the old piece being read, those before it that it never had left out: a writer copies any it is
    /// given
    own: Definitions,
    /// The records of definitions and state this old piece had so far
    seen: BTreeSet<ItemHash>,
    /// The newest record of each slot in the copy's piece
    newest: BTreeMap<Slot, Newest>,
    /// The slots of `newest` that hold a copy, by where in the piece it is due
    due: BTreeSet<(u64, Slot)>,
    /// How far behind the place where it was due a held copy was written in the copy's piece, at most
    late: u64,
}

/// The newest record of a slot in the piece a copy writes.
struct Newest {
    item: ItemHash,
    /// Where the block of the slot's first record of this item ends in the piece, at most
    end: u64,
    /// Whether the piece has a copy of it
    copied: bool,
    /// A copy that came too early, as a block of its own
    held: Option<Vec<u8>>,
}

impl Copies {
    /// For a copy of a file whose writer's policy is `usual`.
    fn new(usual: NearPolicy) -> Self {
        let half = |b: exact_units::Bytes<u64>| exact_units::Bytes::new(b.get() / 2);
        let spaced = NearPolicy { copy_spacing: half(usual.copy_spacing), ..usual };
        let never = exact_units::Bytes::new(u64::MAX);
        let none = NearPolicy { copy_first: never, copy_spacing: never, ..usual };
        Self {
            spaced,
            none,
            own: Definitions::new(),
            seen: BTreeSet::new(),
            newest: BTreeMap::new(),
            due: BTreeSet::new(),
            late: 0,
        }
    }

    /// The policy to start a piece with, for what it carries, where the old one has copies of its layout. The layout and the
    /// producer are the writer's own: it copies them whenever it writes by [Self::spaced].
    fn of_head(&self, has_copies: bool) -> NearPolicy {
        if has_copies { self.spaced } else { self.none }
    }

    /// An old piece starts, `own` its definitions held so far.
    fn piece(&mut self, own: Definitions) {
        self.own = own;
        self.seen.clear();
    }

    /// Write the copied block `kept` as the next of `chain`; `carried`: it is of what an old piece joined with the one before
    /// carried.
    fn relay(
        &mut self,
        chain: &mut PieceChain<FilePieces>,
        defs: &mut Definitions,
        kept: Vec<u8>,
        carried: bool,
    ) -> Result<(), StoreError> {
        self.write_held(chain, defs, false)?;
        let block = Block::read(&kept).map_err(StoreError::Block)?;
        if !block.is_repeat() || block.kind == BlockKind::KeyedPuts {
            relay(chain, defs, kept)?;
            chain.writer()?.set_near_policy(self.none);
            return Ok(());
        }
        let mut buf = Vec::new();
        let plain = block.decode(&mut buf).map_err(StoreError::Block)?;
        let mut again = carried;
        for record in plain.records() {
            again |= !self.seen.insert(ItemHash::of(record.map_err(StoreError::Block)?.item));
        }
        let is_copy = again && block.flags & ww_tape::FLAG_GROUP == 0;
        let at = chain.writer()?.bytes();
        if is_copy {
            defs.take_block(&plain).map_err(StoreError::Describe)?;
            // spaced from where a copy held was due, not from where it was written: it takes no later one's place
            let copy_spacing = exact_units::Bytes::new(self.spaced.copy_spacing.get().saturating_sub(self.late));
            chain.writer()?.set_near_policy(NearPolicy { copy_spacing, ..self.spaced });
            relay(chain, &mut self.own, kept.clone())?;
        } else {
            self.own.take_block(&plain).map_err(StoreError::Describe)?;
            relay(chain, defs, kept.clone())?;
        }
        chain.writer()?.set_near_policy(self.none);
        self.note(&plain, is_copy, at..chain.writer()?.bytes())
    }

    /// Note the records of `block`, given to the writer when the piece had the bytes `written.start` and has `written.end` now:
    /// those that `is_copy` and came too early are held.
    fn note(&mut self, block: &Block<'_>, is_copy: bool, written: std::ops::Range<u64>) -> Result<(), StoreError> {
        let first = self.spaced.copy_first.get();
        for record in block.records() {
            let record = record.map_err(StoreError::Block)?;
            let Some(slot) = Slot::of(record.track, record.item, false) else {
                continue;
            };
            let item = ItemHash::of(record.item);
            let known = self.newest.get(&slot).is_some_and(|n| n.item == item);
            if !known {
                let new = Newest { item, end: written.end, copied: false, held: None };
                if let Some(old) = self.newest.insert(slot, new) {
                    self.due.remove(&(old.end.saturating_add(first), slot));
                }
            }
            let Some(newest) = self.newest.get_mut(&slot).filter(|n| is_copy && !n.copied && n.held.is_none()) else {
                continue;
            };
            let due = newest.end.saturating_add(first);
            if due <= written.start {
                newest.copied = true;
            } else {
                newest.held = Some(with_records(block, &[record], block.flags & !ww_tape::FLAG_WITH_NEXT)?);
                self.due.insert((due, slot));
            }
        }
        Ok(())
    }

    /// Give the writer the copies held that are due by now, all of them `at_end` of the piece: the writer leaves out one that
    /// still lies too close.
    fn write_held(&mut self, chain: &mut PieceChain<FilePieces>, defs: &mut Definitions, at_end: bool) -> Result<(), StoreError> {
        while let Some((due, slot)) = self.due.first().copied() {
            if !at_end && due > chain.writer()?.bytes() {
                break;
            }
            self.due.pop_first();
            let Some(newest) = self.newest.get_mut(&slot) else {
                continue;
            };
            newest.copied = true;
            self.late = chain.writer()?.bytes().saturating_sub(due).max(self.late);
            if let Some(block) = newest.held.take() {
                chain.writer()?.set_near_policy(self.spaced);
                relay(chain, defs, block)?;
                chain.writer()?.set_near_policy(self.none);
            }
        }
        Ok(())
    }

    /// The copy's piece ends: write what is held, and forget its records.
    fn end(&mut self, chain: &mut PieceChain<FilePieces>, defs: &mut Definitions) -> Result<(), StoreError> {
        self.write_held(chain, defs, true)?;
        self.newest.clear();
        self.late = 0;
        Ok(())
    }
}

/// `block`, its body decoded, with `records` of it alone and `flags`.
fn with_records(block: &Block<'_>, records: &[ww_tape::Record<'_>], flags: u16) -> Result<Vec<u8>, StoreError> {
    let clocks: Vec<_> = block.clocks().collect();
    // twice what the records and their heads take, which leaves room for the block's own
    let bytes: usize = records.iter().map(|r| r.item.len() + RECORD_AROUND_BYTES).sum();
    let len_max = (2 * (bytes + clocks.len() * RECORD_AROUND_BYTES) + BLOCK_AROUND_BYTES).min(BLOCK_BYTES_MAX);
    let mut out = vec![0; len_max];
    let mut b = BlockWriter::new(&mut out, block.kind, ww_tape::BlockId::new(block.session, block.seq), &clocks)?;
    for r in records {
        match (r.track, r.at) {
            (RecordTrack::Data(track), Some(at)) => b.push(track, at, &[r.item]),
            _ => b.push_describe(&[r.item]).map_err(|ww_tape::Full| ww_tape::PushError::Full),
        }
        .map_err(crate::error::push_error)?;
    }
    b.set_flags(flags);
    let len = b.finish();
    out.truncate(len);
    Ok(out)
}

/// The runs a compact removes and what of the file is theirs, learned from the definitions as the copy reads them.
struct Removed {
    runs: BTreeSet<RunId>,
    /// Their owner ids in the file
    owners: BTreeSet<[u8; 32]>,
    /// The numbers of their tracks defined so far, entry tracks left out
    tracks: BTreeSet<u32>,
    /// The numbers of their clocks defined so far
    clocks: BTreeSet<u32>,
    /// The attachments that stay; None: all, with values no entry names
    attachments: Option<AttachmentsKept>,
}

/// Which values of the attachments tracks a copy keeps: one track per lane, each numbering its items from 0.
struct AttachmentsKept {
    parts: NamedParts,
    /// The tracks by number, once defined
    tracks: BTreeMap<u32, TrackId>,
}

impl AttachmentsKept {
    /// Whether the chunk of track `track` starting at `item` is of no value kept.
    fn drops(&self, track: u32, item: u64) -> bool {
        let Some(id) = self.tracks.get(&track) else { return false };
        !self.parts.holds(id.0, item)
    }
}

/// The owner ids of `runs` in a project file.
pub(super) fn owners_of(runs: &[RunId]) -> impl Iterator<Item = [u8; 32]> + '_ {
    runs.iter().flat_map(|r| [r.to_tape(), super::stream_tracks::owner_of(*r)]).map(|o| o.0)
}

impl Removed {
    fn new(runs: &[RunId]) -> Self {
        Self {
            runs: runs.iter().copied().collect(),
            owners: owners_of(runs).collect(),
            tracks: BTreeSet::new(),
            clocks: BTreeSet::new(),
            attachments: None,
        }
    }

    /// With every attachment but `kept` removed too, and values a crash left that no entry names.
    fn attachments_but(mut self, kept: &BTreeMap<eventfull_core::ContentHash, eventfull_core::StoredBlob>) -> Self {
        self.attachments = Some(AttachmentsKept { parts: NamedParts::of(kept.values()), tracks: BTreeMap::new() });
        self
    }

    /// The bytes of `block` to copy: as they are, without the records of removed runs, or None when nothing of it
    /// stays. `buf` takes a coded body decoded.
    fn kept(&mut self, block: &Block<'_>, buf: &mut Vec<u8>) -> Result<Option<Vec<u8>>, StoreError> {
        if let (Some(kept), Some(chunk)) = (&self.attachments, block.chunk())
            && kept.drops(chunk.head().track_number.get(), chunk.head().first_item.get())
        {
            return Ok(None);
        }
        let track = block
            .chunk()
            .map(|c| c.head().track_number)
            .or_else(|| block.summary_head().map(|h| h.track_number));
        if let Some(track) = track {
            return Ok((!self.tracks.contains(&track.get())).then(|| block.bytes().to_vec()));
        }
        if !block.kind.holds_records() {
            return Ok(Some(block.bytes().to_vec()));
        }
        let plain = block.decode(buf).map_err(StoreError::Block)?;
        let mut kept = Vec::new();
        let mut dropped = false;
        for record in plain.records() {
            let record = record.map_err(StoreError::Block)?;
            if self.keeps(&record) {
                kept.push(record);
            } else {
                dropped = true;
            }
        }
        if !dropped {
            return Ok(Some(block.bytes().to_vec()));
        }
        if kept.is_empty() {
            return Ok(None);
        }
        with_records(&plain, &kept, plain.flags).map(Some)
    }

    /// Whether `record` stays: a definition or item of no removed run, or a record of a track no removed run owns.
    /// A definition of a removed run's track is noted, so its data is left out too, and one of its clock, so its maps are.
    fn keeps(&mut self, record: &ww_tape::Record<'_>) -> bool {
        if let RecordTrack::Data(track) = record.track {
            return !self.tracks.contains(&track.get());
        }
        match DescribeOwned::from_ww_bytes_owned(record.item) {
            // a run's facts track is the project's record of it: the model reads it after the run is gone
            Ok(DescribeOwned::Track(t)) if self.owners.contains(&t.owner) && !is_entry_key(&t.key) => {
                self.tracks.insert(t.number.get());
                false
            }
            Ok(DescribeOwned::Track(t)) => {
                if let Some(kept) = self.attachments.as_mut().filter(|_| super::attachments::is_attachments(&t)) {
                    kept.tracks.insert(t.number.get(), track_def_id(&t));
                }
                true
            }
            Ok(DescribeOwned::Clock(c)) => {
                let gone = self.owners.contains(&c.owner);
                if gone {
                    self.clocks.insert(c.number.get());
                } else {
                    self.clocks.remove(&c.number.get());
                }
                !gone
            }
            Ok(DescribeOwned::Map(m)) => !self.clocks.contains(&m.from.get()) && !self.clocks.contains(&m.to.get()),
            Ok(DescribeOwned::Item(item)) => match item_of(&item) {
                ItemOf::Run(run) => !self.runs.contains(&run),
                ItemOf::Declared(owners) => owners.is_empty() || !owners.iter().all(|o| self.owners.contains(o)),
                // the copy's pieces are others
                ItemOf::Gathered => false,
                ItemOf::Other => true,
            },
            // a record this build doesn't read is no removed run's it can tell
            Ok(_) | Err(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::unit_projects::project_at;

    /// A block of the copied file that makes `puts` of keys and values on the state track, as `model` put its slots, with `flags`
    /// beside its own.
    fn put(model: &[u8], flags: u16, puts: &[(&[u8], Option<&[u8]>)]) -> Vec<u8> {
        let model = Block::read(model).expect("a block");
        let clocks: Vec<_> = model.clocks().collect();
        let record = model.records().next().expect("a put").expect("a record");
        let (RecordTrack::Data(track), Some(at)) = (record.track, record.at) else {
            panic!("a slot is put on a track, at a time");
        };
        let mut out = vec![0; BLOCK_BYTES_MAX];
        let mut b = BlockWriter::new(&mut out, model.kind, ww_tape::BlockId::new(model.session, model.seq), &clocks).expect("a block");
        for &(key, value) in puts {
            let mut item = Vec::new();
            KeyedItem { key, value }.encode_into(&mut item).expect("a short key");
            b.push(track, at, &[&item]).expect("room");
        }
        b.set_flags(ww_tape::FLAG_REPEAT | flags);
        let len = b.finish();
        out.truncate(len);
        out
    }

    /// The definitions of a new project's file, and a block of it that puts slots.
    fn project_file() -> (Definitions, Vec<u8>) {
        let root = tempfile::tempdir().expect("scratch");
        let (path, project) = project_at(root.path());
        project.close().expect("close");
        let mut blocks = FileBlocks::new(std::fs::File::open(&path).expect("the file"));
        let (mut defs, mut buf, mut model) = (Definitions::new(), Vec::new(), None);
        while let Some(block) = blocks.next_block() {
            let block = block.expect("a block");
            if block.kind == BlockKind::KeyedPuts {
                model = Some(block.bytes().to_vec());
            } else if block.is_repeat() {
                defs.take_block(&block.decode(&mut buf).expect("a body")).expect("definitions");
            }
        }
        (defs, model.expect("the project puts its slots"))
    }

    /// Whether `slots` holds `block` back.
    fn held(slots: &mut SlotPuts, defs: &Definitions, block: &[u8], carried: bool) -> bool {
        slots.held(&Block::read(block).expect("a block"), defs, block, carried).expect("read")
    }

    /// A put that belongs with the block after it is copied at once: an older put of the slot held back is not written after it, and
    /// a later removal of the slot is kept.
    #[test]
    fn a_put_copied_at_once_drops_the_older_one_held_back() {
        let (defs, model) = project_file();
        let mut slots = SlotPuts::default();
        let mut take = |flags, value| {
            let held = held(&mut slots, &defs, &put(&model, flags, &[(b"slot", value)]), false);
            (held, slots.len(), slots.live.contains(b"slot".as_slice()))
        };
        assert_eq!(take(0, Some(b"1")), (true, 1, false));
        assert_eq!(take(ww_tape::FLAG_WITH_NEXT, Some(b"2")), (false, 0, true));
        assert_eq!(take(0, None), (true, 1, true), "a removal of a slot the copy put is due");
        assert_eq!(take(ww_tape::FLAG_WITH_NEXT, None), (false, 0, false));
    }

    /// What an old piece carried puts many slots in a block. One of them removed later stays removed, though the block is written
    /// for another.
    #[test]
    fn a_slot_removed_after_a_carried_block_stays_removed() {
        let (defs, model) = project_file();
        let both = put(&model, 0, &[(b"removed", Some(b"1")), (b"stays", Some(b"1"))]);
        let removal = put(&model, 0, &[(b"removed", None)]);
        let never_put = put(&model, 0, &[(b"never put", None)]);
        let mut slots = SlotPuts::default();
        for (block, carried) in [(&both, true), (&removal, false), (&never_put, false)] {
            assert!(held(&mut slots, &defs, block, carried));
        }
        assert_eq!(slots.due(), [both, removal]);
        assert_eq!(slots.live, BTreeSet::from([b"stays".to_vec()]));
        assert_eq!((slots.len(), slots.due().len()), (0, 0));
    }
}
