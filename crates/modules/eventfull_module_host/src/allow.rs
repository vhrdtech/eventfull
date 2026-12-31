//! What the person allowed to run.

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, mem};

use eventfull_module_api::{DeviceKind, PermissionKindOwned, ShapeOwned, is_id, is_own_group};
use exact_units::Bytes;

use crate::{Grant, Grants, ModuleFile, ModuleHash, PersonsAct};

/// What stands between the hash and the id in the first line of an entry.
const BETWEEN: &str = "  ";
/// What the other lines of an entry begin with.
const INDENT: &str = "  ";
/// What the line of a module that allows nothing has in place of the hash.
const VOID: &str = "void";

/// The modules the person allowed, by id and by the bytes of their files. The app keeps its text where no module and
/// no agent can write.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AllowList {
    /// What was allowed for each module id, by hash. Never empty for an id.
    allowed: BTreeMap<String, BTreeMap<ModuleHash, Allowed>>,
    /// The ids that were allowed by an entry nobody can read any more: known, and nothing of theirs is allowed. None of
    /// them is in [Self::allowed].
    void: BTreeSet<String>,
}

/// What the person answered for one hash.
#[derive(Debug, Clone, PartialEq)]
struct Allowed {
    /// What the module asked for, granted or not: a later version shows what is new.
    asked: Vec<Asked>,
    /// What the person granted of it.
    grants: Grants,
}

/// Something a module asked for, without the texts it gave for it.
#[derive(Debug, Clone, PartialEq)]
enum Asked {
    Memory(Bytes<u64>),
    TemporaryFiles(Bytes<u64>),
    Gpu,
    Network,
    /// May be there more than once.
    Device(DeviceKind),
    /// Each opener once.
    Opener(String),
}

/// How a module stands with the person.
///
/// A dialog shows the module's id beside its label: a label may hold letters of any script, and some look alike. An id
/// has only lower-case ASCII letters, digits, `-`, `_` and dots.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Never seen: listed as "new, not started".
    New,
    /// Never seen, and its id or that of one of its settings groups begins with the id of a module in the list, or the other
    /// way round. It may only want to look like that module, or want its settings. The dialog names these ids.
    Overlapping {
        /// The ids of the modules in the list, sorted.
        allowed: Vec<String>,
    },
    /// A module of this id was allowed, with other bytes: new again. It may be a new version or a stranger that took the
    /// id: nothing here tells who made it, and the dialog must not call it an update. No grant is carried over. So is a
    /// module of which only a [VoidEntry] is left.
    Changed {
        /// What it asks for that no allowed version asked for. More memory than any of them asked for is new, less is not.
        new: Vec<PermissionKindOwned>,
        /// The ids of the other modules in the list that it overlaps, as in [Self::Overlapping].
        overlapping: Vec<String>,
    },
    /// These very bytes were allowed, but the person took back something they can't work without. Not started before it is
    /// allowed again.
    Lacking {
        /// What it can't work without.
        missing: Vec<PermissionKindOwned>,
    },
    /// These very bytes were allowed, with these grants. [start](crate::start) asks the list again.
    Allowed(Grants),
}

/// An allow list read from its text, and what of the text was not taken.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptList {
    /// The list.
    pub list: AllowList,
    /// The entries that allow nothing, by module id. The app tells the person: those modules must be allowed again. The list
    /// keeps their ids until then or until they are forgotten, so they are here again when it is read the next time.
    pub void: Vec<VoidEntry>,
}

/// An entry of the text that allows nothing, as a line below its first is wrong, unknown or missing, or as the same
/// module is there twice, or as it was one before the text was last written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoidEntry {
    /// The module.
    pub module: String,
    /// The first line of the entry, from 1.
    pub line: usize,
}

impl AllowList {
    /// The list written by [Self::to_text]. An empty text allows nothing.
    ///
    /// An entry with a wrong permission line is void by itself. So is one without its last line: a text cut between two
    /// lines never allows a module without what it was refused. The other entries count.
    ///
    /// # Errors
    ///
    /// The first line of an entry is not a hash in hex or `void`, two spaces and a module id, so nobody can say whose it is. Or the
    /// last line does not end: a text cut there could hold another id, `tech.vhrd` for `tech.vhrd.mf4`.
    pub fn parse(text: &str) -> Result<KeptList, AllowListError> {
        if !text.is_empty() && !text.ends_with('\n') {
            return Err(AllowListError { line: text.lines().count() });
        }
        let mut entries = BTreeMap::new();
        let mut lines = (1..).zip(text.lines()).peekable();
        while let Some((line, first)) = lines.next() {
            let (hash, module) = read_first(first).ok_or(AllowListError { line })?;
            let mut answers = Vec::new();
            while let Some((_, answer)) = lines.next_if(|(_, next)| next.starts_with(INDENT)) {
                answers.extend(answer.strip_prefix(INDENT));
            }
            entries
                .entry((module.to_owned(), hash))
                // of two answers for the same bytes nobody can say which one counts
                .and_modify(|entry| *entry = (line, None))
                .or_insert_with(|| (line, hash.and_then(|_| read_answers(&answers))));
        }
        let mut kept = KeptList::default();
        for ((module, hash), (line, allowed)) in entries {
            if let (Some(hash), Some(allowed)) = (hash, allowed) {
                kept.list.allowed.entry(module).or_default().insert(hash, allowed);
            } else {
                kept.list.void.insert(module.clone());
                kept.void.push(VoidEntry { module, line });
            }
        }
        // one version that is still allowed keeps the id known
        let KeptList { list, .. } = &mut kept;
        list.void.retain(|module| !list.allowed.contains_key(module));
        Ok(kept)
    }

    /// The list as text: for each hash a line with the module id, then a line per permission it asked for with the
    /// person's answer, and last one for [Grants::unprotected]. By module id and then by hash. Before them a line for each
    /// module of which only a [VoidEntry] is left.
    ///
    /// ```text
    /// void  tech.vhrd.csv
    /// <hash>  tech.vhrd.mf4
    ///   memory asked 1073741824 granted 1073741824
    ///   temporary-files asked 16777216 refused
    ///   gpu granted
    ///   usb 0456:b673 refused
    ///   unprotected refused
    /// ```
    ///
    /// No text of the module is in it but its id: no reason, no label.
    pub fn to_text(&self) -> String {
        let mut lines: Vec<String> = self.void.iter().map(|module| format!("{VOID}{BETWEEN}{module}")).collect();
        for (module, hashes) in &self.allowed {
            for (hash, allowed) in hashes {
                lines.push(format!("{hash}{BETWEEN}{module}"));
                lines.extend(allowed.asked.iter().map(|asked| format!("{INDENT}{}", asked.line(&allowed.grants))));
                lines.push(format!("{INDENT}unprotected {}", answer(allowed.grants.unprotected)));
            }
        }
        // so that the last line ends too
        lines.push(String::new());
        lines.join("\n")
    }

    /// Allows `file` from now on, with `grants`. What was granted to these bytes before is replaced.
    ///
    /// Of `grants` only what the module asks for is kept, and no more of it than that. [Grants::unprotected] is kept as
    /// it is: no module can ask for it.
    ///
    /// Each call takes an act of the person of its own: one press never allows two modules.
    ///
    /// # Errors
    ///
    /// What the module can't work without and `grants` has not. Nothing is allowed then.
    pub fn allow(&mut self, _: PersonsAct, file: &ModuleFile, grants: Grants) -> Result<(), MissingGrants> {
        let missing = grants.missing(&file.shape);
        if !missing.is_empty() {
            return Err(MissingGrants { missing });
        }
        let asked = file.shape.needs.permissions.iter().filter_map(|one| Asked::of(&one.kind)).collect();
        let grants = grants.within(&file.shape);
        self.void.remove(&file.shape.module);
        self.allowed
            .entry(file.shape.module.clone())
            .or_default()
            .insert(file.hash, Allowed { asked, grants });
        Ok(())
    }

    /// Takes back every permission of `module` and that it may run, for all its versions. Counts from the next start.
    pub fn forget(&mut self, module: &str) {
        self.allowed.remove(module);
        self.void.remove(module);
    }

    /// The files of the module of `file` that may run beside it: older versions of it, or newer ones. The list keeps no
    /// version of them, only the hash of their bytes.
    pub fn others(&self, file: &ModuleFile) -> impl Iterator<Item = &ModuleHash> {
        let versions = self.allowed.get(&file.shape.module).into_iter().flat_map(BTreeMap::keys);
        versions.filter(|hash| **hash != file.hash)
    }

    /// Takes back that the [others](Self::others) of the module of `file` may run, with all they were granted. What `file`
    /// may stays; where it was not allowed itself, the module is new again. Counts from the next start.
    pub fn forget_others(&mut self, file: &ModuleFile) {
        let module = &file.shape.module;
        if let Some(versions) = self.allowed.get_mut(module) {
            versions.retain(|hash, _| *hash == file.hash);
            if versions.is_empty() {
                self.allowed.remove(module);
            }
        }
    }

    /// Takes back one permission of `module`, for all its versions. Counts from the next start. A version that can't work
    /// without it is [Standing::Lacking] from now on.
    pub fn take_back(&mut self, module: &str, grant: &Grant) {
        for allowed in self.allowed.get_mut(module).into_iter().flat_map(BTreeMap::values_mut) {
            allowed.grants.take_back(grant);
        }
    }

    /// How `file` stands.
    pub fn standing(&self, file: &ModuleFile) -> Standing {
        let module = &file.shape.module;
        let versions = self.allowed.get(module);
        if let Some(allowed) = versions.and_then(|versions| versions.get(&file.hash)) {
            let missing = allowed.grants.missing(&file.shape);
            return if missing.is_empty() {
                Standing::Allowed(allowed.grants.clone())
            } else {
                Standing::Lacking { missing }
            };
        }
        let overlapping = self.overlapping(&file.shape);
        if self.known().any(|id| id == module) {
            let versions: Vec<_> = versions.into_iter().flat_map(BTreeMap::values).collect();
            Standing::Changed { new: new_in(file, &versions), overlapping }
        } else if overlapping.is_empty() {
            Standing::New
        } else {
            Standing::Overlapping { allowed: overlapping }
        }
    }

    /// The ids of all modules in the list, each once: those with an allowed version and those that are only known.
    pub(crate) fn known(&self) -> impl Iterator<Item = &str> {
        self.allowed.keys().chain(&self.void).map(String::as_str)
    }

    /// The ids of the other modules in the list that begin the id of `shape` or of one of its groups, or begin with it.
    fn overlapping(&self, shape: &ShapeOwned) -> Vec<String> {
        let groups = shape.groups.iter().map(|group| &group.id);
        let names: Vec<&String> = groups.chain([&shape.module]).collect();
        let overlaps = |id: &str| names.iter().any(|name| is_own_group(id, name) || is_own_group(name, id));
        let others = self.known().filter(|id| *id != shape.module && overlaps(id));
        let mut ids: Vec<String> = others.map(str::to_owned).collect();
        ids.sort_unstable();
        ids
    }
}

/// What `file` asks for that none of the `allowed` versions asked for. A second device of a kind is new where each of
/// them asked for one.
fn new_in(file: &ModuleFile, allowed: &[&Allowed]) -> Vec<PermissionKindOwned> {
    let mut before = Vec::new();
    let mut new = Vec::new();
    for kind in file.shape.needs.permissions.iter().map(|one| &one.kind) {
        let asked = Asked::of(kind);
        let earlier = before.iter().filter(|one| **one == asked).count();
        let is_known = asked.as_ref().is_some_and(|asked| {
            allowed
                .iter()
                .any(|version| version.asked.iter().filter(|one| one.includes(asked)).count() > earlier)
        });
        if !is_known {
            new.push(kind.clone());
        }
        before.push(asked);
    }
    new
}

impl Asked {
    /// `kind` without its texts. `None`: this app does not know the kind.
    fn of(kind: &PermissionKindOwned) -> Option<Self> {
        match kind {
            PermissionKindOwned::Memory(most) => Some(Self::Memory(*most)),
            PermissionKindOwned::TemporaryFiles(most) => Some(Self::TemporaryFiles(*most)),
            PermissionKindOwned::Gpu => Some(Self::Gpu),
            PermissionKindOwned::Network => Some(Self::Network),
            PermissionKindOwned::Device(device) => device_text(device.kind).map(|_known| Self::Device(device.kind)),
            PermissionKindOwned::Opener(opener) => Some(Self::Opener(opener.clone())),
            PermissionKindOwned::Newer(_) => None,
        }
    }

    /// Whether who was asked for this was asked for `other` too.
    fn includes(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory(before), Self::Memory(now)) | (Self::TemporaryFiles(before), Self::TemporaryFiles(now)) => now <= before,
            _ => self == other,
        }
    }

    /// Its line in the text, with what `grants` has of it.
    fn line(&self, grants: &Grants) -> String {
        match self {
            Self::Memory(asked) => format!("memory {}", amounts(*asked, grants.memory)),
            Self::TemporaryFiles(asked) => format!("temporary-files {}", amounts(*asked, grants.temporary_files)),
            Self::Gpu => format!("gpu {}", answer(grants.gpu)),
            Self::Network => format!("network {}", answer(grants.network)),
            // no grant has a device yet
            Self::Device(kind) => format!("{} {}", device_text(*kind).unwrap_or_default(), answer(false)),
            Self::Opener(opener) => format!("opener {opener} {}", answer(grants.openers.contains(opener))),
        }
    }
}

/// How the person answered.
const fn answer(is_granted: bool) -> &'static str {
    if is_granted { "granted" } else { "refused" }
}

/// What was asked for and what was granted of it, in bytes.
fn amounts(asked: Bytes<u64>, granted: Option<Bytes<u64>>) -> String {
    let asked = asked.get();
    match granted {
        Some(granted) => format!("asked {asked} granted {}", granted.get()),
        None => format!("asked {asked} refused"),
    }
}

/// A kind of device in the text. `None`: this app does not know it.
fn device_text(kind: DeviceKind) -> Option<String> {
    Some(match kind {
        DeviceKind::Usb(id) => format!("usb {id}"),
        DeviceKind::Serial => "serial".into(),
        DeviceKind::Camera => "camera".into(),
        DeviceKind::SoundIn => "sound-in".into(),
        DeviceKind::SoundOut => "sound-out".into(),
        DeviceKind::Newer(_) => return None,
    })
}

/// The hash and the module id of the first line of an entry. No hash: the entry was void when the text was written.
fn read_first(line: &str) -> Option<(Option<ModuleHash>, &str)> {
    let (hash, module) = line.split_once(BETWEEN)?;
    let hash = if hash == VOID { None } else { Some(ModuleHash::parse(hash)?) };
    is_id(module).then_some((hash, module))
}

/// The other lines of an entry. `None`: one is wrong, there twice or not known, or the last one is missing.
fn read_answers(lines: &[&str]) -> Option<Allowed> {
    let (last, permissions) = lines.split_last()?;
    let unprotected = read_answer(last.strip_prefix("unprotected ")?)?;
    let mut grants = Grants { unprotected, ..Grants::default() };
    let mut asked: Vec<Asked> = Vec::new();
    for line in permissions {
        let one = read_permission(line, &mut grants)?;
        let is_same = |before: &Asked| match &one {
            Asked::Device(_) => false,
            Asked::Opener(_) => *before == one,
            _ => mem::discriminant(before) == mem::discriminant(&one),
        };
        if asked.iter().any(is_same) {
            return None;
        }
        asked.push(one);
    }
    Some(Allowed { asked, grants })
}

/// What a line says was asked for. What it says was granted goes to `grants`.
fn read_permission(line: &str, grants: &mut Grants) -> Option<Asked> {
    // a kind of device may be one word
    let (name, rest) = line.split_once(' ')?;
    Some(match name {
        "memory" => {
            let (asked, granted) = read_amounts(rest)?;
            grants.memory = granted;
            Asked::Memory(asked)
        }
        "temporary-files" => {
            let (asked, granted) = read_amounts(rest)?;
            grants.temporary_files = granted;
            Asked::TemporaryFiles(asked)
        }
        "gpu" => {
            grants.gpu = read_answer(rest)?;
            Asked::Gpu
        }
        "network" => {
            grants.network = read_answer(rest)?;
            Asked::Network
        }
        "opener" => {
            let (opener, granted) = rest.split_once(' ').filter(|(opener, _)| is_id(opener))?;
            if read_answer(granted)? {
                grants.openers.insert(opener.to_owned());
            }
            Asked::Opener(opener.to_owned())
        }
        _ => Asked::Device(read_device(line.strip_suffix(answer(false))?.strip_suffix(' ')?)?),
    })
}

fn read_answer(text: &str) -> Option<bool> {
    [true, false].into_iter().find(|is_granted| text == answer(*is_granted))
}

/// What was asked for and what was granted of it, never more.
fn read_amounts(text: &str) -> Option<(Bytes<u64>, Option<Bytes<u64>>)> {
    let words: Vec<&str> = text.split(' ').collect();
    match words.as_slice() {
        ["asked", asked, "refused"] => Some((read_bytes(asked)?, None)),
        ["asked", asked, "granted", granted] => {
            let (asked, granted) = (read_bytes(asked)?, read_bytes(granted)?);
            (granted <= asked).then_some((asked, Some(granted)))
        }
        _ => None,
    }
}

/// A number as [AllowList::to_text] writes it: no sign, no zeros in front.
fn read_bytes(text: &str) -> Option<Bytes<u64>> {
    let bytes: u64 = text.parse().ok()?;
    (bytes.to_string() == text).then_some(Bytes::new(bytes))
}

fn read_device(text: &str) -> Option<DeviceKind> {
    let kind = match text.strip_prefix("usb ") {
        Some(id) => DeviceKind::Usb(id.parse().ok()?),
        None => [DeviceKind::Serial, DeviceKind::Camera, DeviceKind::SoundIn, DeviceKind::SoundOut]
            .into_iter()
            .find(|kind| device_text(*kind).as_deref() == Some(text))?,
    };
    // written in one way only
    (device_text(kind).as_deref() == Some(text)).then_some(kind)
}

impl fmt::Display for VoidEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "what was allowed for {} can't be read (line {}): it must be allowed again",
            self.module, self.line
        )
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
