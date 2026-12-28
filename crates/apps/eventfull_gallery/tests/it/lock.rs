//! What Cargo.lock says of the link to logweaver (TL-382): one copy of each shared crate, and the timeline without the writer.

use std::collections::{BTreeMap, BTreeSet};

/// The workspace's lock file as built.
const LOCK: &str = include_str!("../../../../../Cargo.lock");
/// The repositories whose types cross between eventfull and logweaver, by how their crates' names begin.
const SHARED: [&str; 3] = ["eventfull", "logweaver", "ww_tape"];
/// logweaver's crates that build on eventfull's store and view.
const WRITER: [&str; 2] = ["logweaver", "logweaver_decoder"];

/// A package of the lock.
struct Package<'l> {
    name: &'l str,
    /// Its repository or registry; none for a crate of the workspace.
    source: Option<&'l str>,
    /// The names of what it depends on.
    dependencies: Vec<&'l str>,
}

fn packages(lock: &str) -> Vec<Package<'_>> {
    let value = |p, key: &str| str::lines(p).find_map(|l| l.strip_prefix(key)?.strip_prefix(" = \"")?.strip_suffix('"'));
    lock.split("[[package]]")
        .skip(1)
        .map(|p| Package {
            name: value(p, "name").expect("a package has a name"),
            source: value(p, "source"),
            // a dependency is ` "name",`, or ` "name version (source)",` where the name alone is not one package
            dependencies: p.lines().filter_map(|l| l.strip_prefix(" \"")?.split(['"', ' ']).next()).collect(),
        })
        .collect()
}

/// The shared crates that the lock holds more than once, each with where its copies come from.
fn doubled(lock: &str) -> Vec<String> {
    let mut copies: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for p in packages(lock).iter().filter(|p| SHARED.iter().any(|s| p.name.starts_with(s))) {
        copies.entry(p.name).or_default().push(p.source.unwrap_or("this workspace"));
    }
    let twice = copies.into_iter().filter(|(_, from)| from.len() > 1);
    twice.map(|(name, from)| format!("{name}: {}", from.join(" and "))).collect()
}

#[test]
fn the_build_holds_one_copy_of_each_shared_crate() {
    let twice = doubled(LOCK);
    assert!(
        twice.is_empty(),
        "Cargo.lock holds these crates twice, so their types do not fit together:\n  {}\n\
         An eventfull crate: add it to [patch.\"https://github.com/vhrdtech/eventfull\"] in Cargo.toml, with its path.\n\
         A logweaver or ww_tape crate: set every entry of that repository in Cargo.lock to one commit, then `cargo check --locked`.",
        twice.join("\n  ")
    );
}

#[test]
fn a_crate_held_twice_is_named_with_its_sources() {
    let lock = "[[package]]\nname = \"eventfull_core\"\nversion = \"1.0.0\"\n\n\
                [[package]]\nname = \"eventfull_core\"\nversion = \"1.0.0\"\nsource = \"git+https://example.org/eventfull#abc\"\n\n\
                [[package]]\nname = \"libm\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"libm\"\nversion = \"0.2.0\"\n";
    assert_eq!(doubled(lock), ["eventfull_core: this workspace and git+https://example.org/eventfull#abc"]);
}

#[test]
fn the_timeline_does_not_reach_the_writer() {
    let packages = packages(LOCK);
    let mut reached = BTreeSet::from(["eventfull_timeline"]);
    loop {
        let more: Vec<&str> = packages.iter().filter(|p| reached.contains(p.name)).flat_map(|p| p.dependencies.clone()).collect();
        let before = reached.len();
        reached.extend(more);
        if reached.len() == before {
            break;
        }
    }
    assert!(reached.contains("logweaver_marks"), "its marks are there, so the walk works");
    let writer: Vec<&str> = WRITER.into_iter().filter(|w| reached.contains(w)).collect();
    assert!(
        writer.is_empty(),
        "eventfull_timeline builds without the trace's writer, but the lock leads to {writer:?}"
    );
    let gallery = packages.iter().find(|p| p.name == "eventfull_gallery").expect("the gallery");
    assert!(WRITER.iter().all(|w| gallery.dependencies.contains(w)), "the gallery's feature trace links it");
}
