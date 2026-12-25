//! A project's pieces as the caller sees them: listed, cut with a label, the oldest trimmed (CORE-164).
//!
//! In a project kept in a folder ([ProjectLayout::Pieces]) each piece is a file named after its seq and the label in
//! force when it was cut. The store cuts by size ([ProjectOptions::cut](super::ProjectOptions::cut)) and never removes
//! a piece by itself: [ProjectFile::trim] removes the oldest on the caller's call, through the mux, so the chain
//! still reads and resumes, also after a crash part way through.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eventfull_core::{
    CallOwned, EntryOwned, EntryTrack, KEPT_CLOCKS_MAX, KeptClock, KeptClocks, ProjectModel, PruneOwned, RunId, RunState,
};
use eventfull_time::{ClockKey, Tick};
use shrink_wrap::prelude::*;

use super::{ProjectFile, ProjectInner, entries_at, entries_in};
use crate::check::{CallAt, Lacks, StateRefused, taken};
use crate::error::{Refused, StoreError, fs_err};
use crate::live::FolderPieces;
use crate::read::{ChainReader, ReadMode, RunReader};
use crate::sources::{FolderChain, ProjectPieces, default_open_files};

/// One piece of a project ([ProjectFile::pieces]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceListed {
    /// Its number in the project's chain, from 0.
    pub seq: u64,
    /// The file holding it: its own in a folder, the project file in one file.
    pub path: PathBuf,
    /// Its bytes: its file's length in a folder, its stretch of the project file else.
    pub bytes: u64,
    /// The label its file is named with; None without one, and in one file.
    pub label: Option<String>,
    /// When it starts: the wall time of its cut's entry ([ProjectFile::cut]), else of its earliest entry. None for a
    /// piece the mux cut by size or age that holds no entry.
    pub first_wall: Option<Tick>,
    /// When it ends: the start of the next piece that has one. The newest piece's is the project's wall clock now
    /// ([ProjectOptions::wall](super::ProjectOptions::wall)) in an open to write, its newest entry's else.
    pub last_wall: Option<Tick>,
}

/// What [ProjectFile::trim] did.
#[derive(Debug)]
#[must_use = "a trim may leave piece files it could not delete"]
pub struct Trimmed {
    /// How many pieces it took off the project, its entry naming them; not those an earlier trim took off.
    pub removed: usize,
    /// The piece files taken off the project, by this trim or one before, that are still in its folder; None when
    /// every one was deleted.
    pub left: Option<TrimLeft>,
    /// The runs that kept pieces it was asked to remove, as a path or an older version of one names them; empty when
    /// none did.
    pub held_by: Vec<RunId>,
}

/// Piece files a trim took off the project but could not delete ([ProjectFile::trim]). The project writes on; the
/// next trim past them deletes them first.
#[derive(Debug)]
pub struct TrimLeft {
    /// Their pieces' seqs, oldest first: the first is the one whose delete failed, the others come after it.
    pub seqs: Vec<u64>,
    /// Their files, as [Self::seqs].
    pub paths: Vec<PathBuf>,
    /// Why the first was not deleted.
    pub error: StoreError,
}

impl ProjectFile {
    /// The project's pieces held, oldest first, as their files and entries say now: the one being written last.
    /// Refused for a project in memory ([Refused::InMemory]).
    pub fn pieces(&self) -> Result<Vec<PieceListed>, StoreError> {
        let path = self.inner.path().ok_or(StoreError::Refused(Refused::InMemory { what: "a piece list" }))?;
        let now = (!self.inner.read_only).then(|| self.inner.options.wall.now());
        list(path, now)
    }

    /// The piece being written, the last of [Self::pieces]: in a project kept in a folder the pieces before it are not
    /// read, however many there are. None when the project's folder holds none.
    pub fn piece_written(&self) -> Result<Option<PieceListed>, StoreError> {
        let Some(folder) = self.inner.folder() else {
            return Ok(self.pieces()?.pop());
        };
        let Some(file) = ww_tape_fs::chain::piece_files(folder.dir()).map_err(fs_err)?.pop() else {
            return Ok(None);
        };
        let first_wall = match self.inner.newest {
            // a piece's start never changes, and an open to write has read it
            Some((seq, wall)) if seq == file.seq => wall,
            _ => {
                let chain = FolderChain::within(folder.dir().to_path_buf(), default_open_files(), None, file.seq..=file.seq)?;
                let r = entries_in(ProjectPieces::Folder(chain))?;
                newest_start(&r).and_then(|(_, wall)| wall)
            }
        };
        Ok(Some(PieceListed {
            bytes: file_bytes(&file.path)?,
            seq: file.seq,
            path: file.path,
            label: file.label,
            first_wall,
            last_wall: (!self.inner.read_only).then(|| self.inner.options.wall.now()),
        }))
    }

    /// Cut the piece being written, as [ProjectFile::cut], and name the pieces cut from now on with `label`, None for
    /// none: the piece the cut starts is the first. The label stays in force until the next call, also over a
    /// close and an open. Refused for a label a file name can't hold, and in a project that is not kept in a folder
    /// ([Refused::Layout]).
    pub fn cut_labelled(&self, label: Option<&str>) -> Result<(), StoreError> {
        self.folder_only("a labelled cut")?;
        let label = label.map(str::to_owned);
        self.inner.cut(move |mux| {
            mux.with_store(move |tapes| tapes.set_label(label.as_deref()))
                .map_err(StoreError::Mux)?
                .map_err(fs_err)
        })
    }

    /// Remove the pieces before piece `seq` from the project's folder, once every unit sent before is placed. The
    /// project then reads, opens and resumes as cut at its head, here and in other processes; readers in this process
    /// let the removed pieces go. A piece not closed is never removed: the call is refused then, as for `seq` past the
    /// piece being written, and changes nothing. Refused in a project that is not kept in a folder
    /// ([Refused::Layout]).
    ///
    /// A piece file whose delete fails (a read-only folder, a busy file) is no refusal: the piece is taken off the
    /// project all the same, the project writes on, and the answer names the files left ([Trimmed::left]). The next
    /// trim past them deletes them first; [ProjectFile::pieces] lists them until then.
    ///
    /// A piece with data of a run that a path or an older version of one names stays, and so does every piece after it
    /// ([ProjectModel::runs_of_paths]): the trim stops before it, and the answer names those runs ([Trimmed::held_by]).
    /// A run with all its tracks in stream files keeps no piece.
    ///
    /// Refused, nothing removed, when the project's state lacks calls the pieces still hold ([StoreError::State]): the
    /// pieces after the trim carry the state alone. Only the entries are read for it, not the data. What pieces
    /// trimmed earlier held can't be told, and is no refusal. Refused too while an attachment still needed that lies in
    /// the pieces doesn't read, until its bytes are [put](crate::Store::put_attachment) again.
    pub fn trim(&self, seq: u64) -> Result<Trimmed, StoreError> {
        let folder = self.folder_only("a trim")?;
        let files = ww_tape_fs::chain::piece_files(folder.dir()).map_err(fs_err)?;
        let below = |seq: u64| -> Vec<u64> { files.iter().map(|f| f.seq).filter(|s| *s < seq).collect() };
        if below(seq).is_empty() {
            return Ok(Trimmed { removed: 0, left: None, held_by: Vec::new() });
        }
        let mux = self.inner.mux()?;
        let before = folder.left();
        let streams = crate::layout::files_dir(folder.dir());
        let starts = self.inner.piece_starts(&mux, folder, &before)?;
        let asked = seq;
        let (seq, _) = self.inner.with_model(|m| held_back(m, &starts, &streams, asked));
        // pieces a trim before took off are named in its entry already
        let not_named = |seqs: &[u64]| -> Vec<u64> { seqs.iter().copied().filter(|s| !before.contains(s)).collect() };
        let fresh = not_named(&below(seq));
        if !fresh.is_empty() {
            self.inner.trim_loses_no_call(&mux, folder)?;
        }
        // a crash before the pieces are removed leaves an attachment stored twice, the newest read
        self.inner.attachments_before_trim(&mux, folder, seq)?;
        // the clocks an older build named and did not keep, read while the pieces are there: which runs leave is known after
        let clocks = if fresh.is_empty() {
            Vec::new()
        } else {
            self.inner.clocks_named(folder.dir())
        };
        // asked again under the lock an entry is written under: a path put since the first time holds its runs too
        let w = self.inner.lock();
        let (seq, held_by) = held_back(&w.model, &starts, &streams, asked);
        let seqs = below(seq);
        if seqs.is_empty() {
            return Ok(Trimmed { removed: 0, left: None, held_by });
        }
        let fresh = not_named(&seqs);
        let left = mux.remove(&seqs).map_err(StoreError::Mux)?;
        drop(w);
        let left_seqs: Vec<u64> = left.iter().flat_map(|l| &l.pieces).filter_map(|c| c.piece.ident.map(|i| i.seq)).collect();
        folder.set_left(left_seqs.clone());
        folder.trimmed_before(seq);
        let left = left.map(|l| TrimLeft {
            paths: files.iter().filter(|f| left_seqs.contains(&f.seq)).map(|f| f.path.clone()).collect(),
            seqs: left_seqs,
            error: crate::error::sink_err(l.error),
        });
        if fresh.is_empty() {
            return Ok(Trimmed { removed: 0, left, held_by });
        }
        // a crash before this entry leaves the runs in the project, and the next trim names them
        let runs = self.inner.runs_trimmed(folder.dir())?;
        let clocks = clocks.into_iter().filter(|c| runs.contains(&c.run)).collect();
        let call = CallOwned::Prune(PruneOwned {
            pieces: fresh.clone(),
            forgets: self.inner.with_model(|m| m.kept_unneeded(&runs)),
            runs: (!runs.is_empty()).then_some(runs),
        });
        let mut w = self.inner.lock();
        self.inner.call_unchecked(&mux, &mut w, self.inner.options.actor, super::Keeping { call, clocks })?;
        Ok(Trimmed { removed: fresh.len(), left, held_by })
    }

    /// The project's folder, or refused as `what` for a project of another layout.
    fn folder_only(&self, what: &'static str) -> Result<&FolderPieces, StoreError> {
        self.inner.folder().ok_or(StoreError::Refused(Refused::Layout { what }))
    }
}

/// A piece held that holds an entry: its seq and the place of its first entry, none where the entry states no place.
type PieceStart = (u64, Option<u64>);

/// The seq a trim before `seq` may go to with the state `m`, and the runs that keep it from `seq`: a path or an older
/// version of one names them, and pieces before `seq` hold data of theirs. `starts` are those of the pieces held, oldest
/// first, `streams` is the folder of the stream files.
fn held_back(m: &ProjectModel, starts: &[PieceStart], streams: &Path, seq: u64) -> (u64, Vec<RunId>) {
    let oldest = starts.first();
    let (mut to, mut runs) = (seq, Vec::new());
    for run in m.runs_of_paths() {
        let own = |r: &&RunState| !r.removed && m.data_in(run) == Some(m.project);
        let Some(r) = m.state.runs.get(&run).filter(own) else { continue };
        let in_streams = !r.tracks.is_empty() && r.tracks.iter().all(|t| crate::layout::stream_file(streams, run, *t).exists());
        let closed = r.last_closed.filter(|_| r.is_closed());
        let gone = closed.zip(oldest.and_then(|(_, place)| *place)).is_some_and(|(closed, held)| closed < held);
        if in_streams || gone {
            continue;
        }
        // the newest piece that starts at or before the run does; the oldest where that can't be told
        let told = starts.iter().all(|(_, place)| place.is_some());
        let from = starts.iter().rev().find(|(_, place)| told && place.is_some_and(|p| p <= r.began));
        let from = from.or(oldest).map_or(0, |(seq, _)| *seq);
        if from < seq {
            to = to.min(from);
            runs.push(run);
        }
    }
    (to, runs)
}

impl ProjectInner {
    /// Where the pieces in `folder` that hold an entry start, oldest first, but those in `left`, which are no part of the
    /// project. None are read while no path names a run.
    fn piece_starts(
        &self,
        mux: &ww_tape_mux::TapeMux<crate::sink::RunTapes>,
        folder: &FolderPieces,
        left: &[u64],
    ) -> Result<Vec<PieceStart>, StoreError> {
        if self.with_model(|m| m.runs_of_paths().is_empty()) {
            return Ok(Vec::new());
        }
        mux.flush().map_err(StoreError::Mux)?;
        let r = entries_at(folder.dir())?;
        let tracks: BTreeSet<u32> = r.entry_order().iter().copied().collect();
        let pieces = r.pieces();
        let mut starts = Vec::new();
        for k in pieces.first()..pieces.end() {
            // a folder's source i is its piece i
            let Some(seq) = pieces.get(k).map(|at| at.source as u64).filter(|s| !left.contains(s)) else {
                continue;
            };
            let firsts = tracks.iter().filter_map(|t| r.piece_records(k, *t).first());
            // an entry that states no place is the least
            let place = firsts.map(|(_, bytes)| EntryOwned::from_ww_bytes_owned(bytes).ok().and_then(|e| e.place)).min();
            starts.extend(place.map(|place| (seq, place)));
        }
        Ok(starts)
    }

    /// Refused when the state this open holds lacks calls the pieces in `folder` hold. Calls go on while the pieces are
    /// read: each is in the state before it is in a piece, so the state read last lacks none of them.
    fn trim_loses_no_call(&self, mux: &ww_tape_mux::TapeMux<crate::sink::RunTapes>, folder: &FolderPieces) -> Result<(), StoreError> {
        mux.flush().map_err(StoreError::Mux)?;
        // pieces taken off whose files a delete left are no part of the project
        let first = folder.left().last().map_or(0, |s| s + 1);
        let chain = FolderChain::within(folder.dir().to_path_buf(), default_open_files(), None, first..=u64::MAX)?;
        let r = entries_in(ProjectPieces::Folder(chain))?;
        let held = self.calls_held(&r)?;
        let lacks: Vec<Lacks> = self.with_model(|state| {
            let short = held.into_iter().filter_map(|(track, taken_by_all, among)| {
                let lacking = taken_by_all.saturating_sub(taken(state, track));
                let run = match track {
                    EntryTrack::Facts(run) => Some(run),
                    EntryTrack::Project => None,
                };
                (lacking > 0).then_some(Lacks { run, in_file: 0, when_opened: lacking, among })
            });
            short.collect()
        });
        if lacks.is_empty() {
            return Ok(());
        }
        Err(StoreError::State(Box::new(StateRefused {
            what: "a trim",
            path: folder.dir().to_path_buf(),
            lacks,
            differs: Vec::new(),
            undecided: Vec::new(),
        })))
    }

    /// The calls the chain `r` holds by track, and how many a state that took them all took of it since the project's
    /// first; none when the pieces held don't say what was before them.
    fn calls_held(&self, r: &ChainReader<ProjectPieces>) -> Result<Vec<(EntryTrack, u64, Vec<CallAt>)>, StoreError> {
        let Some((mut model, applied)) = super::state::before_held(r, self.id)? else {
            return Ok(Vec::new());
        };
        let resolver = self.resolver.as_deref();
        let mut failed = super::Failed::new();
        super::offer_slots(&mut model, resolver, &mut failed);
        let mut held: BTreeMap<EntryTrack, Vec<CallAt>> = BTreeMap::new();
        let mut next: BTreeMap<u32, usize> = BTreeMap::new();
        let (first, end) = (r.pieces().first(), r.pieces().end());
        let mut piece = first;
        for (i, &number) in r.entry_order().iter().enumerate() {
            let n = next.entry(number).or_insert(0);
            while piece + 1 < end && r.record_mark(piece + 1, number) <= *n {
                piece += 1;
            }
            let record = r.records(number).get(*n);
            *n += 1;
            let Some(entry) = record.and_then(|(_, bytes)| EntryOwned::from_ww_bytes_owned(bytes).ok()) else {
                continue;
            };
            if entry.place.map_or(applied > 0, |p| p < applied) {
                continue;
            }
            super::offer_noted(&mut model, &entry.call, resolver, &mut failed);
            let track = entry.call.track();
            // a call refused for want of another project is no fault of the state
            if model.apply_keeping(entry.wall, entry.actor, &entry.call, &entry.clocks).is_err() {
                if model.base().is_some() || !model.state.references.is_empty() {
                    continue;
                }
                model.pass_over(track);
            }
            held.entry(track).or_default().push(CallAt::new(i, piece - first, &entry));
        }
        let took = held.into_iter().map(|(track, among)| (track, taken(&model, track), among));
        Ok(took.collect())
    }

    /// The clocks of the closed runs in `folder` that a user item or a map segment names and no entry kept; none of a run
    /// that does not read, whose clocks no reader told before either.
    fn clocks_named(&self, folder: &Path) -> Vec<KeptClock> {
        let named: Vec<(RunId, ClockKey)> = self.with_model(|m| {
            let closed = |run: RunId| m.state.runs.get(&run).is_some_and(eventfull_core::RunState::is_closed);
            let kept = |run, key| m.state.kept.get(&run).is_some_and(|k: &KeptClocks| k.clock(key).is_some());
            let named = m.clocks_named().into_iter().filter_map(|c| Some((c.run?, c.key)));
            named.filter(|&(run, key)| !m.is_foreign(run) && closed(run) && !kept(run, key)).collect()
        });
        let mut out = Vec::new();
        for of_run in named.chunk_by(|a, b| a.0 == b.0) {
            let Some(&(run, _)) = of_run.first() else { continue };
            let read = RunReader::open(folder, run, ReadMode::Prefix).and_then(|r| crate::parts::described_of(&r));
            if let Ok(d) = read {
                // as many as there is room for: a trim is not refused for them
                let room = self.with_model(|m| m.state.kept.get(&run).map_or(KEPT_CLOCKS_MAX, KeptClocks::room));
                let mut keys: BTreeSet<ClockKey> = of_run.iter().map(|(_, key)| *key).collect();
                out.extend(crate::clock_names::clocks_of(run, &d).filter(|c| keys.remove(&c.key)).take(room));
            }
        }
        out
    }

    /// The closed runs of the project in `folder` that left with its trimmed pieces: closed before the oldest piece
    /// held starts, its own, with no stream file of their own.
    fn runs_trimmed(&self, folder: &Path) -> Result<Vec<RunId>, StoreError> {
        let r = entries_at(folder)?;
        let tracks: std::collections::BTreeSet<u32> = r.entry_order().iter().copied().collect();
        // the place of the first entry held: those before it were in the pieces trimmed, and with none held, all were
        let held = r.pieces().first()..r.pieces().end();
        let r = &r;
        let first = held.flat_map(|k| tracks.iter().filter_map(move |t| r.piece_records(k, *t).first())).next();
        let start = match first {
            Some((_, bytes)) => EntryOwned::from_ww_bytes_owned(bytes).ok().and_then(|e| e.place),
            None => Some(self.with_model(eventfull_core::ProjectModel::next_place)),
        };
        // an entry that states no place: nothing is known to be gone
        let Some(start) = start else { return Ok(Vec::new()) };
        let files = crate::layout::files_dir(folder);
        Ok(self.with_model(|m| {
            let gone = |(id, r): (&RunId, &eventfull_core::RunState)| {
                let own = m.data_in(*id) == Some(m.project);
                let streams = r.tracks.iter().any(|t| crate::layout::stream_file(&files, *id, *t).exists());
                (own && r.is_closed() && r.last_closed.is_some_and(|c| c < start) && !streams).then_some(*id)
            };
            m.state.runs.iter().filter_map(gone).collect()
        }))
    }

    /// The project's one file, for `what`: refused for a project in piece files ([Refused::Layout]) or in memory
    /// ([Refused::InMemory]).
    pub(crate) fn one_file(&self, what: &'static str) -> Result<&Path, StoreError> {
        match &self.home {
            super::Home::File(path) => Ok(path),
            super::Home::Pieces(_) => Err(StoreError::Refused(Refused::Layout { what })),
            super::Home::Memory { .. } => Err(StoreError::Refused(Refused::InMemory { what })),
        }
    }
}

/// The pieces of the project at `path`, oldest first; the newest ends at `now`, or at its newest entry for none.
pub(crate) fn list(path: &Path, now: Option<Tick>) -> Result<Vec<PieceListed>, StoreError> {
    let folder = path.is_dir();
    let labels: Vec<ww_tape_fs::chain::PieceFile> = if folder {
        ww_tape_fs::chain::piece_files(path).map_err(fs_err)?
    } else {
        Vec::new()
    };
    let r = entries_at(path)?;
    let mut tracks: Vec<u32> = r.entry_order().to_vec();
    tracks.sort_unstable();
    tracks.dedup();
    let mut out = Vec::with_capacity(r.pieces().len());
    let mut newest = None;
    let pieces = r.pieces();
    for (k, at) in (pieces.first()..pieces.end()).filter_map(|k| pieces.get(k).map(|at| (k, at))) {
        let (first_wall, latest) = walls(&r, &tracks, k);
        let (seq, file, label, bytes) = if folder {
            // a folder's source i is its piece i
            let seq = at.source as u64;
            let Some(file) = labels.iter().find(|f| f.seq == seq) else {
                continue;
            };
            (seq, file.path.clone(), file.label.clone(), file_bytes(&file.path)?)
        } else {
            let info = r.piece_info(k).expect("the reader lists the piece");
            (k as u64, path.to_path_buf(), None, info.end.saturating_sub(info.start))
        };
        newest = latest;
        out.push(PieceListed {
            seq,
            path: file,
            bytes,
            label,
            first_wall: first_wall.map(Tick),
            last_wall: None,
        });
    }
    // each piece ends where the next one dated starts
    let mut end = now.or(newest.map(Tick));
    for p in out.iter_mut().rev() {
        p.last_wall = end;
        end = p.first_wall.or(end);
    }
    Ok(out)
}

/// The length of the piece file at `path`.
fn file_bytes(path: &Path) -> Result<u64, StoreError> {
    Ok(std::fs::metadata(path).map_err(crate::error::io("look at a piece file", path))?.len())
}

/// When piece `k` of `r`, whose entry tracks are `tracks`, starts and the latest wall time of its entries: it starts at
/// its cut's entry, else at its earliest. None for one that holds no entry.
fn walls(r: &ChainReader<ProjectPieces>, tracks: &[u32], k: usize) -> (Option<i64>, Option<i64>) {
    let walls = tracks.iter().flat_map(|n| r.piece_records(k, *n)).map(|(wall, _)| *wall);
    let (earliest, latest) = walls.fold((None, None), |(lo, hi): (Option<i64>, Option<i64>), w| {
        (Some(lo.map_or(w, |l| l.min(w))), Some(hi.map_or(w, |h| h.max(w))))
    });
    // a cut's entry is the first of its piece on the project track
    let project = r.described().entry_track(super::PROJECT_TRACK);
    let cut = project.and_then(|n| r.piece_records(k, n).first()).filter(|(_, bytes)| is_piece_cut(bytes));
    (cut.map(|(wall, _)| *wall).or(earliest), latest)
}

/// The seq of the newest piece of the folder `r` reads and when it starts ([PieceListed::first_wall]); None for no
/// piece.
pub(super) fn newest_start(r: &ChainReader<ProjectPieces>) -> Option<(u64, Option<Tick>)> {
    let k = r.pieces().end().checked_sub(1)?;
    // a folder's source i is its piece i
    let seq = r.pieces().get(k)?.source as u64;
    let mut tracks = r.entry_order().to_vec();
    tracks.sort_unstable();
    tracks.dedup();
    Some((seq, walls(r, &tracks, k).0.map(Tick)))
}

/// Whether the entry `bytes` is a cut's ([CallOwned::PieceCut]).
fn is_piece_cut(bytes: &[u8]) -> bool {
    EntryOwned::from_ww_bytes_owned(bytes).is_ok_and(|e| matches!(e.call, CallOwned::PieceCut(_)))
}
