//! What the person allowed to run.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;

use eventfull_module_api::is_id;

use crate::{ModuleFile, ModuleHash};

/// What stands between the hash and the id in a line.
const BETWEEN: &str = "  ";

/// The modules the person allowed, by id and by the bytes of their files. The app keeps its text where no module and
/// no agent can write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllowList {
    /// The hashes allowed for each module id.
    allowed: BTreeMap<String, BTreeSet<ModuleHash>>,
}

/// How a module stands with the person.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Never seen: listed as "new, not started".
    New,
    /// A module of this id was allowed, with other bytes: new again.
    Changed,
    /// These very bytes were allowed.
    Allowed(Box<AllowedModule>),
}

/// A module the person allowed. Only [AllowList::standing] gives one, and only one can be started.
#[derive(Debug, Clone, PartialEq)]
pub struct AllowedModule {
    /// What was allowed.
    file: ModuleFile,
}

impl AllowedModule {
    /// The files as they were when allowed. [start](crate::start) hashes them again.
    pub const fn file(&self) -> &ModuleFile {
        &self.file
    }
}

impl AllowList {
    /// The list written by [Self::to_text]. An empty text allows nothing.
    ///
    /// # Errors
    ///
    /// A line that is not a hash in hex, two spaces and a module id, an empty one too, or a last line that does not end:
    /// a text cut there could allow another id, `tech.vhrd` for `tech.vhrd.mf4`.
    pub fn parse(text: &str) -> Result<Self, AllowListError> {
        let mut list = Self::default();
        for (line, entry) in (1..).zip(text.lines()) {
            let (hash, module) = read_line(entry).ok_or(AllowListError { line })?;
            list.allowed.entry(module.to_owned()).or_default().insert(hash);
        }
        if text.is_empty() || text.ends_with('\n') {
            Ok(list)
        } else {
            Err(AllowListError { line: text.lines().count() })
        }
    }

    /// The list as text, a line per hash, by module id and then by hash.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (module, hashes) in &self.allowed {
            for hash in hashes {
                text.extend([hash.to_string().as_str(), BETWEEN, module, "\n"]);
            }
        }
        text
    }

    /// Allows `file` from now on. Only on the person's own act: never for a script, a command or an agent.
    pub fn allow(&mut self, file: &ModuleFile) {
        self.allowed.entry(file.shape.module.clone()).or_default().insert(file.hash);
    }

    /// Takes back every permission of `module`.
    pub fn forget(&mut self, module: &str) {
        self.allowed.remove(module);
    }

    /// How `file` stands.
    pub fn standing(&self, file: &ModuleFile) -> Standing {
        match self.allowed.get(&file.shape.module) {
            None => Standing::New,
            Some(hashes) if hashes.contains(&file.hash) => Standing::Allowed(Box::new(AllowedModule { file: file.clone() })),
            Some(_) => Standing::Changed,
        }
    }
}

/// The hash and the module id of a line.
fn read_line(line: &str) -> Option<(ModuleHash, &str)> {
    let (hash, module) = line.split_once(BETWEEN)?;
    if is_id(module) {
        Some((ModuleHash::parse(hash)?, module))
    } else {
        None
    }
}

/// A text that is not an allow list. Nothing of it is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowListError {
    /// The first wrong line, from 1.
    pub line: usize,
}

impl fmt::Display for AllowListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {} of the allowed modules is not a hash and a module id, or is cut", self.line)
    }
}

impl std::error::Error for AllowListError {}
