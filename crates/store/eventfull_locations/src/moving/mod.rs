//! Moving a project to another location, crash-safe: the source or the copy stays whole after every step.

mod files;
mod lock;
mod record;
mod recover;
mod watch;

use std::io;
use std::path::{Component, Path, PathBuf};

use eventfull_core::ProjectId;
use eventfull_store::{Follow, KnownNeeds, MissingReferences, ProjectFile, Store, StoreOptions};
use exact_units::Bytes;

pub use self::files::MOVE_FILES_MAX;
use self::files::{
    chunk_buffer, copy_file, files_of, in_dir, make_dir, modified, read_back, remove_any, remove_if_empty, rename, sync_dir,
};
pub use self::lock::ProjectLock;
pub use self::record::{MoveRecord, MovedFile, Placing, Sha256};
pub use self::recover::{KeptBecause, LEFTOVER_DEPTH_DEFAULT, LEFTOVER_ENTRIES_MAX, Leftover, Recovered};
pub use self::watch::{MoveProgress, MoveSnapshot, MoveStep, MoveWatch};
use crate::{App, Differ, Error, Location, LocationId, Locations, MoveError, Refusal, free_bytes};

/// The folder in a location's root where a move stages its copy and its trash.
pub(crate) const PARTIAL_DIR: &str = ".partial";
/// The name a staged copy starts with in `.partial/`.
pub(crate) const STAGED_PREFIX: &str = "move-";
/// The name a source being removed starts with in `.partial/`.
pub(crate) const TRASH_PREFIX: &str = "trash-";
/// The name a probe of renames starts with in `.partial/`.
pub(crate) const PROBE_PREFIX: &str = "probe-";
/// A project file's extension.
const PROJECT_EXTENSION: &str = "wwt";
/// The end of a project file's folder of files: `<name>.files`.
const FILES_SUFFIX: &str = ".files";

/// A project in a location.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Project {
    /// The location that holds it.
    pub location: LocationId,
    /// Its path in the location's folder: of its folder ([`ProjectShape::Folder`]), or of its project file
    /// ([`ProjectShape::File`]).
    pub path: PathBuf,
    /// How its files lie.
    pub shape: ProjectShape,
}

/// How a project's files lie in its location.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProjectShape {
    /// A folder that holds the project file and everything else of the project, as Zyablik keeps a broadcast's.
    Folder {
        /// The project file's path in the folder.
        file: PathBuf,
    },
    /// A project file `<name>.wwt` with its folder of files `<name>.files` beside it, which may be absent.
    File,
}

/// Whether a move takes the project from this app's location or copies it from another library's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveKind {
    /// A move between this app's locations: the source goes once the copy is placed.
    Move,
    /// A copy from another library's location ([`Locations::plan_copy`]): the source stays.
    Copy,
}

/// A move, as the app's records hear of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// The project's id.
    pub id: ProjectId,
    /// Where it was.
    pub source: Project,
    /// Where it is now.
    pub copy: Project,
    /// A move, or a copy from another library.
    pub kind: MoveKind,
}

/// Which of a move's projects the app's record names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// The source.
    Source,
    /// The copy.
    Copy,
    /// A project in a third location.
    Elsewhere,
    /// None: the app has no record of the project.
    Nothing,
}

/// The app's records of where its projects are, which a move switches to its copy.
pub trait MoveRecords {
    /// Which of `moved`'s projects the record names.
    ///
    /// # Errors
    ///
    /// The app's error of reading its record, as [`Error::Record`].
    fn recorded(&self, moved: &Moved) -> Result<Recorded, Error>;

    /// Makes the record name `moved`'s copy, in one step that a crash leaves done or not done.
    ///
    /// # Errors
    ///
    /// The app's error of writing its record, as [`Error::Record`]; the move then takes its copy back.
    fn switch(&self, moved: &Moved) -> Result<(), Error>;
}

/// The records of an app that keeps none.
///
/// Such an app finds a project by its id wherever it lies ([`LocationsFinder`](crate::LocationsFinder)). A moved
/// source counts as recorded until it is removed, a copy from another library as recorded once placed.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRecords;

impl MoveRecords for NoRecords {
    fn recorded(&self, moved: &Moved) -> Result<Recorded, Error> {
        Ok(match moved.kind {
            MoveKind::Move => Recorded::Source,
            MoveKind::Copy => Recorded::Copy,
        })
    }

    fn switch(&self, _moved: &Moved) -> Result<(), Error> {
        Ok(())
    }
}

/// Where a project's files lie on disk.
#[derive(Debug, Clone)]
pub(crate) struct Side {
    /// The location's folder.
    pub(crate) root: PathBuf,
    /// The project's path in the location, parts joined by `/`.
    pub(crate) path: String,
    /// The folder the project's files are listed in: the project's folder, or the folder of its project file.
    pub(crate) dir: PathBuf,
    /// The project file's path in `dir`.
    pub(crate) file: String,
    /// The project file and its folder of files in `dir`, for [`ProjectShape::File`].
    pub(crate) tops: Option<[String; 2]>,
    /// The move file's path in `dir`.
    pub(crate) skip: String,
}

impl Side {
    /// Where `project`'s files lie in the location folder `root`, for `app`.
    pub(crate) fn of(app: &App, root: &Path, project: &Project) -> Result<Self, Error> {
        let bad = || Error::Move(MoveError::BadPath { path: project.path.clone() });
        let path = relative_text(&project.path).ok_or_else(bad)?;
        match &project.shape {
            ProjectShape::Folder { file } => {
                let file = relative_text(file).ok_or_else(|| Error::Move(MoveError::BadPath { path: file.clone() }))?;
                Ok(Self {
                    dir: in_dir(root, &path),
                    root: root.to_owned(),
                    path,
                    file,
                    tops: None,
                    skip: app.move_file.to_owned(),
                })
            }
            ProjectShape::File => {
                let (parent, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(p, n)| (p, n));
                let stem = name.strip_suffix(PROJECT_EXTENSION).and_then(|s| s.strip_suffix('.')).filter(|s| !s.is_empty());
                let stem = stem.ok_or_else(bad)?;
                let files = format!("{stem}{FILES_SUFFIX}");
                Ok(Self {
                    dir: in_dir(root, parent),
                    root: root.to_owned(),
                    skip: format!("{files}/{}", app.move_file),
                    file: name.to_owned(),
                    tops: Some([name.to_owned(), files]),
                    path,
                })
            }
        }
    }

    /// The project's name: its folder's name, or its project file's name without `.wwt`.
    pub(crate) fn name(&self) -> &str {
        match &self.tops {
            None => self.path.rsplit('/').next().unwrap_or(&self.path),
            Some([_, files]) => files.strip_suffix(FILES_SUFFIX).unwrap_or(files),
        }
    }

    /// The project file.
    pub(crate) fn file_path(&self) -> PathBuf {
        in_dir(&self.dir, &self.file)
    }

    /// The folder the move file lies in: the project's folder, or its folder of files.
    pub(crate) fn container(&self) -> PathBuf {
        match &self.tops {
            None => self.dir.clone(),
            Some([_, files]) => self.dir.join(files),
        }
    }

    /// The move file.
    pub(crate) fn move_file(&self) -> PathBuf {
        in_dir(&self.dir, &self.skip)
    }

    /// The first of the project's names that is taken on disk.
    fn taken(&self) -> Option<PathBuf> {
        let names = match &self.tops {
            None => vec![self.dir.clone()],
            Some(tops) => tops.iter().map(|t| self.dir.join(t)).collect(),
        };
        names.into_iter().find(|p| std::fs::symlink_metadata(p).is_ok())
    }

    /// Makes the folder the project's names go in.
    fn make_parent(&self) -> Result<(), Error> {
        match (&self.tops, self.dir.parent()) {
            (None, Some(parent)) => make_dir(parent),
            (None, None) => Ok(()),
            (Some(_), _) => make_dir(&self.dir),
        }
    }

    /// Whether any of the project's names is on disk.
    pub(crate) fn present(&self) -> bool {
        self.taken().is_some()
    }

    /// The path in `to` of the file at `path` here: the project file and the folder of files take `to`'s names.
    fn map(&self, path: &str, to: &Self) -> String {
        if path == self.file {
            return to.file.clone();
        }
        if let (Some([_, here]), Some([_, there])) = (&self.tops, &to.tops)
            && let Some(rest) = path.strip_prefix(here.as_str()).and_then(|r| r.strip_prefix('/'))
        {
            return format!("{there}/{rest}");
        }
        path.to_owned()
    }
}

/// The path `path` as text, parts joined by `/`: none for a path that is empty, absolute, has `.` or `..` among its
/// parts, or is no text.
fn relative_text(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A fresh tag for a name in `.partial/`: 8 random hex digits.
fn tag() -> String {
    let [a, b, c, d, ..] = LocationId::new_random().bytes();
    format!("{:08x}", u32::from_le_bytes([a, b, c, d]))
}

/// A planned move of a project to another location, holding the project's lock until it ends or is dropped.
///
/// [`ProjectMove::run`] takes its steps ([`MoveStep`]):
///
/// 1. *Held*: the project file is locked ([`ProjectLock`]), so no writer opens it until the move ends.
/// 2. *Copied*: on one file system the move file is written into the project; else every file is copied into the
///    target's `.partial/` and synced, hashed with SHA-256 on the way.
/// 3. *Verified*: every copy is read back past the page cache and has its source's hash, the copy lists the source's
///    files, its project file has the source's [`ProjectId`] and opens.
/// 4. *Placed*: the move file ([`MoveRecord`]) is in the copy, and the copy is renamed to its place. On one file
///    system the project itself is renamed there.
/// 5. *Switched*: the app's record names the copy ([`MoveRecords::switch`]).
/// 6. *Removed*: the source is renamed into its location's `.partial/` and removed there.
/// 7. *Done*: the move file is removed.
///
/// A crash at any step leaves the source or the copy whole, with a move file in the copy from step 4 on;
/// [`Locations::recover_moves`] ends the move or takes it back. A cancel stops the move before step 4 and leaves the
/// source as it was.
#[derive(Debug)]
pub struct ProjectMove {
    kind: MoveKind,
    id: ProjectId,
    source: Project,
    target: Project,
    from: Location,
    to: Location,
    here: Side,
    there: Side,
    files: Vec<(String, Bytes<u64>)>,
    total: Bytes<u64>,
    room_checked: bool,
    app: App,
    lock: Option<ProjectLock>,
}

impl Locations {
    /// Plans the move of `project` to the location `to`, at the same path there, and takes the project's lock.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoSuch`] for a location this PC has not seen, [`Error::Offline`] for one offline,
    /// [`MoveError::Here`] for the location the project is in, [`MoveError::Taken`] for a path taken in `to`,
    /// [`MoveError::Unfinished`] for a project holding a move file, [`MoveError::Busy`] while a writer has it open,
    /// [`MoveError::NotAProject`], [`MoveError::BadPath`], [`MoveError::NotPlain`], [`MoveError::TooMany`],
    /// [`Refusal::Full`] for a target without room for the project and the free space to leave.
    pub fn plan_move(&self, project: &Project, to: LocationId) -> Result<ProjectMove, Error> {
        let from = self.location(project.location).ok_or(Refusal::NoSuch { id: project.location })?;
        let to = self.location(to).ok_or(Refusal::NoSuch { id: to })?;
        if from.id == to.id {
            return Err(MoveError::Here { name: to.name }.into());
        }
        self.writable(&from)?;
        let target = Project { location: to.id, ..project.clone() };
        let (here, there) = (Side::of(self.app(), &from.root, project)?, Side::of(self.app(), &to.root, &target)?);
        let lock = ProjectLock::take(&here.file_path())?;
        self.plan(MoveKind::Move, (from, to), (project.clone(), target), (here, there), Some(lock))
    }

    /// Whether `project` may move to the location `to` now: [`Locations::plan_move`] without keeping the plan.
    ///
    /// # Errors
    ///
    /// Those of [`Locations::plan_move`].
    pub fn check_move(&self, project: &Project, to: LocationId) -> Result<(), Error> {
        self.plan_move(project, to).map(drop)
    }

    /// Plans a copy of `source`, a project in another library's location `from`, to `target` in one of these
    /// locations. The copy may take another name: a project file `<old>.wwt` and its `<old>.files` become the target's
    /// names, as does a folder's project file. No lock is taken, and the source stays where it is.
    ///
    /// # Errors
    ///
    /// Those of [`Locations::plan_move`] beside [`MoveError::Here`] and [`MoveError::Busy`]; [`MoveError::BadPath`]
    /// also for a target of another shape than the source.
    ///
    /// # Panics
    ///
    /// When `source` is not in `from`.
    pub fn plan_copy(&self, from: &Location, source: &Project, target: &Project) -> Result<ProjectMove, Error> {
        assert_eq!(source.location, from.id, "the source of a copy is in the location given with it");
        let to = self.location(target.location).ok_or(Refusal::NoSuch { id: target.location })?;
        if matches!(source.shape, ProjectShape::Folder { .. }) != matches!(target.shape, ProjectShape::Folder { .. }) {
            return Err(MoveError::BadPath { path: target.path.clone() }.into());
        }
        let (here, there) = (Side::of(self.app(), &from.root, source)?, Side::of(self.app(), &to.root, target)?);
        self.plan(MoveKind::Copy, (from.clone(), to), (source.clone(), target.clone()), (here, there), None)
    }

    /// Checks and lists a move or copy whose sides are resolved.
    fn plan(
        &self,
        kind: MoveKind,
        (from, to): (Location, Location),
        (source, target): (Project, Project),
        (here, there): (Side, Side),
        lock: Option<ProjectLock>,
    ) -> Result<ProjectMove, Error> {
        self.writable(&to)?;
        if let Some(taken) = there.taken() {
            return Err(MoveError::Taken { path: taken }.into());
        }
        if here.move_file().is_file() {
            return Err(MoveError::Unfinished { path: here.move_file() }.into());
        }
        let file = here.file_path();
        let id = ProjectFile::read_id(&file).map_err(|source| MoveError::NotAProject { path: file, source: Box::new(source) })?;
        let files = files_of(&here.dir, here.tops.as_ref(), &here.skip)?;
        let mapped: Vec<_> = files.iter().map(|(path, _)| here.map(path, &there)).collect();
        if mapped
            .iter()
            .enumerate()
            .any(|(i, path)| mapped.get(..i).is_some_and(|before| before.contains(path)))
        {
            return Err(MoveError::BadPath { path: target.path }.into());
        }
        let total = Bytes::new(files.iter().map(|(_, size)| size.get()).sum());
        let mut planned = ProjectMove {
            kind,
            id,
            source,
            target,
            from,
            to,
            here,
            there,
            files,
            total,
            room_checked: false,
            app: *self.app(),
            lock,
        };
        if !same_device(&planned.from.root, &planned.to.root) {
            planned.room(self)?;
        }
        Ok(planned)
    }
}

/// Whether the folders `a` and `b` are on one file system, where a rename may move a project.
#[cfg(unix)]
fn same_device(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Elsewhere the device is not told: every move checks its room before it copies.
#[cfg(not(unix))]
fn same_device(_a: &Path, _b: &Path) -> bool {
    false
}

impl ProjectMove {
    /// The project where it is.
    pub fn source(&self) -> &Project {
        &self.source
    }

    /// The project where it goes.
    pub fn target(&self) -> &Project {
        &self.target
    }

    /// A move, or a copy from another library.
    pub fn kind(&self) -> MoveKind {
        self.kind
    }

    /// The project's id.
    pub fn id(&self) -> ProjectId {
        self.id
    }

    /// The bytes of the project's files.
    pub fn total(&self) -> Bytes<u64> {
        self.total
    }

    /// The move as the app's records hear of it.
    fn moved(&self) -> Moved {
        Moved {
            id: self.id,
            source: self.source.clone(),
            copy: self.target.clone(),
            kind: self.kind,
        }
    }

    /// Refuses a target without room for the project and the free space to leave.
    fn room(&mut self, locations: &Locations) -> Result<(), Error> {
        let free = free_bytes(&self.to.root).map_err(|source| Error::Io { path: self.to.root.clone(), source })?;
        let min = Bytes::new(locations.free_min().get().saturating_add(self.total.get()));
        if free < min {
            return Err(Refusal::Full { name: self.to.name.clone(), free, min }.into());
        }
        self.room_checked = true;
        Ok(())
    }

    /// Moves the project, telling `watch` each step and asking it whether to stop, and switches `records` to the copy
    /// once placed. Answers the project where it is now.
    ///
    /// # Errors
    ///
    /// [`MoveError::Cancelled`] when `watch` asks to stop before the copy is placed, [`MoveError::Differs`] and
    /// [`MoveError::NotTheProject`] for a copy unlike its source, [`Error::Offline`] for a location gone offline,
    /// the error of `records`, and those of the files. Before the copy is placed, an error leaves the source as it was
    /// and no copy; once placed, an error leaves the move for [`Locations::recover_moves`] to end.
    pub fn run(mut self, locations: &Locations, watch: &mut dyn MoveWatch, records: &dyn MoveRecords) -> Result<Project, Error> {
        if self.lock.is_some() {
            watch.taken(MoveStep::Held);
        }
        let renamed = self.kind == MoveKind::Move && self.renames()?;
        if !renamed && !self.room_checked {
            self.room(locations)?;
        }
        if renamed {
            self.rename_in(locations, watch)?;
        } else {
            self.copy_in(locations, watch)?;
        }
        watch.taken(MoveStep::Placed);
        let moved = self.moved();
        if let Err(e) = records.switch(&moved) {
            self.unplace(renamed)?;
            return Err(e);
        }
        watch.taken(MoveStep::Switched);
        if self.kind == MoveKind::Move {
            if !renamed {
                locations.writable(&self.from)?;
                trash(&self.here)?;
            }
            watch.taken(MoveStep::Removed);
        }
        drop(self.lock.take());
        end_move(&self.there)?;
        watch.taken(MoveStep::Done);
        Ok(self.target)
    }

    /// Whether a rename moves the project: a probe file renamed from the source's `.partial/` into the target's.
    fn renames(&self) -> Result<bool, Error> {
        if cfg!(not(unix)) && self.here.tops.is_none() {
            // a folder that holds an open file is not renamed on Windows
            return Ok(false);
        }
        let name = format!("{PROBE_PREFIX}{}", tag());
        let (from, to) = (self.here.root.join(PARTIAL_DIR), self.there.root.join(PARTIAL_DIR));
        make_dir(&from)?;
        make_dir(&to)?;
        let (probe, moved) = (from.join(&name), to.join(&name));
        std::fs::File::create_new(&probe).map_err(|source| Error::Io { path: probe.clone(), source })?;
        match std::fs::rename(&probe, &moved) {
            Ok(()) => remove_any(&moved).map(|()| true),
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => remove_any(&probe).map(|()| false),
            Err(source) => {
                remove_any(&probe)?;
                Err(Error::Io { path: moved, source })
            }
        }
    }

    /// The move file this move writes.
    fn record(&self, placing: Placing, files: Vec<MovedFile>) -> MoveRecord {
        let name = self.there.name().to_owned();
        let default_file = format!("{name}.{PROJECT_EXTENSION}");
        MoveRecord {
            file: (self.there.tops.is_none() && self.there.file != default_file).then(|| self.there.file.clone()),
            name,
            from: self.from.id,
            placing,
            file_shape: self.there.tops.is_some(),
            source: (self.here.path != self.there.path).then(|| self.here.path.clone()),
            copy: self.kind == MoveKind::Copy,
            files,
        }
    }

    /// Steps 2 to 4 on one file system: the move file into the source, then the project renamed into place.
    fn rename_in(&self, locations: &Locations, watch: &mut dyn MoveWatch) -> Result<(), Error> {
        let mut files = Vec::with_capacity(self.files.len());
        for (path, size) in &self.files {
            let modified = modified(&in_dir(&self.here.dir, path))?;
            files.push(MovedFile { path: path.clone(), size: *size, modified, sha256: None });
        }
        let container = self.here.container();
        make_dir(&container)?;
        self.record(Placing::Renamed, files).write(&self.app, &self.here.move_file())?;
        let placed = (|| {
            watch.bytes(self.total, self.total);
            watch.taken(MoveStep::Copied);
            watch.taken(MoveStep::Verified);
            if watch.cancelled() {
                return Err(MoveError::Cancelled.into());
            }
            locations.writable(&self.to)?;
            if let Some(taken) = self.there.taken() {
                return Err(MoveError::Taken { path: taken }.into());
            }
            self.there.make_parent()?;
            if self.here.tops.is_some() {
                rename(&container, &self.there.container())?;
                rename(&self.here.file_path(), &self.there.file_path())
            } else {
                rename(&self.here.dir, &self.there.dir)
            }
        })();
        if placed.is_err() && !self.there.present() {
            // not placed: the source is whole, only its move file goes
            end_move(&self.here)?;
        }
        placed
    }

    /// Steps 2 to 4 across file systems: the files copied into the target's `.partial/`, read back, checked and
    /// placed.
    fn copy_in(&self, locations: &Locations, watch: &mut dyn MoveWatch) -> Result<(), Error> {
        let partial = self.there.root.join(PARTIAL_DIR);
        let staged = partial.join(format!("{STAGED_PREFIX}{}-{}", self.there.name(), tag()));
        make_dir(&staged)?;
        let placed = self.stage(&staged, watch).and_then(|files| {
            if watch.cancelled() {
                return Err(MoveError::Cancelled.into());
            }
            let staged_side = Side { dir: staged.clone(), ..self.there.clone() };
            make_dir(&staged_side.container())?;
            self.record(Placing::Copied, files).write(&self.app, &staged_side.move_file())?;
            locations.writable(&self.to)?;
            self.place(&staged_side)
        });
        if placed.is_err() && !self.there.present() {
            remove_any(&staged)?;
        }
        placed
    }

    /// Copies the files into `staged`, reads them back and checks the copy; answers the files for the move file.
    fn stage(&self, staged: &Path, watch: &mut dyn MoveWatch) -> Result<Vec<MovedFile>, Error> {
        let mut buffer = chunk_buffer();
        let mut moved = Vec::with_capacity(self.files.len());
        let mut done = 0u64;
        let mut made = std::collections::BTreeSet::new();
        for (path, size) in &self.files {
            let (from, to) = (in_dir(&self.here.dir, path), in_dir(staged, &self.here.map(path, &self.there)));
            if let Some(parent) = to.parent().filter(|p| !made.contains(*p)) {
                make_dir(parent)?;
                made.insert(parent.to_owned());
            }
            let mut through = |n: u64| {
                done += n;
                watch.bytes(Bytes::new(done), self.total);
                watch.cancelled()
            };
            let (copied, sha256) = copy_file(&from, &to, &mut buffer, &mut through)?;
            if copied != *size {
                return Err(MoveError::Differs { path: from, why: Differ::Size }.into());
            }
            moved.push(MovedFile {
                path: path.clone(),
                size: *size,
                modified: modified(&from)?,
                sha256: Some(sha256),
            });
        }
        for dir in made.iter().rev() {
            sync_dir(dir)?;
        }
        watch.taken(MoveStep::Copied);
        let mut done = 0u64;
        for file in &moved {
            let path = in_dir(staged, &self.here.map(&file.path, &self.there));
            let mut through = |n: u64| {
                done += n;
                watch.bytes(Bytes::new(done), self.total);
                watch.cancelled()
            };
            let (sha256, size) = read_back(&path, &mut buffer, &mut through)?;
            if size != file.size {
                return Err(MoveError::Differs { path, why: Differ::Size }.into());
            }
            if Some(sha256) != file.sha256 {
                return Err(MoveError::Differs { path, why: Differ::Hash }.into());
            }
        }
        self.check_copy(staged)?;
        watch.taken(MoveStep::Verified);
        Ok(moved)
    }

    /// Checks the copy in `staged`: it lists the source's files, and its project file is the source's project and
    /// opens.
    fn check_copy(&self, staged: &Path) -> Result<(), Error> {
        let staged_side = Side { dir: staged.to_owned(), ..self.there.clone() };
        let listed = files_of(staged, staged_side.tops.as_ref(), &staged_side.skip)?;
        let mut expected: Vec<_> = self.files.iter().map(|(path, size)| (self.here.map(path, &self.there), *size)).collect();
        expected.sort();
        if listed != expected {
            return Err(MoveError::Differs { path: staged.to_owned(), why: Differ::Listing }.into());
        }
        let file = staged_side.file_path();
        let found =
            ProjectFile::read_id(&file).map_err(|source| MoveError::NotAProject { path: file.clone(), source: Box::new(source) })?;
        if found != self.id {
            return Err(MoveError::NotTheProject { path: file, expected: self.id, found }.into());
        }
        let mut options = StoreOptions {
            missing_references: MissingReferences::Listed,
            ..StoreOptions::deterministic()
        };
        // moved whole, none of its data shown
        options.project.needs_known = KnownNeeds::All;
        Store::open_read(&file, options, Follow::OnRefresh)
            .map_err(|source| MoveError::NotAProject { path: file, source: Box::new(source) })?;
        Ok(())
    }

    /// Renames the staged copy to its place: a folder at once; a project file's folder of files first, then the
    /// project file.
    fn place(&self, staged: &Side) -> Result<(), Error> {
        if let Some(taken) = self.there.taken() {
            return Err(MoveError::Taken { path: taken }.into());
        }
        self.there.make_parent()?;
        if self.there.tops.is_none() {
            return rename(&staged.dir, &self.there.dir);
        }
        rename(&staged.container(), &self.there.container())?;
        rename(&staged.file_path(), &self.there.file_path())?;
        remove_if_empty(&staged.dir)
    }

    /// Takes a placed copy back after its record could not switch: renamed back to the source, or removed.
    fn unplace(&self, renamed: bool) -> Result<(), Error> {
        if !renamed {
            return trash(&self.there);
        }
        if self.here.tops.is_some() {
            rename(&self.there.file_path(), &self.here.file_path())?;
            rename(&self.there.container(), &self.here.container())?;
        } else {
            rename(&self.there.dir, &self.here.dir)?;
        }
        end_move(&self.here)
    }
}

/// Removes the project at `side`: renamed into its location's `.partial/` first, so its place never holds part of a
/// project, the project file before its folder of files, then removed there.
pub(crate) fn trash(side: &Side) -> Result<(), Error> {
    let partial = side.root.join(PARTIAL_DIR);
    make_dir(&partial)?;
    let trash = partial.join(format!("{TRASH_PREFIX}{}-{}", side.name(), tag()));
    let names = match &side.tops {
        None => vec![(side.dir.clone(), trash.clone())],
        Some(tops) => {
            make_dir(&trash)?;
            tops.iter().map(|top| (side.dir.join(top), trash.join(top))).collect()
        }
    };
    for (from, to) in names {
        match std::fs::rename(&from, &to) {
            Ok(()) => files::sync_parent(&from)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            // a project on another file system than its location's root: removed where it is
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => remove_any(&from)?,
            Err(source) => return Err(Error::Io { path: from, source }),
        }
    }
    remove_any(&trash)
}

/// Ends the move of the project at `side`: removes its move file, and a folder of files that held only it.
pub(crate) fn end_move(side: &Side) -> Result<(), Error> {
    let path = side.move_file();
    match std::fs::remove_file(&path) {
        Ok(()) => files::sync_parent(&path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(Error::Io { path, source }),
    }
    if side.tops.is_some() {
        remove_if_empty(&side.container())?;
    }
    Ok(())
}
