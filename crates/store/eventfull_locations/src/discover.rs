//! Discovery: the app's markers found under the mount points, locations healed to where they are mounted now.

use std::path::{Path, PathBuf};

use crate::locations::same_folder;
use crate::{App, LOCATIONS_MAX, Location, LocationId, Locations, Marker, Offline};

/// Most entries read from one folder while scanning for markers.
pub const SCAN_ENTRIES_MAX: usize = 256;

/// A place a scan looks for markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanRoot {
    /// A folder of mount points, such as `/run/media/<user>`: each folder in it is a mount ([`ScanRoot::Mount`]).
    Mounts(PathBuf),
    /// A mount point, such as `E:\`: a marker is looked for in it and in each folder in it.
    Mount(PathBuf),
}

impl ScanRoot {
    /// Where removable and other drives are mounted on this system: `/run/media/<user>`, `/media/<user>`, `/media`
    /// and `/mnt` on Linux, `/Volumes` on macOS, the drive letters `C:` to `Z:` on Windows.
    pub fn system() -> Vec<Self> {
        let mut roots = Vec::new();
        if cfg!(target_os = "linux") {
            if let Some(user) = std::env::var_os("USER").filter(|u| !u.is_empty()) {
                roots.push(Self::Mounts(Path::new("/run/media").join(&user)));
                roots.push(Self::Mounts(Path::new("/media").join(&user)));
            }
            roots.push(Self::Mounts(PathBuf::from("/media")));
            roots.push(Self::Mounts(PathBuf::from("/mnt")));
        } else if cfg!(target_os = "macos") {
            roots.push(Self::Mounts(PathBuf::from("/Volumes")));
        } else if cfg!(windows) {
            // A: and B: are floppy drives, whose check may wait for a disk
            roots.extend((b'C'..=b'Z').map(|letter| Self::Mount(PathBuf::from(format!("{}:\\", char::from(letter))))));
        }
        roots
    }
}

/// A change a refresh found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The location came online: its drive was plugged in, or the first refresh found it online.
    Online(LocationId),
    /// The location went offline, or the first refresh found it offline: why.
    Offline(LocationId, Offline),
    /// This PC saw the location for the first time; an [`Change::Online`] or [`Change::Offline`] follows.
    New(LocationId),
    /// The location is mounted at another path now.
    Healed {
        /// The location.
        id: LocationId,
        /// Where it was seen before.
        from: PathBuf,
        /// Where it is now.
        to: PathBuf,
    },
    /// A marker was found, and this PC remembers as many locations as it takes: it is not shown.
    NotTaken {
        /// Its folder.
        root: PathBuf,
        /// The location.
        id: LocationId,
    },
}

/// What a refresh found ([`Locations::refresh`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refresh {
    /// The changes since the last refresh: online, offline, new and healed locations.
    pub changes: Vec<Change>,
    /// Whether the seen locations changed (a new one, a path, a name), so the app keeps [`Locations::seen`] again.
    pub seen_changed: bool,
}

/// Every folder under `roots` that holds a marker of `app` that reads, each once, in the order found.
pub fn scan(app: &App, roots: &[ScanRoot]) -> Vec<(PathBuf, Marker)> {
    let mut found: Vec<(PathBuf, Marker)> = Vec::new();
    let mut look = |folder: PathBuf| {
        if found.iter().any(|(f, _)| *f == folder) {
            return;
        }
        if let Ok(Some(marker)) = Marker::read(app, &folder) {
            found.push((folder, marker));
        }
    };
    for root in roots {
        let mounts = match root {
            ScanRoot::Mounts(dir) => folders_in(dir),
            ScanRoot::Mount(mount) => vec![mount.clone()],
        };
        for mount in mounts {
            look(mount.clone());
            for folder in folders_in(&mount) {
                look(folder);
            }
        }
    }
    found
}

/// The folders in `dir`, of its first [`SCAN_ENTRIES_MAX`] entries; none when it does not read.
fn folders_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.take(SCAN_ENTRIES_MAX).flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

impl Locations {
    /// Checks every location and scans `roots` for markers: a seen location found at another path, while offline at
    /// its own, takes the new path; a marker this PC has not seen is a new location. Returns what changed since the
    /// last refresh; the first reports every location's state.
    ///
    /// No I/O runs under the lock: a location added or forgotten meanwhile keeps that change.
    pub fn refresh(&self, roots: &[ScanRoot]) -> Refresh {
        let found: Vec<(PathBuf, Marker)> = scan(self.app(), roots).into_iter().filter(|(_, m)| self.takes(m)).collect();
        let known = self.all();
        let base = known.first().map(|l| l.id);
        let mut states = Vec::with_capacity(known.len());
        for location in &known {
            let mut state = self.probe(location);
            let mut root = location.root.clone();
            // the base's folder is the app's own: never healed
            if state.is_err()
                && Some(location.id) != base
                && let Some((at, _)) = found.iter().find(|(at, m)| m.id == location.id && !same_folder(at, &location.root))
            {
                let moved = Location { root: at.clone(), ..location.clone() };
                if let Ok(marker) = self.probe(&moved) {
                    state = Ok(marker);
                    root = at.clone();
                }
            }
            states.push((location.id, root, state));
        }
        let new = found
            .into_iter()
            .filter(|(_, m)| !known.iter().any(|l| l.id == m.id))
            .map(|(root, m)| {
                let location = Location { id: m.id, name: m.name, root };
                let state = self.online(&location);
                (location, state)
            })
            .collect();
        self.apply(states, new)
    }

    /// Takes a refresh's findings under the lock: heals, names, new locations and the changes of state.
    fn apply(&self, states: Vec<(LocationId, PathBuf, Result<Marker, Offline>)>, new: Vec<(Location, Result<(), Offline>)>) -> Refresh {
        let mut refresh = Refresh::default();
        let mut inner = self.inner();
        let inner = &mut *inner;
        for (id, root, state) in states {
            let location = if inner.base.id == id {
                Some(&mut inner.base)
            } else {
                inner.seen.iter_mut().find(|l| l.id == id)
            };
            let Some(location) = location else { continue };
            if location.root != root {
                let from = core::mem::replace(&mut location.root, root.clone());
                refresh.changes.push(Change::Healed { id, from, to: root });
                refresh.seen_changed = true;
            }
            if let Ok(marker) = &state
                && marker.name != location.name
            {
                location.name.clone_from(&marker.name);
                refresh.seen_changed = true;
            }
            let state = state.map(drop);
            if inner.last.get(&id) != Some(&state) {
                refresh.changes.push(match &state {
                    Ok(()) => Change::Online(id),
                    Err(why) => Change::Offline(id, why.clone()),
                });
                inner.last.insert(id, state);
            }
        }
        for (location, state) in new {
            if inner.base.id == location.id || inner.seen.iter().any(|l| l.id == location.id) {
                continue;
            }
            if inner.seen.len() >= LOCATIONS_MAX {
                refresh.changes.push(Change::NotTaken { root: location.root, id: location.id });
                continue;
            }
            refresh.changes.push(Change::New(location.id));
            refresh.changes.push(match &state {
                Ok(()) => Change::Online(location.id),
                Err(why) => Change::Offline(location.id, why.clone()),
            });
            inner.last.insert(location.id, state);
            inner.seen.push(location);
            refresh.seen_changed = true;
        }
        refresh
    }
}
