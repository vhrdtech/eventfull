//! Move files Zyablik 0.9.2 wrote: read unchanged, and the moves they record ended or taken back.

use std::path::{Path, PathBuf};

use eventfull_locations::{LEFTOVER_DEPTH_DEFAULT, LocationId, MoveRecord, Placing, Project, ProjectShape, Recovered, Sha256, init_base};
use exact_units::Bytes;
use exact_units::origins::UnixNanos;

use super::{FileRecords, project_file};
use crate::zyablik::ZYABLIK;
use crate::{NOW, add_in};

/// The broadcast whose project Zyablik 0.9.2 moved to write the fixtures.
const BROADCAST: &str = "alice-77942181ced3";

/// A move file of the fixtures, written by Zyablik 0.9.2's own `ProjectMove` after its copy was placed: `linked.toml`
/// on one file system, `copied.toml` across two.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/fixtures/zyablik-0.9.2/moves").join(name)
}

#[test]
fn zyablik_move_files_read_unchanged() {
    let linked = MoveRecord::read(&fixture("linked.toml")).unwrap().unwrap();
    assert_eq!(linked.name, BROADCAST);
    assert_eq!(linked.from, LocationId::parse("e29f94d8cb323641f8861224a7daa5d9").unwrap());
    assert_eq!((linked.placing, linked.file_shape, linked.copy), (Placing::Linked, false, false));
    assert_eq!((linked.source.as_deref(), linked.file.as_deref()), (None, None));
    let files: Vec<_> = linked.files.iter().map(|f| (f.path.as_str(), f.size, f.modified, f.sha256)).collect();
    let at = UnixNanos::from_raw(1_797_669_828_778_158_463);
    assert_eq!(
        files,
        [
            ("alice-77942181ced3.wwt", Bytes::new(7), at, None),
            ("fetch/chat.json", Bytes::new(15), at, None)
        ]
    );

    let copied = MoveRecord::read(&fixture("copied.toml")).unwrap().unwrap();
    assert_eq!(copied.placing, Placing::Copied);
    let hashes: Vec<_> = copied.files.iter().map(|f| f.sha256).collect();
    let expected = [
        "244210e48437b6556980a70249a99369934a352429034cef9d7bd253b3bf2c01",
        "5e4ce7b36ba37b78a5d5f9fd08e6b7b54ba6879d651aa46ec9e1d6fa24ebe30a",
    ];
    assert_eq!(hashes, expected.map(Sha256::parse));
    assert_eq!(Some(Sha256::of(b"project")), Sha256::parse(expected[0]), "Zyablik's project file held `project`");
    assert_eq!(MoveRecord::read(&fixture("missing.toml")).unwrap(), None, "no move file, no move");
}

/// The nanoseconds since 1970 at which the file `path` was last written.
fn mtime(path: &Path) -> i64 {
    let since = std::fs::metadata(path)
        .expect("the file")
        .modified()
        .expect("its time")
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a time after 1970");
    i64::try_from(since.as_nanos()).expect("a time before 2262")
}

/// The fixture `name` with its location and its files' sizes and times replaced by those of the source folder
/// `source` in the location `from`: Zyablik's lines, as it writes them for this move.
fn fixture_for(name: &str, from: LocationId, source: &Path) -> String {
    let text = std::fs::read_to_string(fixture(name)).expect("the fixture");
    let wwt = source.join(format!("{BROADCAST}.wwt"));
    let chat = source.join("fetch/chat.json");
    let mut lines = Vec::new();
    let mut entry = 0;
    for line in text.lines() {
        lines.push(if line.starts_with("from = ") {
            format!("from = \"{from}\"")
        } else if line.starts_with("size_bytes = 7") {
            format!("size_bytes = {}", std::fs::metadata(&wwt).expect("the project file").len())
        } else if line.starts_with("mtime_ns = ") {
            entry += 1;
            format!("mtime_ns = {}", mtime(if entry == 1 { &wwt } else { &chat }))
        } else if line.starts_with("sha256 = \"2442") {
            format!("sha256 = \"{}\"", Sha256::of(&std::fs::read(&wwt).expect("the project file")))
        } else {
            line.to_owned()
        });
    }
    lines.push(String::new());
    lines.join("\n")
}

/// A Zyablik library with the broadcast's project in its base and a location `ext1` for its copy.
struct Library {
    _dir: tempfile::TempDir,
    locations: eventfull_locations::Locations,
    base: eventfull_locations::Location,
    ext: eventfull_locations::Location,
    source: PathBuf,
    copy: PathBuf,
}

fn library() -> Library {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let base = init_base(&ZYABLIK, &dir.path().join("base"), "base", NOW).expect("the base");
    let locations = eventfull_locations::Locations::new(ZYABLIK, base.clone(), Vec::new()).expect("the locations");
    let ext = add_in(&locations, dir.path(), "ext1");
    let relative = format!("alice/projects/{BROADCAST}");
    let source = base.root.join(&relative);
    project_file(&source.join(format!("{BROADCAST}.wwt")));
    std::fs::create_dir_all(source.join("fetch")).expect("the folder");
    std::fs::write(source.join("fetch/chat.json"), b"{\"messages\":[]}").expect("a file of the project");
    let copy = ext.root.join(&relative);
    Library { _dir: dir, locations, base, ext, source, copy }
}

fn project(location: LocationId) -> Project {
    Project {
        location,
        path: PathBuf::from(format!("alice/projects/{BROADCAST}")),
        shape: ProjectShape::Folder { file: PathBuf::from(format!("{BROADCAST}.wwt")) },
    }
}

#[test]
fn a_linked_zyablik_move_ends_whether_or_not_its_record_switched() {
    for switched in [false, true] {
        let library = library();
        std::fs::create_dir_all(library.copy.join("fetch")).unwrap();
        for file in [format!("{BROADCAST}.wwt"), "fetch/chat.json".to_owned()] {
            std::fs::hard_link(library.source.join(&file), library.copy.join(&file)).unwrap();
        }
        let text = fixture_for("linked.toml", library.base.id, &library.source);
        std::fs::write(library.copy.join(ZYABLIK.move_file), text).unwrap();
        let recorded = if switched { library.ext.id } else { library.base.id };
        let records = FileRecords::new(library._dir.path().join("records"), recorded);

        let recovered = library.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
        assert_eq!(recovered, [Recovered::Ended { copy: project(library.ext.id) }]);
        assert!(!library.source.exists());
        assert!(!library.copy.join(ZYABLIK.move_file).exists());
        assert_eq!(std::fs::read(library.copy.join("fetch/chat.json")).unwrap(), b"{\"messages\":[]}");
        assert_eq!(records.at(), library.ext.id);
    }
}

#[test]
fn a_zyablik_copy_is_taken_back_when_its_source_gained_a_file() {
    let library = library();
    std::fs::create_dir_all(library.copy.join("fetch")).unwrap();
    for file in [format!("{BROADCAST}.wwt"), "fetch/chat.json".to_owned()] {
        std::fs::copy(library.source.join(&file), library.copy.join(&file)).unwrap();
    }
    let text = fixture_for("copied.toml", library.base.id, &library.source);
    std::fs::write(library.copy.join(ZYABLIK.move_file), text).unwrap();
    std::fs::write(library.source.join("fetch/later.json"), b"{}").unwrap();
    let records = FileRecords::new(library._dir.path().join("records"), library.base.id);

    let recovered = library.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
    assert_eq!(recovered, [Recovered::TakenBack { copy: project(library.ext.id) }]);
    assert!(!library.copy.exists());
    assert!(library.source.join("fetch/later.json").is_file());
    assert_eq!(records.at(), library.base.id);
}
