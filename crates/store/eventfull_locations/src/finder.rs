//! The finder: a project found by its id in every online location.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eventfull_core::ProjectId;
use eventfull_store::{Finder, Found, ProjectFile};

use crate::{LocationId, Locations};

/// How deep a search goes below a location's folder by default: `<location>/<a>/<b>/<project>.wwt`.
pub const DEPTH_MAX_DEFAULT: usize = 3;

/// Most files a search reads the first piece of by default, in every location together.
pub const FILES_MAX_DEFAULT: usize = 4096;

/// How far a [`LocationsFinder`] searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinderOptions {
    /// How many folders deep below a location's folder it looks: 0 for the folder alone.
    pub depth_max: usize,
    /// Most project files one search reads the first piece of, in every location together.
    pub files_max: usize,
}

impl Default for FinderOptions {
    fn default() -> Self {
        Self { depth_max: DEPTH_MAX_DEFAULT, files_max: FILES_MAX_DEFAULT }
    }
}

/// Finds a project by its id in every online location, for every store an app opens ([`Finder`]): a reference to a
/// project that moved to another location, by the app or by hand, still opens.
///
/// It keeps where it found each project file. A hit is checked by reading the file's first piece
/// ([`ProjectFile::read_id`]) and the location's marker; a miss searches the online locations again, the base first,
/// for files `*.wwt`, passing over hidden folders and a project's own folder of files (`<name>.files`).
#[derive(Debug)]
pub struct LocationsFinder {
    locations: Locations,
    options: FinderOptions,
    index: Mutex<BTreeMap<ProjectId, PathBuf>>,
}

impl LocationsFinder {
    /// A finder over `locations`, searching as far as `options` say.
    pub fn new(locations: Locations, options: FinderOptions) -> Self {
        Self { locations, options, index: Mutex::default() }
    }

    /// The location and the file of project `project`; none when no online location holds it.
    pub fn locate(&self, project: ProjectId) -> Option<(LocationId, PathBuf)> {
        let online: Vec<_> = self.locations.all().into_iter().filter(|l| self.locations.online(l).is_ok()).collect();
        let holder = |file: &Path| online.iter().find(|l| file.starts_with(&l.root)).map(|l| l.id);
        let indexed = self.index().get(&project).cloned();
        if let Some(file) = indexed
            && let Some(location) = holder(&file)
            && ProjectFile::read_id(&file).is_ok_and(|id| id == project)
        {
            return Some((location, file));
        }
        let mut index = BTreeMap::new();
        let mut budget = self.options.files_max;
        let mut hit = None;
        for location in &online {
            search(&location.root, self.options.depth_max, &mut budget, &mut |file, id| {
                index.insert(id, file.to_owned());
                if id == project && hit.is_none() {
                    hit = Some((location.id, file.to_owned()));
                }
            });
        }
        *self.index() = index;
        hit
    }

    fn index(&self) -> std::sync::MutexGuard<'_, BTreeMap<ProjectId, PathBuf>> {
        self.index
            .lock()
            .expect("the finder's index lock is never poisoned: nothing panics while holding it")
    }
}

impl Finder for LocationsFinder {
    fn find(&self, project: ProjectId, _recorded: &str) -> Found {
        match self.locate(project) {
            Some((_, file)) => Found::Path(file),
            None => Found::Missing,
        }
    }
}

/// Reads the id of every project file in `dir` and in its folders `depth` deep, while `budget` lasts.
fn search(dir: &Path, depth: usize, budget: &mut usize, found: &mut dyn FnMut(&Path, ProjectId)) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if !name.ends_with(".files") {
                folders.push(path);
            }
        } else if path.extension().is_some_and(|e| e == "wwt") {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            if let Ok(id) = ProjectFile::read_id(&path) {
                found(&path, id);
            }
        }
    }
    if depth > 0 {
        for folder in folders {
            search(&folder, depth - 1, budget, found);
        }
    }
}
