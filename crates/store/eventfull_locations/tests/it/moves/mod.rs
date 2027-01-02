//! Moves of real projects between locations: both shapes, a rename on one file system and a copy across two, cancels,
//! refusals, copies unlike their source, and the recovery of what a crash left.

#[cfg(unix)]
mod crash;
mod zyablik;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eventfull_core::{Actor, ActorId, ProjectId};
use eventfull_locations::{
    Differ, Error, LEFTOVER_DEPTH_DEFAULT, Location, LocationId, Locations, MoveError, MoveKind, MoveProgress, MoveRecords, MoveStep,
    MoveWatch, Moved, NoRecords, Project, ProjectShape, Recorded, Recovered, Refusal, init_base,
};
use eventfull_store::{ProjectFile, ProjectOptions};
use exact_units::Bytes;

use crate::{ANY, NOW, add_in, base_in};

/// The bytes of the larger file of every test project: three chunks of a copy and a part.
const BIG_BYTES: usize = 3 * 1024 * 1024 + 1234;

/// How a test project lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `s/projects/take/` holding `take.wwt`, `notes/a.txt`, `b.bin`.
    Folder,
    /// `2026/take.wwt` with `2026/take.files/` holding `notes/a.txt`, `b.bin`.
    File,
    /// `2026/take.wwt` alone.
    Bare,
}

impl Shape {
    const ALL: [Self; 3] = [Self::Folder, Self::File, Self::Bare];

    fn name(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::File => "file",
            Self::Bare => "bare",
        }
    }

    fn parse(name: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.name() == name).expect("a shape's name")
    }

    /// The project of this shape in `location`.
    fn project(self, location: LocationId) -> Project {
        match self {
            Self::Folder => Project {
                location,
                path: PathBuf::from("s/projects/take"),
                shape: ProjectShape::Folder { file: PathBuf::from("take.wwt") },
            },
            Self::File | Self::Bare => Project {
                location,
                path: PathBuf::from("2026/take.wwt"),
                shape: ProjectShape::File,
            },
        }
    }
}

/// Two locations of the tests: the base, and `ext` beside it or on another file system.
struct Two {
    _dirs: Vec<tempfile::TempDir>,
    locations: Locations,
    base: Location,
    ext: Location,
}

impl Two {
    /// The base and `ext` on one file system, where a move renames.
    fn near() -> Self {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let locations = base_in(ANY, dir.path());
        let ext = add_in(&locations, dir.path(), "ext");
        Self { base: locations.base(), ext, locations, _dirs: vec![dir] }
    }

    /// The base on the disk of the build and `ext` in `/dev/shm`, two file systems, where a move copies.
    fn across() -> Self {
        let near = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("a scratch folder on the build's disk");
        let far = tempfile::tempdir_in(far_root()).expect("a scratch folder on another file system");
        let locations = base_in(ANY, near.path());
        let ext = add_in(&locations, far.path(), "ext");
        assert!(
            !same_device(&near, &far),
            "the copy tests need two file systems: the build's disk and {}",
            far_root().display()
        );
        Self { base: locations.base(), ext, locations, _dirs: vec![near, far] }
    }

    fn of(across: bool) -> Self {
        if across { Self::across() } else { Self::near() }
    }
}

/// A folder on another file system than the build's disk.
fn far_root() -> PathBuf {
    let shm = Path::new("/dev/shm");
    if shm.is_dir() { shm.to_owned() } else { std::env::temp_dir() }
}

#[cfg(unix)]
fn same_device(a: &tempfile::TempDir, b: &tempfile::TempDir) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(a.path()).expect("a scratch folder").dev() == std::fs::metadata(b.path()).expect("a scratch folder").dev()
}

#[cfg(not(unix))]
fn same_device(_a: &tempfile::TempDir, _b: &tempfile::TempDir) -> bool {
    false
}

/// Creates a project file at `path` and returns its id.
fn project_file(path: &Path) -> ProjectId {
    std::fs::create_dir_all(path.parent().expect("a file in a folder")).expect("its folder");
    let mut options = ProjectOptions::new(Actor { id: ActorId(1), session: 1 }, "test");
    options.needs_known = eventfull_store::KnownNeeds::All;
    let project = ProjectFile::create(path, options).expect("a project");
    project.require_need("any").expect("a move takes a project whatever it needs of its reader");
    drop(project);
    ProjectFile::read_id(path).expect("its id")
}

/// Writes a project of `shape` into `root` and returns it with its id.
fn write_project(root: &Path, location: LocationId, shape: Shape) -> (Project, ProjectId) {
    let big: Vec<u8> = (0..BIG_BYTES).map(|i| u8::try_from(i * 7 % 251).expect("below 251")).collect();
    let (file, files) = match shape {
        Shape::Folder => (root.join("s/projects/take/take.wwt"), Some(root.join("s/projects/take"))),
        Shape::File => (root.join("2026/take.wwt"), Some(root.join("2026/take.files"))),
        Shape::Bare => (root.join("2026/take.wwt"), None),
    };
    let id = project_file(&file);
    if let Some(files) = files {
        std::fs::create_dir_all(files.join("notes")).expect("the folder of files");
        std::fs::write(files.join("notes/a.txt"), &big).expect("a file of the project");
        std::fs::write(files.join("b.bin"), b"bee").expect("a file of the project");
    }
    (shape.project(location), id)
}

/// Every file under `root` with its bytes, but the marker and what is in `.partial/`.
fn held(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("a folder of the location") {
            let path = entry.expect("an entry of the folder").path();
            let relative = path.strip_prefix(root).expect("a path under the root").to_owned();
            if relative == Path::new(ANY.marker) || relative == Path::new(".partial") {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(relative, std::fs::read(&path).expect("a file of the location"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// What is in `root`'s `.partial/`.
fn partial(root: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(root.join(".partial")) {
        Ok(entries) => entries.map(|e| e.expect("an entry of .partial").path()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The project file of `project` in `root`.
fn file_of(root: &Path, project: &Project) -> PathBuf {
    match &project.shape {
        ProjectShape::Folder { file } => root.join(&project.path).join(file),
        ProjectShape::File => root.join(&project.path),
    }
}

/// A watcher that notes the steps and the bytes, and cancels once the step `cancel_after` is taken.
#[derive(Default)]
struct Noted {
    steps: Vec<MoveStep>,
    bytes: Vec<(Bytes<u64>, Bytes<u64>)>,
    cancel_after: Option<MoveStep>,
}

impl MoveWatch for Noted {
    fn bytes(&mut self, done: Bytes<u64>, total: Bytes<u64>) {
        self.bytes.push((done, total));
    }

    fn cancelled(&self) -> bool {
        self.cancel_after.is_some_and(|at| self.steps.contains(&at))
    }

    fn taken(&mut self, step: MoveStep) {
        self.steps.push(step);
    }
}

/// The records of an app that keeps where each project is in a file, as Zyablik keeps it in a broadcast's record.
pub(crate) struct FileRecords(pub(crate) PathBuf);

impl FileRecords {
    /// The records in `path`, naming `at`.
    pub(crate) fn new(path: PathBuf, at: LocationId) -> Self {
        std::fs::write(&path, at.to_string()).expect("the records");
        Self(path)
    }

    /// The location they name.
    pub(crate) fn at(&self) -> LocationId {
        LocationId::parse(&std::fs::read_to_string(&self.0).expect("the records")).expect("a location id")
    }
}

impl MoveRecords for FileRecords {
    fn recorded(&self, moved: &Moved) -> Result<Recorded, Error> {
        let at = std::fs::read_to_string(&self.0).map_err(|e| Error::Record(Box::new(e)))?;
        let at = LocationId::parse(&at).ok_or_else(|| Error::Record("no location".into()))?;
        Ok(if at == moved.source.location {
            Recorded::Source
        } else if at == moved.copy.location {
            Recorded::Copy
        } else {
            Recorded::Elsewhere
        })
    }

    fn switch(&self, moved: &Moved) -> Result<(), Error> {
        let fresh = self.0.with_extension("new");
        std::fs::write(&fresh, moved.copy.location.to_string()).map_err(|e| Error::Record(Box::new(e)))?;
        std::fs::rename(&fresh, &self.0).map_err(|e| Error::Record(Box::new(e)))
    }
}

/// Records that refuse every switch.
struct Refusing;

impl MoveRecords for Refusing {
    fn recorded(&self, _moved: &Moved) -> Result<Recorded, Error> {
        Ok(Recorded::Source)
    }

    fn switch(&self, _moved: &Moved) -> Result<(), Error> {
        Err(Error::Record("the records are read-only".into()))
    }
}

/// Asserts that the project `before` is whole in `whole` and gone from `empty`, with nothing left behind.
fn one_whole(two: &Two, before: &BTreeMap<PathBuf, Vec<u8>>, whole: &Location, id: ProjectId, project: &Project) {
    let empty = if whole.id == two.base.id { &two.ext } else { &two.base };
    assert_eq!(held(&whole.root).keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>(), "in {}", whole.name);
    assert!(held(&whole.root) == *before, "the bytes in {}", whole.name);
    assert!(
        held(&empty.root).is_empty(),
        "left in {}: {:?}",
        empty.name,
        held(&empty.root).keys().collect::<Vec<_>>()
    );
    for location in [&two.base, &two.ext] {
        assert!(partial(&location.root).is_empty(), "left in {}: {:?}", location.name, partial(&location.root));
    }
    assert!(two.locations.leftovers(LEFTOVER_DEPTH_DEFAULT).expect("the leftovers").is_empty());
    assert_eq!(ProjectFile::read_id(&file_of(&whole.root, project)).expect("the project's id"), id);
}

#[test]
fn a_project_moves_in_every_shape_by_a_rename_and_by_a_copy() {
    for across in [false, true] {
        for shape in Shape::ALL {
            let two = Two::of(across);
            let (project, id) = write_project(&two.base.root, two.base.id, shape);
            let before = held(&two.base.root);
            let records = FileRecords::new(two.base.root.join("..").join("records"), two.base.id);
            let inode = file_inode(&file_of(&two.base.root, &project));
            let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
            let total = Bytes::new(before.values().map(|b| b.len() as u64).sum());
            assert_eq!((planned.total(), planned.kind(), planned.id()), (total, MoveKind::Move, id));
            let mut noted = Noted::default();
            let moved = planned.run(&two.locations, &mut noted, &records).unwrap();

            assert_eq!(moved, Project { location: two.ext.id, ..project.clone() }, "{shape:?} across {across}");
            assert_eq!(noted.steps, MoveStep::ALL, "{shape:?} across {across}");
            assert_eq!(records.at(), two.ext.id);
            assert_eq!(noted.bytes.last().copied(), Some((total, total)));
            one_whole(&two, &before, &two.ext, id, &moved);
            let renamed = file_inode(&file_of(&two.ext.root, &moved)) == inode;
            if cfg!(unix) {
                assert_eq!(renamed, !across, "{shape:?} across {across}: renamed on one file system");
            }
            if across {
                let reads = noted.bytes.iter().filter(|(done, _)| *done == total).count();
                assert_eq!(reads, 2, "the copy and the read-back each reach the total");
            }
        }
    }
}

/// The inode of the file `path`; 0 where the system has none.
fn file_inode(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).expect("the file").ino()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0
    }
}

#[test]
fn a_cancel_before_the_copy_is_placed_leaves_the_source_as_it_was() {
    for across in [false, true] {
        for shape in [Shape::Folder, Shape::Bare] {
            for at in MoveStep::ALL {
                let two = Two::of(across);
                let (project, id) = write_project(&two.base.root, two.base.id, shape);
                let before = held(&two.base.root);
                let mut noted = Noted { cancel_after: Some(at), ..Noted::default() };
                let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
                let ran = planned.run(&two.locations, &mut noted, &NoRecords);
                if at < MoveStep::Placed {
                    assert!(matches!(ran, Err(Error::Move(MoveError::Cancelled))), "{shape:?} at {at} across {across}: {ran:?}");
                    one_whole(&two, &before, &two.base, id, &project);
                } else {
                    assert_eq!(noted.steps, MoveStep::ALL, "{shape:?} at {at}: a placed copy runs to the end");
                    one_whole(&two, &before, &two.ext, id, &ran.unwrap());
                }
                // the lock went with the plan
                drop(ProjectFile::open(&file_of(&two.base.root, &project), test_options()).ok());
            }
        }
    }
}

fn test_options() -> ProjectOptions {
    ProjectOptions {
        needs_known: eventfull_store::KnownNeeds::All,
        ..ProjectOptions::new(Actor { id: ActorId(1), session: 2 }, "test")
    }
}

#[test]
fn a_progress_cancels_from_another_thread() {
    let two = Two::across();
    let (project, id) = write_project(&two.base.root, two.base.id, Shape::File);
    let before = held(&two.base.root);
    let progress = MoveProgress::new();
    progress.cancel();
    let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
    let ran = planned.run(&two.locations, &mut progress.clone(), &NoRecords);
    assert!(matches!(ran, Err(Error::Move(MoveError::Cancelled))), "{ran:?}");
    assert_eq!(progress.snapshot().taken, Some(MoveStep::Held));
    one_whole(&two, &before, &two.base, id, &project);
}

#[test]
fn a_record_that_does_not_switch_takes_the_copy_back() {
    for across in [false, true] {
        for shape in Shape::ALL {
            let two = Two::of(across);
            let (project, id) = write_project(&two.base.root, two.base.id, shape);
            let before = held(&two.base.root);
            let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
            let ran = planned.run(&two.locations, &mut Noted::default(), &Refusing);
            assert!(matches!(ran, Err(Error::Record(_))), "{shape:?}: {ran:?}");
            one_whole(&two, &before, &two.base, id, &project);
        }
    }
}

#[test]
fn a_move_is_refused_while_the_project_or_target_cannot_take_it() {
    let two = Two::across();
    let (project, _) = write_project(&two.base.root, two.base.id, Shape::Folder);
    let file = file_of(&two.base.root, &project);

    let here = two.locations.check_move(&project, two.base.id);
    assert!(matches!(here, Err(Error::Move(MoveError::Here { .. }))), "{here:?}");

    let writer = ProjectFile::open(&file, test_options()).unwrap();
    let busy = two.locations.check_move(&project, two.ext.id);
    assert!(matches!(busy, Err(Error::Move(MoveError::Busy { ref path })) if *path == file), "{busy:?}");
    drop(writer);
    two.locations.check_move(&project, two.ext.id).unwrap();

    two.locations.set_free_min(Bytes::new(u64::MAX / 2));
    let full = two.locations.check_move(&project, two.ext.id);
    assert!(matches!(full, Err(Error::Refused(Refusal::Full { .. }))), "{full:?}");
    two.locations.set_free_min(Bytes::new(0));

    std::fs::create_dir_all(two.ext.root.join("s/projects/take")).unwrap();
    let taken = two.locations.check_move(&project, two.ext.id);
    assert!(matches!(taken, Err(Error::Move(MoveError::Taken { .. }))), "{taken:?}");
    std::fs::remove_dir(two.ext.root.join("s/projects/take")).unwrap();

    std::fs::write(two.base.root.join("s/projects/take").join(ANY.move_file), "").unwrap();
    let unfinished = two.locations.check_move(&project, two.ext.id);
    assert!(matches!(unfinished, Err(Error::Move(MoveError::Unfinished { .. }))), "{unfinished:?}");
}

#[test]
fn a_move_is_refused_for_a_bad_path_or_location() {
    let two = Two::across();
    let (project, _) = write_project(&two.base.root, two.base.id, Shape::Folder);
    let bad = Project { path: PathBuf::from("../take"), ..project.clone() };
    assert!(matches!(two.locations.check_move(&bad, two.ext.id), Err(Error::Move(MoveError::BadPath { .. }))));
    let bad = Project {
        path: PathBuf::from("2026/take.txt"),
        shape: ProjectShape::File,
        ..project.clone()
    };
    assert!(matches!(two.locations.check_move(&bad, two.ext.id), Err(Error::Move(MoveError::BadPath { .. }))));
    let none = Project { path: PathBuf::from("s/projects/none"), ..project.clone() };
    assert!(matches!(two.locations.check_move(&none, two.ext.id), Err(Error::Io { .. })));

    let unknown = LocationId::from_bytes([9; 16]);
    assert!(matches!(two.locations.check_move(&project, unknown), Err(Error::Refused(Refusal::NoSuch { .. }))));
    std::fs::remove_file(two.ext.root.join(ANY.marker)).unwrap();
    assert!(matches!(two.locations.check_move(&project, two.ext.id), Err(Error::Offline { .. })));
}

/// A watcher that runs `then` once the step `at` is taken.
struct At<F: FnMut()> {
    at: MoveStep,
    then: F,
}

impl<F: FnMut()> MoveWatch for At<F> {
    fn bytes(&mut self, _done: Bytes<u64>, _total: Bytes<u64>) {}

    fn cancelled(&self) -> bool {
        false
    }

    fn taken(&mut self, step: MoveStep) {
        if step == self.at {
            (self.then)();
        }
    }
}

/// The one staged copy in `root`'s `.partial/`.
fn staged(root: &Path) -> PathBuf {
    let staged: Vec<_> = partial(root)
        .into_iter()
        .filter(|p| p.file_name().expect("a named entry").to_str().expect("a UTF-8 name").starts_with("move-"))
        .collect();
    assert_eq!(staged.len(), 1, "{staged:?}");
    staged.into_iter().next().expect("one staged copy")
}

#[test]
fn a_copy_whose_bytes_differ_is_refused() {
    let two = Two::across();
    let (project, id) = write_project(&two.base.root, two.base.id, Shape::Folder);
    let before = held(&two.base.root);
    let ext_root = two.ext.root.clone();
    let mut flip = At {
        at: MoveStep::Copied,
        then: || {
            let path = staged(&ext_root).join("notes/a.txt");
            let mut bytes = std::fs::read(&path).unwrap();
            *bytes.get_mut(BIG_BYTES / 2).expect("a byte in the middle") ^= 1;
            std::fs::write(&path, bytes).unwrap();
        },
    };
    let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
    let ran = planned.run(&two.locations, &mut flip, &NoRecords);
    assert!(matches!(ran, Err(Error::Move(MoveError::Differs { why: Differ::Hash, .. }))), "{ran:?}");
    one_whole(&two, &before, &two.base, id, &project);

    let mut extra = At {
        at: MoveStep::Copied,
        then: || std::fs::write(staged(&ext_root).join("extra"), b"x").unwrap(),
    };
    let planned = two.locations.plan_move(&project, two.ext.id).unwrap();
    let ran = planned.run(&two.locations, &mut extra, &NoRecords);
    assert!(matches!(ran, Err(Error::Move(MoveError::Differs { why: Differ::Listing, .. }))), "{ran:?}");
    one_whole(&two, &before, &two.base, id, &project);
}

/// A watcher that runs `then` at the first bytes it hears.
struct FirstBytes<F: FnMut()>(Option<F>);

impl<F: FnMut()> MoveWatch for FirstBytes<F> {
    fn bytes(&mut self, _done: Bytes<u64>, _total: Bytes<u64>) {
        if let Some(mut then) = self.0.take() {
            then();
        }
    }

    fn cancelled(&self) -> bool {
        false
    }

    fn taken(&mut self, _step: MoveStep) {}
}

#[test]
fn a_copy_from_another_library_takes_the_target_name_and_leaves_the_source() {
    let two = Two::across();
    let other_dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let other = init_base(&ANY, &other_dir.path().join("other"), "other", NOW).unwrap();
    let (mut source, id) = write_project(&other.root, other.id, Shape::File);
    std::fs::rename(other.root.join("2026/take.wwt"), other.root.join("2026/old.wwt")).unwrap();
    std::fs::rename(other.root.join("2026/take.files"), other.root.join("2026/old.files")).unwrap();
    source.path = PathBuf::from("2026/old.wwt");
    let before = held(&other.root);
    let target = Project {
        location: two.ext.id,
        path: PathBuf::from("imports/new.wwt"),
        shape: ProjectShape::File,
    };

    let planned = two.locations.plan_copy(&other, &source, &target).unwrap();
    assert_eq!(planned.kind(), MoveKind::Copy);
    let mut noted = Noted::default();
    assert_eq!(planned.run(&two.locations, &mut noted, &NoRecords).unwrap(), target);
    assert_eq!(
        noted.steps,
        [
            MoveStep::Copied,
            MoveStep::Verified,
            MoveStep::Placed,
            MoveStep::Switched,
            MoveStep::Done
        ]
    );
    assert!(held(&other.root) == before, "the source stays");
    let renamed: BTreeMap<PathBuf, Vec<u8>> = before
        .iter()
        .map(|(path, bytes)| {
            let path = path.to_str().unwrap().replace("2026/old", "imports/new");
            (PathBuf::from(path), bytes.clone())
        })
        .collect();
    assert!(held(&two.ext.root) == renamed, "{:?}", held(&two.ext.root).keys().collect::<Vec<_>>());
    assert_eq!(ProjectFile::read_id(&two.ext.root.join("imports/new.wwt")).unwrap(), id);
    assert_eq!(partial(&two.ext.root), Vec::<PathBuf>::new());

    // a source that turns into another project while it is copied: its files come first, then the project file
    let target = Project { path: PathBuf::from("imports/again.wwt"), ..target };
    let stranger = other_dir.path().join("stranger.wwt");
    project_file(&stranger);
    let old = other.root.join("2026/old.wwt");
    assert_eq!(
        std::fs::metadata(&stranger).unwrap().len(),
        std::fs::metadata(&old).unwrap().len(),
        "two new projects of one size"
    );
    let mut swap = FirstBytes(Some(|| std::fs::rename(&stranger, &old).unwrap()));
    let planned = two.locations.plan_copy(&other, &source, &target).unwrap();
    let ran = planned.run(&two.locations, &mut swap, &NoRecords);
    assert!(
        matches!(ran, Err(Error::Move(MoveError::NotTheProject { expected, .. })) if expected == id),
        "{ran:?}"
    );
    assert!(!two.ext.root.join("imports/again.wwt").exists());
    assert_eq!(partial(&two.ext.root), Vec::<PathBuf>::new());
}

#[test]
#[should_panic(expected = "the source of a copy is in the location given with it")]
fn a_copy_names_its_source_location() {
    let two = Two::near();
    let project = Shape::File.project(two.ext.id);
    let _refused = two.locations.plan_copy(&two.base, &project, &project);
}

/// Runs a move of `project` that stops as a crash would, once the step `at` is taken: the watcher panics, and nothing
/// of the move runs after.
fn crash_at(two: &Two, project: &Project, at: MoveStep, records: &dyn MoveRecords) {
    let planned = two.locations.plan_move(project, two.ext.id).expect("a plan");
    let mut stop = At { at, then: || std::panic::panic_any("a crash of the tests") };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| planned.run(&two.locations, &mut stop, records)));
    assert!(crashed.is_err(), "the move stopped at {at}");
}

#[test]
fn a_placed_copy_is_taken_back_when_its_source_was_written_after() {
    for across in [false, true] {
        let two = Two::of(across);
        let (project, id) = write_project(&two.base.root, two.base.id, Shape::Folder);
        let records = FileRecords::new(two.base.root.join("..").join("records"), two.base.id);
        crash_at(&two, &project, MoveStep::Placed, &records);
        if across {
            // written after the copy: a file of the source has another time
            let b = two.base.root.join("s/projects/take/b.bin");
            let file = std::fs::File::options().write(true).open(&b).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(7)).unwrap();
        }
        let before = held(&two.base.root);
        let recovered = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
        let copy = Project { location: two.ext.id, ..project.clone() };
        if across {
            assert_eq!(recovered, [Recovered::TakenBack { copy }]);
            one_whole(&two, &before, &two.base, id, &project);
            assert_eq!(records.at(), two.base.id);
        } else {
            // renamed: the source is gone, the move ends
            assert_eq!(recovered, [Recovered::Ended { copy: copy.clone() }]);
            assert_eq!(records.at(), two.ext.id);
            assert!(held(&two.base.root).is_empty());
        }
    }
}

#[test]
fn a_switched_copy_and_a_written_source_both_stay() {
    let two = Two::across();
    let (project, _) = write_project(&two.base.root, two.base.id, Shape::File);
    let records = FileRecords::new(two.base.root.join("..").join("records"), two.base.id);
    crash_at(&two, &project, MoveStep::Switched, &records);
    std::fs::write(two.base.root.join("2026/take.files/new.txt"), b"new").unwrap();
    let recovered = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
    let kept = two.ext.root.join("2026/take.files");
    assert_eq!(recovered, [Recovered::Kept { path: kept, why: eventfull_locations::KeptBecause::BothWritten }]);
    assert!(two.base.root.join("2026/take.wwt").is_file());
    assert!(two.ext.root.join("2026/take.wwt").is_file());
}

#[test]
fn a_copy_whose_source_is_offline_waits_for_it() {
    let two = Two::across();
    let (project, id) = write_project(&two.base.root, two.base.id, Shape::Folder);
    let far = two._dirs.get(1).expect("the far folder");
    let ext = add_in(&two.locations, far.path(), "ext2");
    let records = FileRecords::new(two.base.root.join("..").join("records"), two.ext.id);
    // the project is in `ext`, moving to `ext2`; `ext` goes offline after the copy is placed
    let at_ext = Project { location: two.ext.id, ..project.clone() };
    two.locations
        .plan_move(&project, two.ext.id)
        .unwrap()
        .run(&two.locations, &mut Noted::default(), &records)
        .unwrap();
    let planned = two.locations.plan_move(&at_ext, ext.id).unwrap();
    let mut stop = At {
        at: MoveStep::Placed,
        then: || std::panic::panic_any("a crash of the tests"),
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| planned.run(&two.locations, &mut stop, &records)));
    assert!(crashed.is_err());
    let marker = std::fs::read(two.ext.root.join(ANY.marker)).unwrap();
    std::fs::remove_file(two.ext.root.join(ANY.marker)).unwrap();

    let copy = Project { location: ext.id, ..project.clone() };
    let recovered = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
    assert_eq!(recovered, [Recovered::Switched { copy: copy.clone() }]);
    assert_eq!(records.at(), ext.id);
    let recovered = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
    let kept = ext.root.join("s/projects/take");
    assert_eq!(recovered, [Recovered::Kept { path: kept, why: eventfull_locations::KeptBecause::SourceOffline }]);

    std::fs::write(two.ext.root.join(ANY.marker), marker).unwrap();
    let recovered = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
    assert_eq!(recovered, [Recovered::Ended { copy }]);
    assert!(held(&two.ext.root).is_empty());
    assert_eq!(ProjectFile::read_id(&ext.root.join("s/projects/take/take.wwt")).unwrap(), id);
    assert_eq!(two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap(), []);
}

#[test]
fn a_half_placed_project_file_goes_back() {
    for across in [false, true] {
        let two = Two::of(across);
        let (project, id) = write_project(&two.base.root, two.base.id, Shape::File);
        let before = held(&two.base.root);
        crash_at(&two, &project, MoveStep::Placed, &NoRecords);
        // as a crash between the two renames of the place leaves it: the folder of files placed, the project file not
        let half = two.ext.root.join(".partial/move-take-half");
        std::fs::create_dir_all(&half).unwrap();
        std::fs::rename(two.ext.root.join("2026/take.wwt"), half.join("take.wwt")).unwrap();
        if !across {
            // a rename took the project file from the source
            std::fs::rename(half.join("take.wwt"), two.base.root.join("2026/take.wwt")).unwrap();
        }
        let recovered = two.locations.recover_moves(&NoRecords, LEFTOVER_DEPTH_DEFAULT).unwrap();
        let copy = Project { location: two.ext.id, ..project.clone() };
        assert!(recovered.contains(&Recovered::TakenBack { copy }), "{recovered:?}");
        one_whole(&two, &before, &two.base, id, &project);
    }
}

#[test]
fn a_copy_made_by_hand_is_no_leftover() {
    let two = Two::near();
    write_project(&two.base.root, two.base.id, Shape::Folder);
    let copy = two.ext.root.join("s/projects/take");
    std::fs::create_dir_all(copy.join("notes")).unwrap();
    for file in ["take.wwt", "notes/a.txt", "b.bin"] {
        std::fs::copy(two.base.root.join("s/projects/take").join(file), copy.join(file)).unwrap();
    }
    let before = (held(&two.base.root), held(&two.ext.root));
    assert_eq!(two.locations.recover_moves(&NoRecords, LEFTOVER_DEPTH_DEFAULT).unwrap(), []);
    assert_eq!((held(&two.base.root), held(&two.ext.root)), before);
}

#[test]
fn a_move_file_that_does_not_read_is_kept() {
    let two = Two::near();
    write_project(&two.base.root, two.base.id, Shape::Folder);
    let path = two.base.root.join("s/projects/take").join(ANY.move_file);
    std::fs::write(&path, "broadcast = 3").unwrap();
    let leftovers = two.locations.leftovers(LEFTOVER_DEPTH_DEFAULT).unwrap();
    assert!(
        matches!(&leftovers[..], [eventfull_locations::Leftover::Unreadable { path: p, error: Error::Move(MoveError::MoveFile { .. }) }] if *p == path)
    );
    let recovered = two.locations.recover_moves(&NoRecords, LEFTOVER_DEPTH_DEFAULT).unwrap();
    assert_eq!(
        recovered,
        [Recovered::Kept {
            path: path.clone(),
            why: eventfull_locations::KeptBecause::Unreadable
        }]
    );
    assert!(path.is_file());
    // past the depth the walk does not look
    assert!(two.locations.leftovers(2).unwrap().is_empty());
}
