//! A project made to open without the projects it references ([Store::self_contain]), or moved with what a new place
//! lacks of them ([Store::transfer]): copies of them beside its file, in its folder's `refs/`
//! ([crate::layout::ref_file]).
//!
//! A copy is the referenced project's file with every entry of it and the data of the runs the project's view takes
//! from it or a path of a referenced project names, an older version's among them (CORE-236), its other runs left out as
//! a compact leaves them, and their stream files. Each copy is checked against its
//! source, track by track, by the hash of its chunks and records, before it is renamed into place; an
//! [Absorb](eventfull_core::Absorb) entry then names it. From the next open on the project is found there first, at
//! any depth; a run of it the copy doesn't hold is refused ([ReferenceError::NotCopied]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{AbsorbOwned, CallOwned, ProjectId, RunId, TrackId};

use crate::check::Undecided;
use crate::error::{Refused, StoreError, io};
use crate::files::{FileSystem, StoreFiles};
use crate::layout::{files_dir, parse_run_name, ref_file};
use crate::project::ProjectOptions;
use crate::read::{ReadMode, RunReader};
use crate::references::{MissingReferences, ReferenceError, ReferenceInfo};
use crate::store::{Follow, Store, StoreOptions};

/// What [Store::self_contain] or [Store::transfer] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contained {
    /// The projects copied now, with the runs each copy holds.
    pub copied: BTreeMap<ProjectId, BTreeSet<RunId>>,
    /// The projects a transfer's target found where it is, and where.
    pub found: BTreeMap<ProjectId, PathBuf>,
    /// Why it can't be told that this project's state held every call ever made, which names what to copy; empty when it
    /// did.
    pub unsure: Vec<Undecided>,
}

impl Store {
    /// Copy every project this one references, at any depth, beside its file, so that it opens without them: each
    /// copy holds that project's entries and the runs this project's view takes from it, those the referenced
    /// projects' paths and older versions of them name, and those an earlier copy held. A project found already in a
    /// copy that holds them is left as it is. Refused, nothing named, for a project not found
    /// ([ReferenceError::Missing]), a run to copy that is open ([ReferenceError::Open]), and a copy that doesn't hash
    /// as its source ([ReferenceError::CopyHash]); the copies laid before it stay, named.
    ///
    /// The state names the projects and runs to copy, and what the copies there hold: it is first held against every call
    /// the project holds, as by [Store::compact], and refused alike ([StoreError::State]).
    pub fn self_contain(&self) -> Result<Contained, StoreError> {
        let _hushed = self.inner.marks().hush();
        let path = self.writable_path("a self-contain")?;
        let refs = self.references();
        refuse_missing(&refs)?;
        let unsure = self.project().inner().state_checked("a self-contain", self.inner.options.unsure_state)?;
        let held = self.project().inner().with_model(|m| m.state.absorbed.clone());
        let files = files_dir(path);
        let mut out = Contained { unsure, ..Contained::default() };
        for (project, mut runs) in self.needed(&refs) {
            let before = held.get(&project).map(|a| a.runs.clone());
            let in_copy = refs.iter().any(|r| r.project == project && r.copy);
            if in_copy && before.as_ref().is_some_and(|b| b.is_superset(&runs)) {
                continue;
            }
            runs.extend(before.unwrap_or_default());
            let source = self.source_of_copy(project, &refs)?;
            lay_copy(&source, project, &runs, &ref_file(&files, project), &self.inner.options.project)?;
            self.absorb(project, &runs)?;
            out.copied.insert(project, runs);
        }
        Ok(out)
    }

    /// Copy this project to a new file at `to`, with its stream files, and beside it each project it references, at
    /// any depth, that the new place doesn't find, as [Store::self_contain] copies it. A project found there is
    /// checked to be the same one: refused unless its entries begin with those of the one this store reads and the
    /// runs taken from it hash alike ([ReferenceError::Diverged]); a project this one references found at another
    /// path than recorded is relinked. The new file is opened once done, its references refused when missing. Refused
    /// when `to` exists, and for a run of this project's own that is open ([ReferenceError::Open]); a transfer
    /// refused leaves nothing at `to`. The state is checked first, as by [Store::self_contain].
    pub fn transfer(&self, to: &Path) -> Result<Contained, StoreError> {
        let _hushed = self.inner.marks().hush();
        let path = self.writable_path("a transfer")?;
        if to.exists() {
            return Err(io("transferring a project", to)(std::io::ErrorKind::AlreadyExists.into()));
        }
        let done = self.transfer_to(path, to);
        if done.is_err() {
            // the new file and its folder are this transfer's alone
            _ = std::fs::remove_file(to);
            _ = std::fs::remove_dir_all(files_dir(to));
        }
        done
    }

    /// [Store::transfer] of the project file at `path` to `to`, which isn't there.
    fn transfer_to(&self, path: &Path, to: &Path) -> Result<Contained, StoreError> {
        let own = self.project().id();
        let state = self.project().state();
        if let Some((run, _)) = state.runs.iter().find(|(id, r)| self.project().data_in(**id) == Some(own) && !r.is_closed()) {
            return Err(StoreError::Reference(ReferenceError::Open { project: own, run: *run }));
        }
        let refs = self.references();
        refuse_missing(&refs)?;
        let unsure = self.project().inner().state_checked("a transfer", self.inner.options.unsure_state)?;
        self.project().inner().copy_to(to)?;
        copy_stream_files(&FileSystem, &files_dir(path), &files_dir(to), |_| true)?;
        let options = StoreOptions {
            missing_references: MissingReferences::Listed,
            ..self.inner.options.clone()
        };
        let target = Self::open(to, options.clone())?;
        let found = target.references();
        let mut out = Contained { unsure, ..Contained::default() };
        for (project, runs) in self.needed(&refs) {
            let source = self.source_of_copy(project, &refs)?;
            if let Some(at) = found.iter().find(|r| r.project == project).and_then(|r| r.found.clone()) {
                same_project(&source, &at, project, &runs)?;
                out.found.insert(project, at);
            } else {
                lay_copy(&source, project, &runs, &ref_file(&files_dir(to), project), &options.project)?;
                target.absorb(project, &runs)?;
                out.copied.insert(project, runs);
            }
        }
        let folder = to.parent().unwrap_or(Path::new(""));
        for r in found.iter().filter(|r| r.depth == 1 && !r.copy) {
            if let Some(at) = &r.found
                && let rel = relative(folder, at)
                && rel != r.recorded
            {
                target.relink_reference(r.project, &rel)?;
            }
        }
        target.close()?;
        let check = StoreOptions { missing_references: MissingReferences::Refuse, ..options };
        drop(Self::open_read(to, check, Follow::OnRefresh)?);
        Ok(out)
    }

    /// Copy project `project`, this one or one it references at any depth, to `to` with the data of its closed runs
    /// `runs` alone, as [Store::self_contain] lays a copy: every entry of the project, the blocks and stream files of
    /// `runs`, each run checked against its source by the hash of its tracks; a copy there is replaced. What another
    /// place reads of a project's runs without the rest. This project's writer is held while its file is read. Refused
    /// for a project not found ([ReferenceError::Missing]), a run whose data it doesn't hold
    /// ([ReferenceError::NotCopied]) and a run open ([ReferenceError::Open]).
    pub fn copy_runs(&self, project: ProjectId, runs: &BTreeSet<RunId>, to: &Path) -> Result<(), StoreError> {
        let _hushed = self.inner.marks().hush();
        if project == self.project().id() {
            return lay_copy(self, project, runs, to, &self.inner.options.project);
        }
        let source = self.source_of_copy(project, &self.references())?;
        lay_copy(&source, project, runs, to, &self.inner.options.project)
    }

    /// The path of this project's file, refused for a memory project, one in piece files or one open to read.
    fn writable_path(&self, what: &'static str) -> Result<&Path, StoreError> {
        let path = self.project().inner().one_file(what)?;
        if self.project().inner().is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        Ok(path)
    }

    /// Each project referenced, at any depth, with the runs whose data it holds of this project's view and of the paths of
    /// every project referenced ([ProjectModel::runs_of_paths](eventfull_core::ProjectModel::runs_of_paths)). A run of a
    /// path that the project as found doesn't hold, a copy without it or bytes removed, is left out: its table is lost
    /// there already.
    fn needed(&self, refs: &[ReferenceInfo]) -> BTreeMap<ProjectId, BTreeSet<RunId>> {
        let project = self.project();
        let own = project.id();
        let mut needed: BTreeMap<ProjectId, BTreeSet<RunId>> = refs.iter().map(|r| (r.project, BTreeSet::new())).collect();
        for run in project.state().runs.keys() {
            if let Some(p) = project.data_in(*run)
                && p != own
            {
                needed.entry(p).or_default().insert(*run);
            }
        }
        let referenced: Vec<ProjectId> = needed.keys().copied().collect();
        for store in referenced.into_iter().filter_map(|p| self.referenced(p)) {
            for run in store.project().inner().with_model(eventfull_core::ProjectModel::runs_of_paths) {
                let Some(holder) = store.project().data_in(run).filter(|p| *p != own) else {
                    continue;
                };
                if self.referenced(holder).is_some_and(|s| s.holds_data_of(run)) {
                    needed.entry(holder).or_default().insert(run);
                }
            }
        }
        needed
    }

    /// Whether this project's files hold the bytes of its run `run`: no compact removed them and no copy left them out.
    fn holds_data_of(&self, run: RunId) -> bool {
        let there = |m: &eventfull_core::ProjectModel| m.state.runs.get(&run).is_some_and(|r| !r.removed);
        self.inner.copies(run) && self.project().inner().with_model(there)
    }

    /// The store of referenced project `project` to copy from.
    fn source_of_copy(&self, project: ProjectId, refs: &[ReferenceInfo]) -> Result<std::sync::Arc<Self>, StoreError> {
        self.referenced(project).ok_or_else(|| {
            let r = refs.iter().find(|r| r.project == project);
            StoreError::Reference(ReferenceError::Missing {
                project,
                recorded: r.map(|r| r.recorded.clone()).unwrap_or_default(),
                looked: r.map(|r| r.looked.clone()).unwrap_or_default(),
            })
        })
    }

    /// Name the copy of `project` holding `runs` laid beside this project's file.
    fn absorb(&self, project: ProjectId, runs: &BTreeSet<RunId>) -> Result<(), StoreError> {
        let call = CallOwned::Absorb(AbsorbOwned { project, runs: runs.iter().copied().collect() });
        self.inner.project.call(call)?;
        self.inner.raise();
        Ok(())
    }
}

/// Refused for the first project not found.
fn refuse_missing(refs: &[ReferenceInfo]) -> Result<(), StoreError> {
    match refs.iter().find(|r| r.found.is_none()) {
        Some(r) => Err(StoreError::Reference(ReferenceError::Missing {
            project: r.project,
            recorded: r.recorded.clone(),
            looked: r.looked.clone(),
        })),
        None => Ok(()),
    }
}

/// Lay the copy of project `project`, read from `source`, holding `runs`, at `place`: staged beside it, checked, then
/// renamed over the one there. A source that writes `project` holds its writer while the copy is read.
fn lay_copy(source: &Store, project: ProjectId, runs: &BTreeSet<RunId>, place: &Path, options: &ProjectOptions) -> Result<(), StoreError> {
    let from = source.project().inner().one_file("a copy of a referenced project")?;
    let files = source.files().through();
    let state = source.project().state();
    let own = |run: &RunId| source.project().data_in(*run) == Some(project);
    for run in runs {
        match state.runs.get(run) {
            Some(r) if own(run) && r.is_closed() => {}
            Some(_) if own(run) => return Err(StoreError::Reference(ReferenceError::Open { project, run: *run })),
            _ => return Err(StoreError::Reference(ReferenceError::NotCopied { project, run: *run })),
        }
    }
    let left: Vec<RunId> = state.runs.keys().filter(|r| own(r) && !runs.contains(r)).copied().collect();
    let name = place.file_name().unwrap_or_default().to_os_string();
    let dir = place.parent().unwrap_or(Path::new("")).to_owned();
    let mut stage_name = std::ffi::OsString::from(".");
    stage_name.push(&name);
    stage_name.push(".part");
    let stage = dir.join(stage_name);
    remove_dir(&stage)?;
    std::fs::create_dir_all(&stage).map_err(io("making a copy's folder", &stage))?;
    let staged = stage.join(&name);
    if source.project().id() == project && !source.is_read_only() {
        source.project().inner().copy_without_to(&staged, &left)?;
    } else {
        crate::project::compact::copy_without(files, from, &staged, (project, options), &left)?;
    }
    copy_stream_files(&**files, &files_dir(from), &files_dir(&staged), |run| runs.contains(&run))?;
    for run in runs {
        check_copy((files, from), &staged, *run)?;
    }
    let place_files = files_dir(place);
    remove_dir(&place_files)?;
    if files_dir(&staged).exists() {
        std::fs::rename(files_dir(&staged), &place_files).map_err(io("putting a copy's stream files in place", &place_files))?;
    }
    std::fs::rename(&staged, place).map_err(io("putting a copy in place", place))?;
    remove_dir(&stage)?;
    crate::project::compact::sync_folder(&dir)
}

/// Copy the stream files of folder `from` of `files` whose run `take` takes into folder `to`; none when `from` isn't there.
fn copy_stream_files(files: &dyn StoreFiles, from: &Path, to: &Path, take: impl Fn(RunId) -> bool) -> Result<(), StoreError> {
    let entries = match files.list(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io("listing a project's stream files", from)(e)),
    };
    for entry in entries {
        let path = entry.map_err(io("listing a project's stream files", from))?;
        let Some(name) = path.file_name() else { continue };
        let run = name.to_str().and_then(|n| n.get(..2 * RunId::LEN)).and_then(parse_run_name);
        match run {
            Some(run) if files.is_file(&path) && take(run) => {
                std::fs::create_dir_all(to).map_err(io("making a project's folder", to))?;
                files.fetch(&path, &to.join(name)).map_err(io("copying a stream file", &path))?;
            }
            // a track's folder of piece files
            Some(run) if files.is_dir(&path) && take(run) => {
                let to = to.join(name);
                std::fs::create_dir_all(&to).map_err(io("making a track's folder", &to))?;
                for (seq, piece) in crate::track_folder::piece_paths(files, &path)? {
                    let copy = to.join(ww_tape_fs::chain::piece_name(seq as u64));
                    files.fetch(&piece, &copy).map_err(io("copying a piece file", &piece))?;
                }
            }
            // the copies' folder, and files of no run
            _ => {}
        }
    }
    Ok(())
}

/// Refused unless every track of run `run` in the project file at `copy` hashes as in the one at `from` of `files`.
fn check_copy((files, from): (&Arc<dyn StoreFiles>, &Path), copy: &Path, run: RunId) -> Result<(), StoreError> {
    let a = RunReader::open_in(files, from, run, ReadMode::Prefix)?;
    let b = RunReader::open(copy, run, ReadMode::Prefix)?;
    let tracks =
        |r: &RunReader| -> BTreeSet<TrackId> { r.manifest.values().flatten().copied().chain(r.events.tracks().map(|(t, _)| t)).collect() };
    for track in tracks(&a).union(&tracks(&b)) {
        if a.track_digest(*track)? != b.track_digest(*track)? {
            return Err(StoreError::Reference(ReferenceError::CopyHash { run, track: *track }));
        }
    }
    Ok(())
}

/// Refused unless the project file at `at` is project `project` as `source` reads it or grown since: its entries
/// begin with the source's, and runs `runs` hash alike ([ReferenceError::Diverged]).
fn same_project(source: &Store, at: &Path, project: ProjectId, runs: &BTreeSet<RunId>) -> Result<(), StoreError> {
    let from = source.project().inner().one_file("a transfer")?;
    let files = source.files().through();
    let diverged = StoreError::Reference(ReferenceError::Diverged { project });
    if !crate::project::entry_digests(&FileSystem::shared(), at)?.starts_with(&crate::project::entry_digests(files, from)?) {
        return Err(diverged);
    }
    for run in runs {
        match check_copy((files, from), at, *run) {
            Err(StoreError::Reference(ReferenceError::CopyHash { .. })) => return Err(diverged),
            other => other?,
        }
    }
    Ok(())
}

/// Path `to` as a reference records it from folder `folder`: relative, `/`-separated, when it lies in it, else whole.
pub(crate) fn relative(folder: &Path, to: &Path) -> String {
    match to.strip_prefix(folder) {
        Ok(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
        Err(_) => to.display().to_string(),
    }
}

/// Remove folder `dir` and what it holds, if it is there.
fn remove_dir(dir: &Path) -> Result<(), StoreError> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io("removing a folder", dir)(e)),
        _ => Ok(()),
    }
}
