//! The finder: real project files found by their ids, after a move by hand between locations.

use std::path::Path;

use eventfull_core::{Actor, ActorId, ProjectId};
use eventfull_locations::{FinderOptions, LocationsFinder};
use eventfull_store::{Finder, Found, ProjectFile, ProjectOptions};

use crate::{ANY, add_in, base_in};

/// Creates a project file at `path` and returns its id.
fn project_at(path: &Path) -> ProjectId {
    std::fs::create_dir_all(path.parent().expect("a file in a folder")).expect("its folder");
    let options = ProjectOptions::new(Actor { id: ActorId(1), session: 1 }, "test");
    let project = ProjectFile::create(path, options).expect("a project");
    drop(project);
    ProjectFile::read_id(path).expect("its id")
}

#[test]
fn a_project_moved_by_hand_to_another_location_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let ext = add_in(&locations, dir.path(), "ext");
    let base = locations.base();
    let file = base.root.join("2026/december/capture.wwt");
    let id = project_at(&file);
    let other = project_at(&base.root.join("other.wwt"));
    assert_ne!(id, other);

    let finder = LocationsFinder::new(locations.clone(), FinderOptions::default());
    assert_eq!(finder.locate(id), Some((base.id, file.clone())));
    assert!(matches!(finder.find(other, "other.wwt"), Found::Path(p) if p == base.root.join("other.wwt")));

    // moved by hand
    let moved = ext.root.join("old/capture.wwt");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&file, &moved).unwrap();
    assert_eq!(finder.locate(id), Some((ext.id, moved.clone())));
    assert!(matches!(finder.find(id, &file.to_string_lossy()), Found::Path(p) if p == moved));

    // its drive pulled: missing, though the finder had it
    std::fs::remove_file(ext.root.join(ANY.marker)).unwrap();
    assert!(matches!(finder.find(id, "capture.wwt"), Found::Missing));
    assert!(matches!(finder.find(ProjectId([7; 16]), "none.wwt"), Found::Missing));
}

#[test]
fn a_search_stays_within_its_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let locations = base_in(ANY, dir.path());
    let base = locations.base();
    let deep = project_at(&base.root.join("a/b/c/d/deep.wwt"));
    let hidden = project_at(&base.root.join(".trash/hidden.wwt"));
    let inside = project_at(&base.root.join("p.files/inside.wwt"));
    let shallow = project_at(&base.root.join("a/shallow.wwt"));
    std::fs::write(base.root.join("broken.wwt"), b"not a project").unwrap();

    let finder = LocationsFinder::new(locations.clone(), FinderOptions::default());
    for id in [deep, hidden, inside] {
        assert_eq!(finder.locate(id), None);
    }
    assert!(finder.locate(shallow).is_some());
    let deeper = LocationsFinder::new(locations.clone(), FinderOptions { depth_max: 4, ..FinderOptions::default() });
    assert!(deeper.locate(deep).is_some());
    let one_file = LocationsFinder::new(locations, FinderOptions { files_max: 1, depth_max: 4 });
    assert_eq!(one_file.locate(deep), None, "the broken file at the root uses up the budget");
}
