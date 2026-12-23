//! What an agent may ask: files under the paths named at the start.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_query::Source;

/// The most projects listed.
const LISTED_MAX: usize = 200;
/// The most entries of folders looked at for a list.
const LOOKED_AT_MAX: usize = 20_000;
/// How deep below a named folder projects are listed.
const DEPTH_MAX: usize = 4;

/// The projects an agent may ask.
pub trait Projects: Send + Sync + 'static {
    /// Their names, as `project` takes them, and whether there are more.
    fn list(&self) -> (Vec<String>, bool);

    /// The project `name`; without a name the only one there is.
    ///
    /// # Errors
    ///
    /// There is no such project, it may not be asked, or it does not open.
    fn source(&self, name: Option<&str>) -> Result<Arc<Source>, NotAsked>;
}

/// Why a project is not asked, in a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotAsked(pub String);

impl fmt::Display for NotAsked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAsked {}

/// Files under a few paths, opened to read when they are asked.
#[derive(Debug)]
pub struct Allowed {
    /// The paths with their links followed.
    roots: Vec<PathBuf>,
    program: String,
    /// The file asked last, kept open: an agent asks one several times.
    last: Mutex<Option<(PathBuf, Arc<Source>)>>,
}

impl Allowed {
    /// The files and folders `paths`. `program` is the name of the program asking.
    ///
    /// # Errors
    ///
    /// A path does not exist.
    pub fn new(paths: &[PathBuf], program: &str) -> Result<Self, NotAsked> {
        let real = |p: &PathBuf| p.canonicalize().map_err(|e| NotAsked(format!("{}: {e}", p.display())));
        Ok(Self {
            roots: paths.iter().map(real).collect::<Result<_, _>>()?,
            program: program.to_owned(),
            last: Mutex::new(None),
        })
    }

    /// The file `name` means, its links followed, when it lies under a path named at the start.
    fn find(&self, name: &str) -> Result<PathBuf, NotAsked> {
        let typed = Path::new(name);
        let tried = if typed.is_absolute() {
            vec![typed.to_owned()]
        } else {
            self.roots.iter().filter(|r| r.is_dir()).map(|r| r.join(typed)).collect()
        };
        let named = self.roots.iter().find(|r| r.is_file() && r.file_name().is_some_and(|n| n == name));
        let found = tried.iter().filter_map(|p| p.canonicalize().ok()).chain(named.cloned());
        // a link out of a folder leads outside, wherever it stands
        let allowed = |p: &PathBuf| p.is_file() && self.roots.iter().any(|r| p.starts_with(r));
        // the same words for a file that is not there and one that may not be asked: the difference would tell
        found.into_iter().find(allowed).ok_or_else(|| {
            NotAsked(format!(
                "no project {name:?} under the paths this server was started with; `questions` lists what can be asked"
            ))
        })
    }
}

impl Projects for Allowed {
    fn list(&self) -> (Vec<String>, bool) {
        let mut found: Vec<String> = Vec::new();
        let mut left: Vec<(PathBuf, usize)> = self.roots.iter().rev().map(|r| (r.clone(), 0)).collect();
        let mut looked = 0;
        while let Some((path, depth)) = left.pop() {
            if path.is_file() {
                if depth == 0 || path.extension().is_some_and(|e| e == "wwt") {
                    found.push(path.display().to_string());
                }
            } else if depth < DEPTH_MAX
                && let Ok(entries) = std::fs::read_dir(&path)
            {
                let mut inside: Vec<_> = entries.flatten().take(LOOKED_AT_MAX - looked).collect();
                looked += inside.len();
                inside.sort_by_key(std::fs::DirEntry::file_name);
                // a link is not followed: it may lead outside, or around in a circle
                inside.retain(|e| e.file_type().is_ok_and(|t| !t.is_symlink()));
                left.extend(inside.into_iter().rev().map(|e| (e.path(), depth + 1)));
            }
            if found.len() >= LISTED_MAX || looked >= LOOKED_AT_MAX {
                return (found, !left.is_empty());
            }
        }
        (found, false)
    }

    fn source(&self, name: Option<&str>) -> Result<Arc<Source>, NotAsked> {
        let path = match (name, &self.roots[..]) {
            (Some(name), _) => self.find(name)?,
            (None, [only]) if only.is_file() => only.clone(),
            (None, _) => return Err(NotAsked("say which `project`; `questions` lists them".to_owned())),
        };
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((open, source)) = &*last
            && *open == path
        {
            return Ok(Arc::clone(source));
        }
        let source = Arc::new(Source::open(&path, &self.program).map_err(|e| NotAsked(e.to_string()))?);
        *last = Some((path, Arc::clone(&source)));
        Ok(source)
    }
}
