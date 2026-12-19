//! eventfull_locations over temp folders: locations, discovery and the watch, the finder, moves, Zyablik's files.

mod discover;
mod finder;
mod locations;
mod moves;
mod zyablik;

use std::path::{Path, PathBuf};

use eventfull_locations::{App, Location, Locations, Membership, init_base};
use exact_units::origins::UnixSecs;

/// An app whose every marker is a location, as Scopewright's.
const ANY: App = App {
    marker: ".test-library.toml",
    head: "A location of the tests.",
    membership: Membership::AnyMarker,
    move_file: ".test-move.toml",
    move_head: "A move of the tests.",
};

/// An app that takes only its own library's markers, as Zyablik.
const OWN: App = App {
    marker: ".test-library.toml",
    head: "A location of the tests.",
    membership: Membership::BaseLibrary,
    move_file: ".test-move.toml",
    move_head: "A move of the tests.",
};

/// The time every marker of the tests is written at.
const NOW: UnixSecs<i64> = UnixSecs::from_raw(1_766_102_400);

/// The locations of `app` with their base in `dir/base`.
fn base_in(app: App, dir: &Path) -> Locations {
    let base = init_base(&app, &dir.join("base"), "base", NOW).expect("a base");
    Locations::new(app, base, Vec::new()).expect("its locations")
}

/// Makes the empty folder `name` in `dir` and adds it as a location of `locations`.
fn add_in(locations: &Locations, dir: &Path, name: &str) -> Location {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).expect("a folder");
    locations.add(&root, name, NOW).expect("a location")
}

/// Every file and folder under `dir`, relative to it, in order.
fn tree(dir: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a folder that reads") {
            let path = entry.expect("an entry").path();
            out.push(path.strip_prefix(root).expect("a path under the root").to_owned());
            if path.is_dir() {
                walk(root, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}
