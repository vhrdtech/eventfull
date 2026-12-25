//! Locations: the base, add, remove, forget, offline for each reason, the gate, free space, the new-projects target.

use std::path::Path;
use std::sync::Arc;

use eventfull_locations::{Error, Fallback, Location, LocationGate, LocationId, Locations, Marker, Offline, Refusal, init_base};
use exact_units::Bytes;

use crate::{ANY, NOW, OWN, add_in, base_in, tree};

#[test]
fn a_base_gets_its_marker_once_and_keeps_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Scopewright");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("capture.wwt"), b"x").unwrap();
    let base = init_base(&ANY, &root, "Home", NOW).unwrap();
    let marker = Marker::read(&ANY, &root).unwrap().unwrap();
    assert_eq!((marker.id, marker.library, marker.name.as_str(), marker.created), (base.id, None, "Home", NOW));
    // a second start finds the same base under the name its marker holds
    let again = init_base(&ANY, &root, "Other", NOW).unwrap();
    assert_eq!(again, base);
    assert!(root.join("capture.wwt").exists());
    // a folder that does not exist yet is made
    let made = init_base(&ANY, &dir.path().join("new/base"), "base", NOW).unwrap();
    assert!(Marker::read(&ANY, &made.root).unwrap().is_some());
    // a base's marker names its own library when the app keeps libraries apart
    let own = init_base(&OWN, &dir.path().join("own"), "base", NOW).unwrap();
    assert_eq!(Marker::read(&OWN, &own.root).unwrap().unwrap().library, Some(own.id));
}

#[test]
fn a_base_is_never_written_over_a_foreign_marker() {
    let dir = tempfile::tempdir().unwrap();
    let theirs = init_base(&ANY, &dir.path().join("theirs"), "theirs", NOW).unwrap();
    let refused = init_base(&OWN, &theirs.root, "base", NOW).unwrap_err();
    assert!(matches!(refused, Error::Refused(Refusal::OtherLibrary { library: None, .. })), "{refused}");
    std::fs::write(theirs.root.join(ANY.marker), b"not a marker").unwrap();
    assert!(matches!(init_base(&ANY, &theirs.root, "base", NOW), Err(Error::Marker { .. })));
    assert_eq!(std::fs::read(theirs.root.join(ANY.marker)).unwrap(), b"not a marker");
    for (root, name) in [(dir.path().join("b"), " base"), (Path::new("relative").to_owned(), "base")] {
        assert!(matches!(init_base(&ANY, &root, name, NOW), Err(Error::Refused(_))), "{root:?} {name:?}");
    }
}

#[test]
fn a_location_is_added_to_an_empty_folder_once_and_shows_online() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "Big SSD");
    let marker = Marker::read(&ANY, &ext.root).unwrap().unwrap();
    assert_eq!((marker.id, marker.library, marker.name.as_str()), (ext.id, None, "Big SSD"));
    assert_eq!(locations.seen(), vec![ext.clone()]);
    assert_eq!(locations.online(&ext), Ok(()));
    let states = locations.states();
    let [home, drive] = states.as_slice() else {
        panic!("two locations: {states:?}")
    };
    assert_eq!((home.base, home.new_projects, home.online.clone()), (true, true, Ok(())));
    assert_eq!((drive.base, drive.new_projects, drive.online.clone()), (false, false, Ok(())));
    assert!(drive.free.is_some_and(|f| f.get() > 0), "{states:?}");
    assert!(drive.capacity.zip(drive.free).is_some_and(|(size, free)| size >= free), "{states:?}");
    assert_eq!(locations.location(ext.id), Some(ext));
    assert_eq!(locations.location(LocationId::new_random()), None);
}

#[test]
fn a_folder_with_files_or_known_or_no_folder_is_not_added() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "ext");
    let refused = |root: &Path, name: &str| match locations.add(root, name, NOW) {
        Err(Error::Refused(refusal)) => refusal,
        other => panic!("{root:?}: {other:?}"),
    };
    std::fs::create_dir(dir.path().join("films")).unwrap();
    std::fs::write(dir.path().join("films/film.mkv"), b"x").unwrap();
    assert!(matches!(refused(&dir.path().join("films"), "films"), Refusal::NotEmpty { .. }));
    assert!(!dir.path().join("films").join(ANY.marker).exists());
    assert!(matches!(refused(&ext.root, "again"), Refusal::Known { .. }));
    assert!(matches!(refused(&dir.path().join("base"), "again"), Refusal::Known { .. }));
    assert!(matches!(refused(Path::new("relative"), "x"), Refusal::NotAFolder { .. }));
    assert!(matches!(refused(&dir.path().join("none"), "x"), Refusal::NotAFolder { .. }));
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    assert!(matches!(refused(&dir.path().join("empty"), ""), Refusal::BadName { .. }));
    assert_eq!(tree(&dir.path().join("empty")), Vec::<std::path::PathBuf>::new());
}

/// A drive made on another PC is a location as soon as its folder is added or found: no step adopts it, and its
/// marker is not written.
#[test]
fn a_drive_made_elsewhere_is_a_location_under_its_own_name() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = base_in(ANY, &dir.path().join("pc2"));
    let drive = add_in(&elsewhere, dir.path(), "drive");
    let before = std::fs::read(drive.root.join(ANY.marker)).unwrap();

    let here = base_in(ANY, dir.path());
    let taken = here.add(&drive.root, "a name not used", NOW).unwrap();
    assert_eq!(taken, drive);
    assert_eq!(here.online(&taken), Ok(()));
    assert_eq!(std::fs::read(drive.root.join(ANY.marker)).unwrap(), before);
}

/// An app that keeps libraries apart refuses another library's drive, and shows it offline when a seen location's
/// folder holds one.
#[test]
fn a_drive_of_another_library_is_refused_where_the_app_keeps_libraries_apart() {
    let dir = tempfile::tempdir().unwrap();
    let theirs = base_in(OWN, &dir.path().join("pc2"));
    let drive = add_in(&theirs, dir.path(), "drive");
    assert_eq!(Marker::read(&OWN, &drive.root).unwrap().unwrap().library, Some(theirs.base().id));

    let ours = base_in(OWN, dir.path());
    let refused = ours.add(&drive.root, "drive", NOW).unwrap_err();
    assert!(
        matches!(&refused, Error::Refused(Refusal::OtherLibrary { library: Some(l), .. }) if *l == theirs.base().id),
        "{refused}"
    );
    let seen = Locations::new(OWN, ours.base(), vec![drive.clone()]).unwrap();
    assert_eq!(seen.online(&drive), Err(Offline::OtherLibrary { library: Some(theirs.base().id) }));
}

#[test]
fn a_location_is_offline_for_each_reason_and_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "ext");

    // the drive is unplugged: its mount point is an empty folder
    std::fs::remove_file(ext.root.join(ANY.marker)).unwrap();
    assert_eq!(locations.online(&ext), Err(Offline::NoMarker));
    let refused = locations.writable(&ext).unwrap_err();
    assert!(matches!(refused, Error::Offline { why: Offline::NoMarker, .. }), "{refused}");
    let state = locations.states().into_iter().find(|s| s.location.id == ext.id).unwrap();
    assert_eq!((state.free, state.capacity), (None, None), "an offline drive's space is not read");
    // the folder is gone
    std::fs::remove_dir(&ext.root).unwrap();
    assert_eq!(locations.online(&ext), Err(Offline::NoMarker));

    // another drive is mounted at the same path
    let other = Locations::new(ANY, locations.base(), Vec::new()).unwrap();
    let stranger = add_in(&other, dir.path(), "ext");
    assert_eq!(stranger.root, ext.root);
    assert_eq!(locations.online(&ext), Err(Offline::OtherMarker { found: stranger.id }));

    // its marker does not read
    std::fs::write(ext.root.join(ANY.marker), b"id = 1").unwrap();
    assert!(matches!(locations.online(&ext), Err(Offline::Unreadable(_))));
    assert_eq!(tree(&ext.root), vec![std::path::PathBuf::from(ANY.marker)]);

    // the gate holds it offline
    let gated = base_in(ANY, &dir.path().join("gated"));
    let held = add_in(&gated, dir.path(), "held");
    gated.set_gate(Arc::new(Hold("held")));
    assert_eq!(gated.online(&held), Err(Offline::Gate("files of a removed thing are still there".to_owned())));
    assert_eq!(gated.online(&gated.base()), Ok(()));
}

/// Holds the location named by its text offline.
#[derive(Debug)]
struct Hold(&'static str);

impl LocationGate for Hold {
    fn admit(&self, location: &Location) -> Result<(), String> {
        if location.name == self.0 {
            Err("files of a removed thing are still there".to_owned())
        } else {
            Ok(())
        }
    }
}

#[test]
fn new_projects_go_to_their_location_while_it_has_room() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "ext");
    let target = locations.new_projects(Fallback::Refuse).unwrap();
    assert_eq!((target.location, target.instead.is_none()), (locations.base(), true));

    locations.set_new_projects(Some(ext.id)).unwrap();
    assert_eq!(locations.new_projects_location(), Some(ext.id));
    assert_eq!(locations.states().iter().map(|s| s.new_projects).collect::<Vec<_>>(), [false, true]);
    assert_eq!(locations.new_projects(Fallback::Refuse).unwrap().location, ext);

    // full: refused, and the base is full too
    locations.set_free_min(Bytes::new(u64::MAX));
    let refused = locations.new_projects(Fallback::Refuse).unwrap_err();
    assert!(matches!(refused, Error::Refused(Refusal::Full { .. })), "{refused}");
    assert!(matches!(locations.new_projects(Fallback::Base), Err(Error::Refused(Refusal::Full { .. }))));

    let unknown = locations.set_new_projects(Some(LocationId::new_random()));
    assert!(matches!(unknown, Err(Error::Refused(Refusal::NoSuch { .. }))), "{unknown:?}");
    locations.set_new_projects(Some(locations.base().id)).unwrap();
    assert_eq!(locations.new_projects_location(), None);
}

#[test]
fn new_projects_go_to_the_base_while_their_location_is_offline() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "ext");
    locations.set_new_projects(Some(ext.id)).unwrap();
    std::fs::remove_file(ext.root.join(ANY.marker)).unwrap();
    assert!(matches!(locations.new_projects(Fallback::Refuse), Err(Error::Offline { .. })));
    let target = locations.new_projects(Fallback::Base).unwrap();
    assert_eq!(target.location, locations.base());
    assert!(
        matches!(target.instead, Some(Error::Offline { why: Offline::NoMarker, .. })),
        "{:?}",
        target.instead
    );
    assert_eq!(tree(&ext.root), Vec::<std::path::PathBuf>::new());
}

/// A full location refuses a new project with its cause named once.
#[test]
fn a_full_location_names_its_cause_once() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    locations.set_free_min(Bytes::new(u64::MAX));
    let refused = locations.new_projects(Fallback::Refuse).unwrap_err();
    let mut chain = refused.to_string();
    let mut cause = std::error::Error::source(&refused);
    while let Some(e) = cause {
        chain.push_str(": ");
        chain.push_str(&e.to_string());
        cause = e.source();
    }
    assert_eq!(chain.matches("to leave free").count(), 1, "{chain}");
}

/// The refusal of a call that returns a location.
fn refused(r: Result<Location, Error>) -> Refusal {
    match r {
        Err(Error::Refused(refusal)) => refusal,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_base_an_unknown_id_and_the_new_projects_target_stay() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let a = add_in(&locations, dir.path(), "a");
    assert_eq!(refused(locations.remove(locations.base().id)), Refusal::Base);
    assert_eq!(refused(locations.forget(locations.base().id)), Refusal::Base);
    let unknown = LocationId::new_random();
    assert_eq!(refused(locations.remove(unknown)), Refusal::NoSuch { id: unknown });
    locations.set_new_projects(Some(a.id)).unwrap();
    assert!(matches!(refused(locations.remove(a.id)), Refusal::NewProjects { .. }));
    assert!(matches!(refused(locations.forget(a.id)), Refusal::NewProjects { .. }));
}

#[test]
fn a_removed_location_loses_its_marker() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let a = add_in(&locations, dir.path(), "a");
    let b = add_in(&locations, dir.path(), "b");
    std::fs::write(a.root.join("capture.wwt"), b"x").unwrap();
    assert!(matches!(refused(locations.remove(a.id)), Refusal::HoldsFiles { .. }));
    std::fs::remove_file(a.root.join("capture.wwt")).unwrap();
    assert_eq!(locations.remove(a.id).unwrap(), a);
    assert_eq!(tree(&a.root), Vec::<std::path::PathBuf>::new());
    assert_eq!(locations.seen(), vec![b.clone()]);
    std::fs::rename(&b.root, dir.path().join("unplugged")).unwrap();
    assert!(matches!(locations.remove(b.id), Err(Error::Offline { .. })));
}

#[test]
fn a_forgotten_location_keeps_its_marker() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let b = add_in(&locations, dir.path(), "b");
    // online: a forget would not last
    assert!(matches!(refused(locations.forget(b.id)), Refusal::Online { .. }));
    std::fs::rename(&b.root, dir.path().join("unplugged")).unwrap();
    assert_eq!(locations.forget(b.id).unwrap(), b);
    assert_eq!(locations.seen(), Vec::new());
    assert!(dir.path().join("unplugged").join(ANY.marker).exists());
}

#[test]
fn the_seen_list_is_checked_when_it_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let a = add_in(&locations, dir.path(), "a");
    let base = locations.base();
    let again = Locations::new(ANY, base.clone(), locations.seen()).unwrap();
    assert_eq!(again.all(), vec![base.clone(), a.clone()]);
    for seen in [
        vec![a.clone(), a.clone()],
        vec![base.clone()],
        vec![Location { root: "relative".into(), ..a.clone() }],
        (0..=eventfull_locations::LOCATIONS_MAX)
            .map(|_| Location { id: LocationId::new_random(), ..a.clone() })
            .collect(),
    ] {
        assert!(matches!(Locations::new(ANY, base.clone(), seen), Err(Error::Refused(_))));
    }
}
