//! ef's tests: the binary run as a person runs it, on projects made here.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod asks;

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use eventfull_core::{Actor, ActorId, AnchorOwned, CallOwned, EntryOwned, OnOwned, Place, TypedItemOwned, UserItemOwned};
use eventfull_store::{ProjectLayout, ProjectOptions, Store, StoreOptions};
use eventfull_time::{ClockKey, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, FileBlocks};

const ME: Actor = Actor { id: ActorId(7), session: 1 };

fn options() -> StoreOptions {
    StoreOptions::new(ProjectOptions::new(ME, "test"))
}

/// A marker with text `text`, put on the project.
fn marker(store: &Store, text: &str) {
    let anchor = AnchorOwned {
        clock: ClockKey(1),
        place: Place::At(Tick(1)),
        on: OnOwned::Time,
        run: None,
    };
    let payload = TypedItemOwned {
        ty: eventfull_core::type_ref_owned("Marker"),
        value: text.as_bytes().to_vec(),
    };
    let put = |id| {
        CallOwned::PutItem(UserItemOwned {
            id,
            anchors: vec![anchor],
            parent: None,
            payload,
            based_on: None,
            attachments: Vec::new(),
        })
    };
    store.call_made_as(ME, |_, id| Ok::<_, Infallible>(put(id))).expect("marker");
}

/// A project of `markers` markers.
fn project(root: &Path, name: &str, markers: usize) -> PathBuf {
    let path = root.join(name);
    let store = Store::open(&path, options()).expect("open");
    (0..markers).for_each(|n| marker(&store, &format!("m{n}")));
    store.close().expect("close");
    path
}

/// Write the project at `path` on past a cut while its markers and the slots after them do not read, then have them read again.
fn lose_markers(path: &Path) {
    let bytes = std::fs::read(path).expect("read");
    let mut hidden = Vec::new();
    let mut buf = Vec::new();
    let mut blocks = FileBlocks::new(&bytes[..]);
    while let Some(block) = blocks.next_block() {
        let block = block.expect("a good block");
        let kind = block.kind;
        let holds =
            kind.holds_records()
                && block.decode(&mut buf).expect("decodes").records().any(|r| {
                    EntryOwned::from_ww_bytes_owned(r.expect("a record").item).is_ok_and(|e| matches!(e.call, CallOwned::PutItem(_)))
                });
        if holds || (kind == BlockKind::KeyedPuts && !hidden.is_empty()) {
            hidden.push(usize::try_from(blocks.offset()).expect("in memory"));
        }
    }
    assert!(!hidden.is_empty(), "the markers' blocks");
    let flip = || {
        let mut bytes = std::fs::read(path).expect("read");
        for at in &hidden {
            if let Some(b) = bytes.get_mut(at + 20) {
                *b ^= 0xff;
            }
        }
        std::fs::write(path, bytes).expect("write");
    };
    flip();
    let store = Store::open(path, options()).expect("open");
    store.cut().expect("cut");
    store.close().expect("close");
    flip();
}

/// The binary's `check`: its exit code, stdout and stderr.
fn check(args: &[&str], projects: &[&Path]) -> (Option<i32>, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ef"));
    let o: Output = c.env("NO_COLOR", "1").arg("check").args(args).args(projects).output().expect("the binary ran");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code(), text(&o.stdout), text(&o.stderr))
}

#[test]
fn a_whole_project_exits_with_0_and_is_only_read() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project(root.path(), "p.wwt", 2);
    let before = std::fs::read(&path).expect("read");
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("p.wwt  whole: the state holds every call"), "{out}");
    assert!(out.contains("no compact is noted in it"), "{out}");
    let row = out.lines().find(|l| l.contains("labels, markers")).expect("the markers are counted");
    assert_eq!(row.split_whitespace().rev().take(3).collect::<Vec<_>>(), ["2", "2", "2"], "{out}");
    assert!(err.contains("reading ") && err.contains("comparing "), "a line a step off a terminal: {err}");
    assert_eq!(std::fs::read(&path).expect("read"), before);
}

#[test]
fn a_damaged_project_exits_with_1_and_names_every_call() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project(root.path(), "p.wwt", 25);
    lose_markers(&path);
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(out.contains("damaged: the state lacks 25 calls; repairable"), "{out}");
    assert!(out.contains("a compact, a self-contain and a transfer of it are refused"), "{out}");
    assert!(out.contains("5 more: --all lists them"), "{out}");
    assert_eq!(out.matches("Z  PutItem call").count(), 20, "{out}");
    let (code, out, _) = check(&["--all"], &[&path]);
    assert_eq!(code, Some(1));
    assert_eq!(out.matches("Z  PutItem call").count(), 25, "{out}");
}

/// Damage the first chunk of recorded data in the project file at `path`.
fn damage_data(path: &Path) {
    let mut bytes = std::fs::read(path).expect("read");
    let mut blocks = FileBlocks::new(&bytes[..]);
    let at = loop {
        let block = blocks.next_block().expect("a chunk in the file").expect("a good block");
        if matches!(block.kind, BlockKind::Events | BlockKind::Series) {
            break usize::try_from(blocks.offset()).expect("in memory");
        }
    };
    bytes[at + 20] ^= 0xff;
    std::fs::write(path, bytes).expect("write");
}

#[test]
fn damaged_data_is_told_and_no_call_is_missing() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, options()).expect("open");
    eventfull_samples::streams::write_run(&store).expect("written");
    store.close().expect("close");
    damage_data(&path);
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("recorded data is damaged in 1 place; no call is missing there"), "{out}");
}

/// Damage the first index in the project file at `path`.
fn damage_index(path: &Path) {
    let mut bytes = std::fs::read(path).expect("read");
    let mut blocks = FileBlocks::new(&bytes[..]);
    let at = loop {
        if blocks.next_block().expect("an index in the file").expect("a good block").kind == BlockKind::Index {
            break usize::try_from(blocks.offset()).expect("in memory");
        }
    };
    bytes[at + 20] ^= 0xff;
    std::fs::write(path, bytes).expect("write");
}

#[test]
fn a_damaged_index_is_told_as_repairable_until_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project(root.path(), "p.wwt", 3);
    damage_index(&path);
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(out.contains("the file's index is damaged in 1 place; no data is lost there"), "{out}");
    assert!(out.contains("repairable") && !out.contains("are refused"), "{out}");
    let store = Store::open(&path, options()).expect("open");
    store.compact().expect("compacted");
    store.close().expect("close");
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(!out.contains("index is damaged"), "{out}");
}

/// A file of the store's tests, recovered by a build that lost five items (CORE-249).
#[test]
fn lost_items_are_listed_with_their_run_track_and_numbers() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../store/eventfull_store/tests/fixtures/lost_items/late.wwt");
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("runs logged items that no read shows, on 1 track."), "{out}");
    let row = "5 items, ticks 0 to 4, other items have their numbers, 16 to 20, 5 of them held twice";
    assert!(out.contains(row), "{out}");
}

#[test]
fn a_trimmed_project_exits_with_2() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("folder");
    let mut options = options();
    options.project.layout = ProjectLayout::Pieces;
    let store = Store::open(&path, options).expect("open");
    for text in ["a", "b", "c"] {
        marker(&store, text);
        store.project().cut().expect("cut");
    }
    assert_eq!(store.project().trim(2).expect("trim").removed, 2);
    store.close().expect("close");
    let (code, out, err) = check(&[], &[&path]);
    assert_eq!(code, Some(2), "{out}{err}");
    assert!(out.contains("can't be told") && out.contains("the first pieces are gone"), "{out}");
}

#[test]
fn what_is_no_project_exits_with_3_and_the_worst_of_several_counts() {
    let root = tempfile::tempdir().expect("scratch");
    let (whole, none) = (project(root.path(), "whole.wwt", 1), root.path().join("none.wwt"));
    let (code, out, err) = check(&[], &[&whole, &none]);
    assert_eq!(code, Some(3), "{out}{err}");
    assert!(out.contains("whole.wwt  whole") && err.contains("not checked"), "{out}{err}");
    assert!(!none.exists(), "reading makes no project");
    let damaged = project(root.path(), "damaged.wwt", 1);
    lose_markers(&damaged);
    assert_eq!(check(&[], &[&damaged, &none, &whole]).0, Some(1));
}
