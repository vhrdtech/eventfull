//! What the person allowed to run.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;

use crate::{ModuleFile, ModuleHash};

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
    /// The list written by [Self::to_text].
    ///
    /// # Errors
    ///
    /// A line that is not a hash and a module id.
    pub fn parse(text: &str) -> Result<Self, AllowListError> {
        // TODO(MOD-3): a line is the hash in hex, two spaces and the module's id
        match text.lines().position(|line| !line.is_empty()) {
            None => Ok(Self::default()),
            Some(at) => Err(AllowListError { line: at.saturating_add(1) }),
        }
    }

    /// The list as text, a line per hash, in order.
    pub fn to_text(&self) -> String {
        // TODO(MOD-3): what parse reads
        String::new()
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

/// A text that is not an allow list. Nothing of it is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowListError {
    /// The first wrong line, from 1.
    pub line: usize,
}

impl fmt::Display for AllowListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {} of the allowed modules is not a hash and a module id", self.line)
    }
}

impl std::error::Error for AllowListError {}
