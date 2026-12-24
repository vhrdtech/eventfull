//! What the person allowed to run.

use std::collections::BTreeMap;
use std::fmt;

use eventfull_module_api::{PermissionKindOwned, is_id};

use crate::{Grants, ModuleFile, ModuleHash, PersonsAct};

/// What stands between the hash and the id in a line.
const BETWEEN: &str = "  ";

/// The modules the person allowed, by id and by the bytes of their files. The app keeps its text where no module and
/// no agent can write.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AllowList {
    /// What was allowed for each module id, by hash.
    allowed: BTreeMap<String, BTreeMap<ModuleHash, Allowed>>,
}

/// What the person answered for one hash.
#[derive(Debug, Clone, Default, PartialEq)]
struct Allowed {
    /// What the module asked for, granted or not: a later version shows what is new.
    asked: Vec<PermissionKindOwned>,
    /// What the person granted of it.
    grants: Grants,
}

/// How a module stands with the person.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Never seen: listed as "new, not started".
    New,
    /// A module of this id was allowed, with other bytes: new again.
    Changed {
        /// What it asks for that no allowed version asked for. More memory than any of them asked for is new, less is not.
        new: Vec<PermissionKindOwned>,
    },
    /// These very bytes were allowed.
    Allowed(Box<AllowedModule>),
}

/// A module the person allowed. Only [AllowList::standing] gives one, and only one can be started.
#[derive(Debug, Clone, PartialEq)]
pub struct AllowedModule {
    /// What was allowed.
    file: ModuleFile,
    /// What it may use.
    grants: Grants,
}

impl AllowedModule {
    /// The files as they were when allowed. [start](crate::start) hashes them again.
    pub const fn file(&self) -> &ModuleFile {
        &self.file
    }

    /// What the person granted it.
    pub const fn grants(&self) -> &Grants {
        &self.grants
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
            list.allowed.entry(module.to_owned()).or_default().insert(hash, Allowed::default());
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
            for hash in hashes.keys() {
                text.extend([hash.to_string().as_str(), BETWEEN, module, "\n"]);
            }
        }
        text
    }

    /// Allows `file` from now on, with `grants`. What was granted to these bytes before is replaced.
    ///
    /// # Errors
    ///
    /// What the module can't work without and `grants` has not. Nothing is allowed then.
    pub fn allow(&mut self, _act: &PersonsAct, file: &ModuleFile, grants: Grants) -> Result<(), MissingGrants> {
        let missing = grants.missing(&file.shape);
        if !missing.is_empty() {
            return Err(MissingGrants { missing });
        }
        let asked = file.shape.needs.permissions.iter().map(|one| one.kind.clone()).collect();
        self.allowed
            .entry(file.shape.module.clone())
            .or_default()
            .insert(file.hash, Allowed { asked, grants });
        Ok(())
    }

    /// Takes back every permission of `module`.
    pub fn forget(&mut self, module: &str) {
        self.allowed.remove(module);
    }

    /// How `file` stands.
    pub fn standing(&self, file: &ModuleFile) -> Standing {
        let Some(hashes) = self.allowed.get(&file.shape.module) else {
            return Standing::New;
        };
        if let Some(allowed) = hashes.get(&file.hash) {
            return Standing::Allowed(Box::new(AllowedModule { file: file.clone(), grants: allowed.grants }));
        }
        let known = |kind: &PermissionKindOwned| hashes.values().flat_map(|one| &one.asked).any(|asked| includes(asked, kind));
        let asked = file.shape.needs.permissions.iter().map(|one| &one.kind);
        Standing::Changed { new: asked.filter(|kind| !known(kind)).cloned().collect() }
    }
}

/// Whether who was asked for `asked` was asked for `kind` too.
fn includes(asked: &PermissionKindOwned, kind: &PermissionKindOwned) -> bool {
    match (asked, kind) {
        (PermissionKindOwned::Memory(before), PermissionKindOwned::Memory(now))
        | (PermissionKindOwned::TemporaryFiles(before), PermissionKindOwned::TemporaryFiles(now)) => now <= before,
        _ => asked == kind,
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

/// A module was not allowed: the person left out something it can't work without.
#[derive(Debug, Clone, PartialEq)]
pub struct MissingGrants {
    /// What it can't work without.
    pub missing: Vec<PermissionKindOwned>,
}

impl fmt::Display for MissingGrants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the module can't work without {} more of the permissions it asks for", self.missing.len())
    }
}

impl std::error::Error for MissingGrants {}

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
