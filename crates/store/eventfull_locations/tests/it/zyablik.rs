//! Markers Zyablik 0.9.2 wrote, read unchanged: its base and a location it added, copied from the fixtures.

use std::path::{Path, PathBuf};

use eventfull_locations::{App, Change, LocationId, Locations, Marker, Membership, ScanRoot, init_base};
use exact_units::origins::UnixSecs;

use crate::NOW;

/// Zyablik's marker, as Zyablik names it.
pub(crate) const ZYABLIK: App = App {
    marker: ".zyablik-library.toml",
    head: "A location of a Zyablik library. Zyablik writes into this folder only while this file is in it.",
    membership: Membership::BaseLibrary,
    move_file: ".zyablik-move.toml",
    move_head: "A move of this project between locations of a Zyablik library has not ended. Zyablik removes this file when it ends.",
};

/// The fixtures, written by Zyablik 0.9.2's own `LocalLibrary::create` and `Library::add`.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/fixtures/zyablik-0.9.2").join(name)
}

/// Copies the fixture `name` into `dir`.
fn copied(name: &str, dir: &Path) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).expect("a folder");
    std::fs::copy(fixture(name).join(ZYABLIK.marker), root.join(ZYABLIK.marker)).expect("the fixture copied");
    root
}

#[test]
fn zyablik_markers_read_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let base_root = copied("base", dir.path());
    let media = dir.path().join("media");
    let ext_root = copied("ext1", &media);
    let before: Vec<Vec<u8>> = [&base_root, &ext_root].iter().map(|r| std::fs::read(r.join(ZYABLIK.marker)).unwrap()).collect();

    let library = LocationId::parse("5ce591fc985b09fec76ea759b863c2c6").unwrap();
    let marker = Marker::read(&ZYABLIK, &ext_root).unwrap().unwrap();
    let ext1 = LocationId::parse("bbcb4a760c1ab3052958f336ffbd0fc6").unwrap();
    assert_eq!((marker.id, marker.library, marker.name.as_str()), (ext1, Some(library), "ext1"));
    assert_eq!(marker.created, UnixSecs::from_raw(1_764_633_600));

    let base = init_base(&ZYABLIK, &base_root, "another name", NOW).unwrap();
    assert_eq!((base.id, base.name.as_str()), (library, "base"));
    let locations = Locations::new(ZYABLIK, base, Vec::new()).unwrap();
    let refresh = locations.refresh(&[ScanRoot::Mounts(media)]);
    assert!(refresh.changes.contains(&Change::New(ext1)), "{refresh:?}");
    let ext = locations.location(ext1).unwrap();
    assert_eq!((ext.name.as_str(), ext.root.clone()), ("ext1", ext_root.clone()));
    assert_eq!(locations.online(&ext), Ok(()));

    let after: Vec<Vec<u8>> = [&base_root, &ext_root].iter().map(|r| std::fs::read(r.join(ZYABLIK.marker)).unwrap()).collect();
    assert_eq!(after, before);
}

/// A location added for Zyablik has the lines Zyablik 0.9.2 writes, in its order.
#[test]
fn a_location_added_for_zyablik_has_its_markers_shape() {
    let dir = tempfile::tempdir().unwrap();
    let base = init_base(&ZYABLIK, &dir.path().join("base"), "base", NOW).unwrap();
    let locations = Locations::new(ZYABLIK, base.clone(), Vec::new()).unwrap();
    std::fs::create_dir(dir.path().join("ext")).unwrap();
    let ext = locations.add(&dir.path().join("ext"), "ext1", NOW).unwrap();
    let ours = std::fs::read_to_string(ext.root.join(ZYABLIK.marker)).expect("the fixture copied");
    let theirs = std::fs::read_to_string(fixture("ext1").join(ZYABLIK.marker))
        .unwrap()
        .replace("bbcb4a760c1ab3052958f336ffbd0fc6", &ext.id.to_string())
        .replace("5ce591fc985b09fec76ea759b863c2c6", &base.id.to_string())
        .replace("1764633600", &NOW.raw().to_string());
    assert_eq!(ours, theirs);
}
