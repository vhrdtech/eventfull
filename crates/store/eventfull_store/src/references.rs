//! Other projects a project shows runs of: the project it rests on and those it references
//! ([Reference](eventfull_core::Reference)), found at open and opened to read.
//!
//! A project referenced is looked for, in order, at the path its newest reference recorded (relative to the folder of
//! the project that references it), through the host's [Finder], then among the files in that folder, in the
//! project's folder of files ([files_dir](crate::layout::files_dir)) and in the folders of the projects found so far. A file is taken only when its first piece names the
//! project. Each project is opened once per open, read only, with its own references beneath it: a project two
//! others reference is one store. A project that is not found refuses the open ([ReferenceError::Missing]), or is
//! listed as missing in [Store::references] with [MissingReferences::Listed]; its layers are marked missing.
//!
//! A project whose copy a project resolved lays beside its file ([Store::self_contain]) is looked for in that copy
//! first; a run of it the copy doesn't hold is refused ([ReferenceError::NotCopied]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ProjectId, ProjectModel, RunId, TrackId};

use crate::error::StoreError;
use crate::files::StoreFiles;
use crate::files::away::met;
use crate::project::Resolve;
use crate::store::{Follow, Store, StoreOptions};
use crate::sync::Mutex;

/// Most projects one open resolves by default, at every depth ([StoreOptions::references_max]).
pub const REFERENCES_MAX_DEFAULT: usize = 256;

/// Most files a search by project id reads the first piece of in one folder.
pub const SEARCH_FILES_MAX: usize = 4096;

/// The host's way to find a referenced project: a library, a catalogue, stores it holds open.
pub trait Finder: Send + Sync + core::fmt::Debug {
    /// Where project `project` is; `recorded` is the path its newest reference recorded, empty for a base.
    fn find(&self, project: ProjectId, recorded: &str) -> Found;
}

/// What a [Finder] found.
#[derive(Debug)]
pub enum Found {
    /// The project's file.
    Path(PathBuf),
    /// The project open already.
    Store(Arc<Store>),
    /// Nothing: the search goes on by project id.
    Missing,
}

/// What an open does with a referenced project it doesn't find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingReferences {
    /// The open is refused ([ReferenceError::Missing]).
    #[default]
    Refuse,
    /// The open goes on: the project is listed as missing ([Store::references]) and its layers are marked missing.
    Listed,
}

/// A place a search for a referenced project looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Looked {
    /// The file looked at.
    pub path: PathBuf,
    /// What was there.
    pub held: Held,
}

/// What a file a search looked at held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// No file.
    Nothing,
    /// Another project.
    Other(ProjectId),
    /// A file that doesn't read as a project, and why.
    Unreadable(String),
    /// A folder searched: the other projects' files in it.
    Folder { projects: Vec<ProjectId> },
}

/// Why references could not be resolved or copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceError {
    /// Project `project` was not found: the path its reference recorded and every place looked at.
    Missing {
        project: ProjectId,
        recorded: String,
        looked: Vec<Looked>,
    },
    /// The references lead back to a project on their own path, `chain` from the open project on.
    Cycle { chain: Vec<ProjectId> },
    /// More than `max` projects to resolve ([StoreOptions::references_max]).
    TooMany { max: usize },
    /// A transfer's target holds project `project` with entries that differ from the source's.
    Diverged { project: ProjectId },
    /// A copy of track `track` of run `run` hashes otherwise than its source.
    CopyHash { run: RunId, track: TrackId },
    /// Run `run` of project `project` is read from a copy that doesn't hold it ([Store::self_contain]).
    NotCopied { project: ProjectId, run: RunId },
    /// Run `run` of project `project` is not closed: a copy takes closed runs only.
    Open { project: ProjectId, run: RunId },
}

impl core::fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Missing { project, recorded, looked } => {
                write!(f, "referenced project {project:?} not found")?;
                if !recorded.is_empty() {
                    write!(f, " (recorded at {recorded})")?;
                }
                for l in looked {
                    write!(f, "; looked at {}: {:?}", l.path.display(), l.held)?;
                }
                write!(f, "; MissingReferences::Listed opens it with its layers marked missing")
            }
            Self::Cycle { chain } => write!(f, "references lead back to a project on their own path: {chain:?}"),
            Self::TooMany { max } => write!(f, "more than {max} referenced projects to resolve"),
            Self::Diverged { project } => write!(f, "the target holds project {project:?} with other entries"),
            Self::CopyHash { run, track } => write!(f, "the copy of track {track:?} of run {run:?} hashes otherwise than its source"),
            Self::NotCopied { project, run } => write!(f, "run {run:?} of project {project:?} is not in the copy it is read from"),
            Self::Open { project, run } => write!(f, "run {run:?} of project {project:?} is open: only closed runs are copied"),
        }
    }
}

/// A project an open resolved, at any depth ([Store::references]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceInfo {
    /// The project referenced.
    pub project: ProjectId,
    /// The project whose reference names it.
    pub by: ProjectId,
    /// The path that reference recorded, relative to the folder of `by`; empty for a base.
    pub recorded: String,
    /// Where it was found; None when it is missing.
    pub found: Option<PathBuf>,
    /// Found as a copy beside a project's file ([Store::self_contain]): its runs the copy doesn't hold don't read.
    pub copy: bool,
    /// Referenced whole, not only by puts.
    pub whole: bool,
    /// 1 for a project the open project references, 2 for one of those references, and so on.
    pub depth: usize,
    /// Every place looked at before it was found, or all of them when it is missing.
    pub looked: Vec<Looked>,
}

/// The projects one open resolved, shared by the stores it opened for them.
#[derive(Debug)]
pub(crate) struct Registry {
    options: StoreOptions,
    follow: Follow,
    state: Mutex<RegistryState>,
}

#[derive(Debug, Default)]
struct RegistryState {
    stores: BTreeMap<ProjectId, Arc<Store>>,
    /// Where each project was found or looked for
    found: BTreeMap<ProjectId, Where>,
    /// The folders of the projects found: a search by id looks there
    folders: Vec<PathBuf>,
    /// The copies the projects opened lay beside them, by the folder they lie in (the open project's first): the runs
    /// each copy holds
    copies: Vec<(PathBuf, BTreeMap<ProjectId, BTreeSet<RunId>>)>,
}

/// Where a project was found or looked for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Where {
    pub(crate) path: Option<PathBuf>,
    pub(crate) looked: Vec<Looked>,
    pub(crate) copy: bool,
}

impl Registry {
    /// A registry for an open with `options`, its referenced projects followed as `follow` says.
    pub(crate) fn new(options: &StoreOptions, follow: Follow) -> Arc<Self> {
        Arc::new(Self {
            options: options.clone(),
            follow,
            state: Mutex::new(options.project.marks.lock("store.references"), Default::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryState> {
        self.state.held("no panic holds the referenced projects")
    }

    /// The projects looked for and not found, those the projects found name among them.
    pub(crate) fn not_found(&self) -> Vec<ProjectId> {
        self.lock().found.iter().filter(|(_, w)| w.path.is_none()).map(|(p, _)| *p).collect()
    }

    /// Take `store`, open already, as its project.
    pub(crate) fn register(&self, store: Arc<Store>) {
        let mut s = self.lock();
        let project = store.project().id();
        let path = store.path().map(Path::to_path_buf);
        if let Some(folder) = path.as_deref().and_then(Path::parent) {
            s.folders.push(folder.to_path_buf());
        }
        s.found.insert(project, Where { path, looked: Vec::new(), copy: false });
        s.stores.insert(project, store);
    }

    /// Take the copies the project file at `path` lays beside it, if it has a folder of copies.
    pub(crate) fn take_copies(&self, path: &Path) -> Result<(), StoreError> {
        let files = crate::layout::files_dir(path);
        if !self.options.files.is_dir(&crate::layout::refs_dir(&files)) {
            return Ok(());
        }
        let copies = crate::project::copies_named(&self.options.files, path)?;
        if !copies.is_empty() {
            self.lock().copies.push((files, copies));
        }
        Ok(())
    }

    /// The store of `project`, at any depth: one this open resolved, or one a store it was given resolved.
    pub(crate) fn store(&self, project: ProjectId) -> Option<Arc<Store>> {
        let stores: Vec<Arc<Store>> = {
            let s = self.lock();
            if let Some(found) = s.stores.get(&project) {
                return Some(Arc::clone(found));
            }
            s.stores.values().cloned().collect()
        };
        // a store this open resolved shares this registry; a base it was given has its own
        stores
            .iter()
            .filter(|s| !core::ptr::eq(Arc::as_ptr(&s.inner.references), self))
            .find_map(|s| s.inner.references.store(project))
    }

    /// Every store [Self::store] finds a project in, in the order of their ids.
    pub(crate) fn stores(&self) -> BTreeMap<ProjectId, Arc<Store>> {
        let mut all = self.lock().stores.clone();
        let given: Vec<Arc<Store>> = all.values().filter(|s| !core::ptr::eq(Arc::as_ptr(&s.inner.references), self)).cloned().collect();
        for store in given {
            for (project, s) in store.inner.references.stores() {
                all.entry(project).or_insert(s);
            }
        }
        all
    }

    /// Let go of the store of `project` and where it was found: a reference to it dropped, or made at another path,
    /// resolves it anew.
    pub(crate) fn forget(&self, project: ProjectId) {
        let mut s = self.lock();
        s.found.remove(&project);
        let store = s.stores.remove(&project);
        drop(s);
        drop(store);
    }

    /// Let go of every store it holds: the open it was made for is gone.
    pub(crate) fn clear(&self) {
        let stores = core::mem::take(&mut self.lock().stores);
        drop(stores);
    }

    /// Where `project` was found and looked for, if this open resolved it.
    pub(crate) fn found(&self, project: ProjectId) -> Option<Where> {
        self.lock().found.get(&project).cloned()
    }

    /// The candidates for `project` in order, each with what it holds; the first that is the project ends the walk.
    /// Look for `project`, recorded at `recorded`, from the referencing project's folder and its folder of files.
    fn search(&self, (folder, files): (Option<&Path>, Option<&Path>), project: ProjectId, recorded: &str) -> Result<Located, Vec<Looked>> {
        let through = &*self.options.files;
        let mut looked = Vec::new();
        let take = |path: PathBuf, looked: &mut Vec<Looked>| match crate::ProjectFile::read_id_in(through, &path) {
            Ok(id) if id == project => Some(path),
            Ok(id) => {
                looked.push(Looked { path, held: Held::Other(id) });
                None
            }
            Err(e) => {
                let held = if through.exists(&path) {
                    Held::Unreadable(e.to_string())
                } else {
                    Held::Nothing
                };
                looked.push(Looked { path, held });
                None
            }
        };
        let copies: Vec<(PathBuf, BTreeSet<RunId>)> = {
            let s = self.lock();
            s.copies
                .iter()
                .filter_map(|(files, c)| Some((crate::layout::ref_file(files, project), c.get(&project)?.clone())))
                .collect()
        };
        for (path, runs) in copies {
            if let Some(p) = take(path, &mut looked) {
                return Ok(Located::Copy(p, runs, looked));
            }
        }
        if let Some(folder) = folder.filter(|_| !recorded.is_empty()) {
            let path = folder.join(recorded);
            if let Some(p) = take(path, &mut looked) {
                return Ok(Located::Path(p, looked));
            }
        }
        if let Some(finder) = &self.options.finder {
            match finder.find(project, recorded) {
                Found::Store(s) if s.project().id() == project => return Ok(Located::Store(s, looked)),
                Found::Store(s) => looked.push(Looked {
                    path: s.path().map(Path::to_path_buf).unwrap_or_default(),
                    held: Held::Other(s.project().id()),
                }),
                Found::Path(path) => {
                    if let Some(p) = take(path, &mut looked) {
                        return Ok(Located::Path(p, looked));
                    }
                }
                Found::Missing => {}
            }
        }
        let mut folders: Vec<PathBuf> = folder.into_iter().chain(files.filter(|f| through.is_dir(f))).map(Path::to_path_buf).collect();
        folders.extend(self.lock().folders.iter().cloned());
        folders.dedup();
        for dir in folders {
            let mut projects = Vec::new();
            for path in candidate_files(through, &dir) {
                if looked.iter().any(|l| l.path == path) {
                    continue;
                }
                match crate::ProjectFile::read_id_in(through, &path) {
                    Ok(id) if id == project => return Ok(Located::Path(path, looked)),
                    Ok(id) => projects.push(id),
                    // not a project file: a folder holds other files too
                    Err(_) => {}
                }
            }
            looked.push(Looked { path: dir, held: Held::Folder { projects } });
        }
        Err(looked)
    }
}

/// A referenced project found.
enum Located {
    Path(PathBuf, Vec<Looked>),
    /// A copy holding these runs.
    Copy(PathBuf, BTreeSet<RunId>, Vec<Looked>),
    Store(Arc<Store>, Vec<Looked>),
}

/// The files of folder `dir` of `files` that may be projects, by name, at most [SEARCH_FILES_MAX]: a project file's name is the
/// host's, so every file is.
fn candidate_files(files: &dyn StoreFiles, dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = files.list(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries.filter_map(Result::ok).filter(|p| files.is_file(p)).take(SEARCH_FILES_MAX).collect();
    found.sort();
    found
}

/// How one project's references are resolved: through the open's registry, from that project's folder.
#[derive(Debug)]
pub(crate) struct Resolver {
    registry: Arc<Registry>,
    /// The folder of the project resolving: the recorded paths are relative to it. None for one given as bytes: the
    /// paths it records are not looked at
    folder: Option<PathBuf>,
    /// The project's folder of other files ([files_dir](crate::layout::files_dir)): a search by id looks there too
    files: Option<PathBuf>,
    /// The projects whose references led here, from the open project on
    chain: Vec<ProjectId>,
}

impl Resolver {
    /// The resolver of the open project at `path`, the copies it lays beside it taken.
    pub(crate) fn root(registry: Arc<Registry>, path: &Path) -> Result<Arc<Self>, StoreError> {
        if registry.options.files.exists(path) {
            registry.take_copies(path)?;
        }
        Ok(Arc::new(Self {
            registry,
            folder: path.parent().map(Path::to_path_buf),
            files: Some(crate::layout::files_dir(path)),
            chain: Vec::new(),
        }))
    }

    /// The resolver of an open project made from bytes: it lies nowhere and its bytes may be anyone's, so no path it
    /// records is looked at. Only what `registry` was given finds a project.
    pub(crate) fn unplaced(registry: Arc<Registry>) -> Arc<Self> {
        Arc::new(Self { registry, folder: None, files: None, chain: Vec::new() })
    }

    /// The registry it resolves through.
    pub(crate) fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }
}

impl Resolve for Resolver {
    fn resolve(&self, of: ProjectId, project: ProjectId, recorded: &str) -> Result<Option<Arc<ProjectModel>>, StoreError> {
        let mut chain = self.chain.clone();
        chain.push(of);
        if chain.contains(&project) {
            chain.push(project);
            return Err(StoreError::Reference(ReferenceError::Cycle { chain }));
        }
        if let Some(store) = self.registry.store(project) {
            if !self.elsewhere(&store, recorded) {
                return self.understood(project, &store).map(Some);
            }
            self.registry.forget(project);
        }
        let max = self.registry.options.references_max;
        if self.registry.lock().stores.len() >= max {
            return Err(StoreError::Reference(ReferenceError::TooMany { max }));
        }
        let folders = (self.folder.as_deref(), self.files.as_deref());
        let (found, away) = met(|| self.registry.search(folders, project, recorded));
        // not found may be not here yet: it is no missing project
        if found.is_err()
            && let Some(e) = away
        {
            return Err(e);
        }
        let (store, looked, copied) = match found {
            Ok(Located::Store(store, looked)) => (store, looked, None),
            Ok(Located::Path(path, looked)) => (self.open(&path, chain, None)?, looked, None),
            Ok(Located::Copy(path, runs, looked)) => (self.open(&path, chain, Some(runs))?, looked, Some(())),
            Err(looked) => {
                self.registry
                    .lock()
                    .found
                    .insert(project, Where { path: None, looked: looked.clone(), copy: false });
                return match self.registry.options.missing_references {
                    MissingReferences::Listed => Ok(None),
                    MissingReferences::Refuse => {
                        Err(StoreError::Reference(ReferenceError::Missing { project, recorded: recorded.to_owned(), looked }))
                    }
                };
            }
        };
        let model = self.understood(project, &store)?;
        let mut s = self.registry.lock();
        if let Some(folder) = store.path().and_then(Path::parent) {
            s.folders.push(folder.to_path_buf());
        }
        let found = Where {
            path: store.path().map(Path::to_path_buf),
            looked,
            copy: copied.is_some(),
        };
        s.found.insert(project, found);
        s.stores.insert(project, store);
        Ok(Some(model))
    }

    fn blob_reader(&self, blob: &eventfull_core::BlobRef) -> Option<crate::BlobReader> {
        // let go before reading: a store asks its own references
        let stores: Vec<Arc<Store>> = self.registry.lock().stores.values().cloned().collect();
        let mut readers = stores.iter().filter_map(|s| s.blob_reader(blob).ok());
        Some(readers.next()?.or(readers))
    }
}

impl Resolver {
    /// The model of `store`, project `project`, refused for a [need](crate::needs) this open does not know: a store given to it
    /// was opened with other options.
    fn understood(&self, project: ProjectId, store: &Store) -> Result<Arc<ProjectModel>, StoreError> {
        let model = model_of(store);
        self.registry.options.project.needs_known.check_model(project, &model)?;
        Ok(model)
    }

    /// Whether the open project references `store`'s project at `recorded` and a file of that project lies there,
    /// not where `store` was opened: another copy of it, referenced in its place.
    fn elsewhere(&self, store: &Store, recorded: &str) -> bool {
        let Some(folder) = self.folder.as_deref().filter(|_| self.chain.is_empty() && !recorded.is_empty()) else {
            return false;
        };
        let path = folder.join(recorded);
        store.path().is_some_and(|p| p != path)
            && crate::ProjectFile::read_id_in(&*self.registry.options.files, &path).is_ok_and(|id| id == store.project().id())
    }

    /// Open the project at `path` to read, reached through `chain`, holding only the runs `copied` when a copy.
    fn open(&self, path: &Path, chain: Vec<ProjectId>, copied: Option<BTreeSet<RunId>>) -> Result<Arc<Store>, StoreError> {
        self.registry.take_copies(path)?;
        let resolver = Arc::new(Self {
            registry: Arc::clone(&self.registry),
            folder: path.parent().map(Path::to_path_buf),
            files: Some(crate::layout::files_dir(path)),
            chain,
        });
        let store = Store::open_referenced(path, &self.registry.options, self.registry.follow, resolver, copied)?;
        Ok(Arc::new(store))
    }
}

/// The model of `store` as it is now, with its own references beneath.
pub(crate) fn model_of(store: &Store) -> Arc<ProjectModel> {
    store.project().inner().with_model(|m| Arc::new(m.clone()))
}

/// The store a run's data is read from ([Store::source]), or a project's paths ([Store::store_of]).
#[derive(Debug)]
pub enum SourceStore<'a> {
    /// This store.
    This(&'a Store),
    /// A referenced project's store.
    Referenced(Arc<Store>),
}

impl core::ops::Deref for SourceStore<'_> {
    type Target = Store;

    fn deref(&self) -> &Store {
        match self {
            Self::This(s) => s,
            Self::Referenced(s) => s,
        }
    }
}

impl Store {
    /// The store whose files hold run `run`'s data: this one, or the store of the referenced project that holds
    /// it, at any depth. Refused for a run of a project not found ([ReferenceError::Missing]).
    pub fn source(&self, run: RunId) -> Result<SourceStore<'_>, StoreError> {
        let project = self.project();
        match project.data_in(run) {
            Some(p) if p != project.id() => self.inner.referenced_store(p).map(SourceStore::Referenced),
            _ => Ok(SourceStore::This(self)),
        }
    }

    /// The store to read what project `project` keeps under paths: this one, or the one of the base or of a project
    /// referenced at any depth ([Store::references] lists them). Paths of several projects are never merged, so a path
    /// two of them have is read from each: [Store::path_value], [Store::paths_below], [Store::path_versions] and
    /// [Store::blob_reader] of the answer tell that project's own alone. A project beneath is read only; its bytes are
    /// stored in this one ([Store::blob_writer]) before a path of this one names them. Refused for a project not
    /// referenced or not found ([ReferenceError::Missing]).
    pub fn store_of(&self, project: ProjectId) -> Result<SourceStore<'_>, StoreError> {
        if project == self.project().id() {
            return Ok(SourceStore::This(self));
        }
        self.inner.referenced_store(project).map(SourceStore::Referenced)
    }

    /// Every project this one references, at any depth, the base among them: where each was found or looked for.
    pub fn references(&self) -> Vec<ReferenceInfo> {
        let mut out = Vec::new();
        self.collect_references(1, &mut out);
        out
    }

    fn collect_references(&self, depth: usize, out: &mut Vec<ReferenceInfo>) {
        let by = self.project().id();
        let refs = self.project().inner().with_model(ProjectModel::references);
        for (project, r) in refs {
            let found = self.inner.references.found(project).unwrap_or_default();
            out.push(ReferenceInfo {
                project,
                by,
                recorded: r.path,
                found: found.path,
                copy: found.copy,
                whole: r.whole,
                depth,
                looked: found.looked,
            });
            if let Some(store) = self.inner.references.store(project) {
                store.collect_references(depth + 1, out);
            }
        }
    }

    /// Project `project` as it is, alone, read only, with its own references beneath it; None for a project not
    /// referenced at any depth, or not found. Its own references are read while this store is open.
    pub fn referenced(&self, project: ProjectId) -> Option<Arc<Self>> {
        self.inner.references.store(project)
    }

    /// Reference project `project`, whose file lies at `path` (relative to this project's folder, `/`-separated):
    /// whole, its view beneath this project's own, or only for puts from it ([Store::put_from]). Again for a project
    /// referenced already, its path and scope change and the extents it recorded stay. Refused when it is not found,
    /// as an open is.
    pub fn refer(&self, project: ProjectId, path: &str, whole: bool) -> Result<(), StoreError> {
        let extents = self.project().inner().with_model(|m| m.state.references.get(&project).map(|r| r.extents.clone()));
        self.refer_with(eventfull_core::ReferenceOwned {
            project,
            path: path.to_owned(),
            whole,
            extents: extents.unwrap_or_default(),
        })
    }

    /// [Store::refer] as `reference` says, the extents it records among it.
    pub(crate) fn refer_with(&self, reference: eventfull_core::ReferenceOwned) -> Result<(), StoreError> {
        self.inner.project.call(eventfull_core::CallOwned::Reference(reference))?;
        self.inner.know_runs();
        self.inner.raise();
        Ok(())
    }

    /// The reference to `project` found at another path: `path` is recorded, its scope kept. Refused for a project
    /// not referenced.
    pub fn relink_reference(&self, project: ProjectId, path: &str) -> Result<(), StoreError> {
        let refs = self.project().inner().with_model(|m| m.state.references.get(&project).cloned());
        let Some(r) = refs else {
            return Err(StoreError::Project(eventfull_core::Refusal::Missing(eventfull_core::Missing::Reference(project))));
        };
        self.refer(project, path, r.whole)
    }

    /// Drop the reference to `project`. Refused while a put from it is in force, or a pin names a run only it reaches.
    pub fn dereference(&self, project: ProjectId) -> Result<(), StoreError> {
        self.inner
            .project
            .call(eventfull_core::CallOwned::Dereference(eventfull_core::Dereference { project }))?;
        self.inner.raise();
        Ok(())
    }

    /// Every layer of `track`, oldest first, those an unranged put hides among them with what hides them.
    pub fn stack(&self, track: TrackId) -> Vec<eventfull_core::Layer> {
        self.project().inner().with_model(|m| m.stack(track))
    }

    /// Every layer of part `lane` of a track, oldest first, with the layers of each project in `apart` kept apart
    /// ([LaneTrack](crate::LaneTrack)): those a put of the part hides among them with what hides them.
    pub fn stack_in(&self, lane: crate::LaneTrack, apart: &crate::Apart) -> Vec<eventfull_core::Layer> {
        self.project()
            .inner()
            .with_model(|m| m.stack_apart(lane.track, &apart.as_set()).remove(&lane.project).unwrap_or_default())
    }
}
