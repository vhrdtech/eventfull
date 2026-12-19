//! An app's locations: the base and every drive this PC has seen, online while their markers are there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use exact_units::Bytes;
use exact_units::origins::UnixSecs;

use crate::marker::{is_name, marker_path};
use crate::{App, Error, LocationId, Marker, Membership, Refusal};

/// Most locations a PC remembers beside the base.
pub const LOCATIONS_MAX: usize = 64;

/// A location: a folder whose marker names it, on a drive or in the home folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// The id its marker holds.
    pub id: LocationId,
    /// Its name, as its marker holds it.
    pub name: String,
    /// Its folder on this PC, where it was last seen.
    pub root: PathBuf,
}

/// Why a location is offline. Nothing is written to a location that is offline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offline {
    /// Its folder holds no marker: its drive is unplugged, or the folder is gone.
    NoMarker,
    /// Its folder holds the marker of another location.
    OtherMarker {
        /// The id that marker holds.
        found: LocationId,
    },
    /// Its marker names another library ([`Membership::BaseLibrary`]).
    OtherLibrary {
        /// The library it names; none for a marker that names none.
        library: Option<LocationId>,
    },
    /// Its marker does not read.
    Unreadable(String),
    /// The app's gate holds it offline ([`LocationGate`]): why.
    Gate(String),
}

impl core::fmt::Display for Offline {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoMarker => write!(f, "no marker: its drive is unplugged, or the folder is gone"),
            Self::OtherMarker { found } => write!(f, "its marker names another location, {found}"),
            Self::OtherLibrary { library: Some(library) } => write!(f, "its marker names another library, {library}"),
            Self::OtherLibrary { library: None } => write!(f, "its marker names no library"),
            Self::Unreadable(why) => write!(f, "its marker does not read: {why}"),
            Self::Gate(why) => write!(f, "held offline: {why}"),
        }
    }
}

/// What a location passes, beside its marker, before it is taken as online: an app deletes there first what it
/// removed while the location was offline.
pub trait LocationGate: Send + Sync + core::fmt::Debug {
    /// Lets `location`, whose marker was found, be used; an error keeps it offline, saying why.
    ///
    /// # Errors
    ///
    /// Why the location may not be used yet.
    fn admit(&self, location: &Location) -> Result<(), String>;
}

/// A location as [`Locations::states`] lists it: whether it is online and its free space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationState {
    /// The location.
    pub location: Location,
    /// Whether it is the base.
    pub base: bool,
    /// Whether new projects go to it.
    pub new_projects: bool,
    /// Online, or why not.
    pub online: Result<(), Offline>,
    /// Its free space, while it is online and that reads.
    pub free: Option<Bytes<u64>>,
    /// The size of its drive, while it is online and that reads.
    pub capacity: Option<Bytes<u64>>,
}

/// What [`Locations::new_projects`] does when the location new projects go to is offline or full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// Refuses, saying why.
    Refuse,
    /// Takes the base, while it is online and has room.
    Base,
}

/// Where new projects go now ([`Locations::new_projects`]).
#[derive(Debug)]
pub struct Target {
    /// The location.
    pub location: Location,
    /// Why the location new projects go to was not taken, when the base was taken in its place.
    pub instead: Option<Error>,
}

/// The state behind every clone of one [`Locations`].
#[derive(Debug)]
pub(crate) struct Inner {
    pub(crate) base: Location,
    pub(crate) seen: Vec<Location>,
    /// None: the base.
    new_projects: Option<LocationId>,
    free_min: Bytes<u64>,
    gate: Option<Arc<dyn LocationGate>>,
    /// Each location's state at the last refresh, for its changes.
    pub(crate) last: BTreeMap<LocationId, Result<(), Offline>>,
}

/// An app's locations: the base, and every location this PC has seen, which it remembers only to show them while
/// they are offline. Clones share them.
///
/// A location is a folder whose root holds the app's marker ([`Marker`]). It is made once, by [`Locations::add`], which
/// writes the marker; from then on it is a location on every PC, online while its drive is plugged in, offline while
/// not, and found by [`Locations::refresh`] wherever it is mounted. Every use checks the marker again, and nothing is
/// written to a location that is offline, so an empty mount point is never filled.
#[derive(Debug, Clone)]
pub struct Locations {
    app: App,
    inner: Arc<Mutex<Inner>>,
}

/// Makes the folder `root` the base of `app`'s locations, named `name`, and returns it.
///
/// A folder without the app's marker gets a new one, made with the folder when it does not exist; a folder with one
/// is that base again. The base is the app's own folder, so it may hold files before its marker is written.
///
/// # Errors
///
/// [`Refusal::BadName`], [`Refusal::NotAFolder`] for a path that is not absolute, [`Refusal::OtherLibrary`] for a
/// marker that is no base of its own library ([`Membership::BaseLibrary`]), [`Error::Marker`] for one that does not
/// read, and the errors of making the folder and writing the marker.
pub fn init_base(app: &App, root: &Path, name: &str, now: UnixSecs<i64>) -> Result<Location, Error> {
    if !is_name(name) {
        return Err(Refusal::BadName { name: name.to_owned() }.into());
    }
    if !root.is_absolute() {
        return Err(Refusal::NotAFolder { root: root.to_owned() }.into());
    }
    std::fs::create_dir_all(root).map_err(|source| Error::Io { path: root.to_owned(), source })?;
    let marker = match Marker::read(app, root)? {
        Some(marker) if app.membership == Membership::BaseLibrary && marker.library != Some(marker.id) => {
            return Err(Refusal::OtherLibrary { root: root.to_owned(), library: marker.library }.into());
        }
        Some(marker) => marker,
        None => {
            let id = LocationId::new_random();
            let library = (app.membership == Membership::BaseLibrary).then_some(id);
            let marker = Marker { id, library, name: name.to_owned(), created: now };
            marker.write(app, root)?;
            marker
        }
    };
    Ok(Location { id: marker.id, name: marker.name, root: root.to_owned() })
}

impl Locations {
    /// The locations of `app`: the base `base` ([`init_base`]) and the locations this PC has seen, as the app keeps
    /// them in its machine settings ([`Locations::seen`]). New projects go to the base and leave nothing free.
    ///
    /// # Errors
    ///
    /// [`Refusal::TooMany`] for more than [`LOCATIONS_MAX`] seen, [`Refusal::NotAFolder`] for a root that is not an
    /// absolute path, [`Refusal::Known`] for a location seen twice or the base among them.
    pub fn new(app: App, base: Location, seen: Vec<Location>) -> Result<Self, Error> {
        if seen.len() > LOCATIONS_MAX {
            return Err(Refusal::TooMany { max: LOCATIONS_MAX }.into());
        }
        for (i, location) in seen.iter().enumerate() {
            if !location.root.is_absolute() {
                return Err(Refusal::NotAFolder { root: location.root.clone() }.into());
            }
            let before = core::iter::once(&base).chain(seen.iter().take(i));
            if let Some(twice) = before.into_iter().find(|l| l.id == location.id) {
                return Err(Refusal::Known { root: location.root.clone(), name: twice.name.clone() }.into());
            }
        }
        let inner = Inner {
            base,
            seen,
            new_projects: None,
            free_min: Bytes::new(0),
            gate: None,
            last: BTreeMap::new(),
        };
        Ok(Self { app, inner: Arc::new(Mutex::new(inner)) })
    }

    /// The app whose locations these are.
    pub fn app(&self) -> &App {
        &self.app
    }

    /// The base.
    pub fn base(&self) -> Location {
        self.inner().base.clone()
    }

    /// The locations this PC has seen beside the base, for the app to keep in its machine settings.
    pub fn seen(&self) -> Vec<Location> {
        self.inner().seen.clone()
    }

    /// Every location, the base first, then the others in the order they were first seen.
    pub fn all(&self) -> Vec<Location> {
        let inner = self.inner();
        core::iter::once(&inner.base).chain(&inner.seen).cloned().collect()
    }

    /// The location of id `id`; none when this PC has not seen it.
    pub fn location(&self, id: LocationId) -> Option<Location> {
        self.all().into_iter().find(|l| l.id == id)
    }

    /// Sets what every location passes, beside its marker, before it is taken as online.
    pub fn set_gate(&self, gate: Arc<dyn LocationGate>) {
        self.inner().gate = Some(gate);
    }

    /// The location new projects go to; none for the base.
    pub fn new_projects_location(&self) -> Option<LocationId> {
        self.inner().new_projects
    }

    /// Sends new projects to the location of id `id`, to the base for none.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoSuch`] for an id this PC has not seen.
    pub fn set_new_projects(&self, id: Option<LocationId>) -> Result<(), Error> {
        let mut inner = self.inner();
        if let Some(id) = id
            && id != inner.base.id
            && !inner.seen.iter().any(|l| l.id == id)
        {
            return Err(Refusal::NoSuch { id }.into());
        }
        inner.new_projects = id.filter(|&id| id != inner.base.id);
        Ok(())
    }

    /// The free space a new project leaves on its location.
    pub fn free_min(&self) -> Bytes<u64> {
        self.inner().free_min
    }

    /// Sets the free space a new project leaves on its location.
    pub fn set_free_min(&self, free_min: Bytes<u64>) {
        self.inner().free_min = free_min;
    }

    /// The marker in `location`'s folder, while the location is online: the marker is its own, of this app's library,
    /// and the gate lets it be used.
    pub(crate) fn probe(&self, location: &Location) -> Result<Marker, Offline> {
        let marker = match Marker::read(&self.app, &location.root) {
            Ok(Some(marker)) => marker,
            Ok(None) => return Err(Offline::NoMarker),
            Err(e) => return Err(Offline::Unreadable(e.to_string())),
        };
        if marker.id != location.id {
            return Err(Offline::OtherMarker { found: marker.id });
        }
        if !self.takes(&marker) {
            return Err(Offline::OtherLibrary { library: marker.library });
        }
        let gate = self.inner().gate.clone();
        if let Some(gate) = gate {
            gate.admit(location).map_err(Offline::Gate)?;
        }
        Ok(marker)
    }

    /// Whether `marker` is a location of this app's library.
    pub(crate) fn takes(&self, marker: &Marker) -> bool {
        match self.app.membership {
            Membership::AnyMarker => true,
            Membership::BaseLibrary => marker.library == Some(self.inner().base.id),
        }
    }

    /// Whether `location` is online: its folder holds its marker, of this app's library, and the gate lets it be
    /// used. Nothing is written to a location that is not.
    ///
    /// # Errors
    ///
    /// Why it is offline.
    pub fn online(&self, location: &Location) -> Result<(), Offline> {
        self.probe(location).map(drop)
    }

    /// Every location with whether it is online and its free space, the base first.
    pub fn states(&self) -> Vec<LocationState> {
        let target = self.inner().new_projects;
        self.all()
            .into_iter()
            .enumerate()
            .map(|(i, location)| {
                let online = self.online(&location);
                let free = online.is_ok().then(|| free_bytes(&location.root).ok()).flatten();
                let capacity = online.is_ok().then(|| capacity_bytes(&location.root).ok()).flatten();
                let new_projects = target.map_or(i == 0, |id| id == location.id);
                LocationState { base: i == 0, new_projects, online, free, capacity, location }
            })
            .collect()
    }

    /// Where new projects go now: the location new projects go to while it is online and has the free space a new
    /// project leaves; else the base, when `fallback` says so.
    ///
    /// # Errors
    ///
    /// [`Error::Offline`] for an offline location, [`Refusal::Full`] for one short of space, [`Refusal::NoSuch`] for
    /// a location this PC no longer remembers; with [`Fallback::Base`] the base's.
    pub fn new_projects(&self, fallback: Fallback) -> Result<Target, Error> {
        let (target, base) = {
            let inner = self.inner();
            (inner.new_projects, inner.base.clone())
        };
        let Some(id) = target else {
            return self.room(&base).map(|()| Target { location: base, instead: None });
        };
        let chosen = self
            .location(id)
            .ok_or(Error::Refused(Refusal::NoSuch { id }))
            .and_then(|l| self.room(&l).map(|()| l));
        match (chosen, fallback) {
            (Ok(location), _) => Ok(Target { location, instead: None }),
            (Err(e), Fallback::Refuse) => Err(e),
            (Err(e), Fallback::Base) => self.room(&base).map(|()| Target { location: base, instead: Some(e) }),
        }
    }

    /// Refuses `location` while it is offline or has less free space than a new project leaves.
    fn room(&self, location: &Location) -> Result<(), Error> {
        self.writable(location)?;
        let free = free_bytes(&location.root).map_err(|source| Error::Io { path: location.root.clone(), source })?;
        let min = self.free_min();
        if free < min {
            return Err(Refusal::Full { name: location.name.clone(), free, min }.into());
        }
        Ok(())
    }

    /// Refuses `location` while it is offline.
    ///
    /// # Errors
    ///
    /// [`Error::Offline`], saying why.
    pub fn writable(&self, location: &Location) -> Result<(), Error> {
        self.online(location)
            .map_err(|why| Error::Offline { name: location.name.clone(), root: location.root.clone(), why })
    }

    /// Makes the folder `root` a location and returns it, for the app to keep among the seen ([`Locations::seen`]).
    ///
    /// An empty folder gets a new marker named `name`: from then on it is a location on every PC. A folder whose
    /// marker is this app's is that location, under the name its marker holds; nothing is written. A location this PC
    /// remembers at another path, now offline there, takes this path.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadName`], [`Refusal::NotAFolder`] for a path that is not absolute or no folder,
    /// [`Refusal::Known`] for a folder that is a location already or a marker found online elsewhere too,
    /// [`Refusal::OtherLibrary`], [`Refusal::NotEmpty`] for a folder that holds files and no marker,
    /// [`Refusal::TooMany`], [`Error::Marker`] for a marker that does not read.
    pub fn add(&self, root: &Path, name: &str, now: UnixSecs<i64>) -> Result<Location, Error> {
        if !is_name(name) {
            return Err(Refusal::BadName { name: name.to_owned() }.into());
        }
        if !root.is_absolute() || !root.is_dir() {
            return Err(Refusal::NotAFolder { root: root.to_owned() }.into());
        }
        // the folders are read and written without the lock; a location added meanwhile is caught when it is taken
        let known = self.all();
        if let Some(known) = known.iter().find(|l| same_folder(&l.root, root)) {
            return Err(Refusal::Known { root: root.to_owned(), name: known.name.clone() }.into());
        }
        let location = match Marker::read(&self.app, root)? {
            Some(marker) if !self.takes(&marker) => {
                return Err(Refusal::OtherLibrary { root: root.to_owned(), library: marker.library }.into());
            }
            Some(marker) => match known.iter().find(|l| l.id == marker.id) {
                Some(known) if self.online(known).is_ok() => {
                    return Err(Refusal::Known { root: root.to_owned(), name: known.name.clone() }.into());
                }
                Some(_) => return Ok(self.heal(marker.id, root)),
                None => Location { id: marker.id, name: marker.name, root: root.to_owned() },
            },
            None => {
                if holds_other_than(root, None)? {
                    return Err(Refusal::NotEmpty { root: root.to_owned() }.into());
                }
                let library = (self.app.membership == Membership::BaseLibrary).then(|| self.base().id);
                let marker = Marker {
                    id: LocationId::new_random(),
                    library,
                    name: name.to_owned(),
                    created: now,
                };
                marker.write(&self.app, root)?;
                Location { id: marker.id, name: marker.name, root: root.to_owned() }
            }
        };
        let mut inner = self.inner();
        if inner.seen.len() >= LOCATIONS_MAX {
            return Err(Refusal::TooMany { max: LOCATIONS_MAX }.into());
        }
        if let Some(taken) = core::iter::once(&inner.base).chain(&inner.seen).find(|l| l.id == location.id || l.root == root) {
            return Err(Refusal::Known { root: root.to_owned(), name: taken.name.clone() }.into());
        }
        inner.seen.push(location.clone());
        Ok(location)
    }

    /// Moves the seen location `id` to the folder `root`, where its marker was found, and returns it.
    pub(crate) fn heal(&self, id: LocationId, root: &Path) -> Location {
        let mut inner = self.inner();
        let location = inner.seen.iter_mut().find(|l| l.id == id).expect("the caller found the location among the seen");
        location.root = root.to_owned();
        location.clone()
    }

    /// Unmakes the location `id`: deletes its marker, so it is a location on no PC any more, and forgets it. Its
    /// folder stays.
    ///
    /// # Errors
    ///
    /// [`Refusal::Base`], [`Refusal::NoSuch`], [`Refusal::NewProjects`] for the location new projects go to,
    /// [`Error::Offline`] for an offline one (its marker is out of reach), [`Refusal::HoldsFiles`] for one that holds
    /// anything beside its marker, and the error of deleting the marker.
    pub fn remove(&self, id: LocationId) -> Result<Location, Error> {
        let location = self.removable(id)?;
        self.writable(&location)?;
        if holds_other_than(&location.root, Some(self.app.marker))? {
            return Err(Refusal::HoldsFiles { name: location.name }.into());
        }
        let marker = marker_path(&self.app, &location.root);
        std::fs::remove_file(&marker).map_err(|source| Error::Io { path: marker, source })?;
        self.drop_seen(id);
        Ok(location)
    }

    /// Forgets the location `id`, which is offline: this PC no longer shows it. Its drive and marker stay, so it is
    /// seen again the next time it is plugged in.
    ///
    /// # Errors
    ///
    /// [`Refusal::Base`], [`Refusal::NoSuch`], [`Refusal::NewProjects`] for the location new projects go to,
    /// [`Refusal::Online`] for one that is online, which a refresh would find again at once.
    pub fn forget(&self, id: LocationId) -> Result<Location, Error> {
        let location = self.removable(id)?;
        if self.online(&location).is_ok() {
            return Err(Refusal::Online { name: location.name }.into());
        }
        self.drop_seen(id);
        Ok(location)
    }

    /// The seen location `id`, while it is neither the base nor where new projects go.
    fn removable(&self, id: LocationId) -> Result<Location, Error> {
        let inner = self.inner();
        if id == inner.base.id {
            return Err(Refusal::Base.into());
        }
        let location = inner.seen.iter().find(|l| l.id == id).ok_or(Refusal::NoSuch { id })?;
        if inner.new_projects == Some(id) {
            return Err(Refusal::NewProjects { name: location.name.clone() }.into());
        }
        Ok(location.clone())
    }

    /// Drops the location `id` from the seen.
    fn drop_seen(&self, id: LocationId) {
        let mut inner = self.inner();
        inner.seen.retain(|l| l.id != id);
        inner.last.remove(&id);
    }

    /// The state, held only while it is read or changed: no I/O runs under the lock.
    pub(crate) fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("the locations' lock is never poisoned: nothing panics while holding it")
    }
}

/// Whether `a` and `b` are the same folder: the same path, or the same folder reached by two.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Whether the folder `root` holds an entry other than `marker`.
fn holds_other_than(root: &Path, marker: Option<&str>) -> Result<bool, Error> {
    let io_error = |source| Error::Io { path: root.to_owned(), source };
    for entry in std::fs::read_dir(root).map_err(io_error)? {
        let name = entry.map_err(io_error)?.file_name();
        if marker.is_none_or(|marker| name != marker) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The free space of the file system that holds `path`, for this user: what `statvfs` or `GetDiskFreeSpaceExW` says
/// a user without privileges may still write.
///
/// # Errors
///
/// The system's error for `path`.
pub fn free_bytes(path: &Path) -> std::io::Result<Bytes<u64>> {
    fs4::available_space(path).map(Bytes::new)
}

/// The size of the drive that holds `path`.
///
/// # Errors
///
/// The system's error when the drive's size does not read.
pub fn capacity_bytes(path: &Path) -> std::io::Result<Bytes<u64>> {
    fs4::total_space(path).map(Bytes::new)
}
