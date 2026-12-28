//! Opening to read: nothing is written, no lock is taken, a single tape is enough.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_query::{Source, questions};
use eventfull_samples::status::{GrowingGrid, Shown};
use eventfull_samples::store::SampleStore;

use crate::support::{ask, opened, question, refused, rows, sample};

/// Every file under `dir` with its bytes and its time of change.
fn files(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut all = BTreeMap::new();
    let mut left = vec![dir.to_owned()];
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(&dir).expect("the folder reads") {
            let path = entry.expect("the entry reads").path();
            if path.is_dir() {
                left.push(path);
            } else {
                let changed = path.metadata().and_then(|m| m.modified()).expect("the file has a time");
                all.insert(path.clone(), (std::fs::read(&path).expect("the file reads"), changed));
            }
        }
    }
    all
}

/// Asks every question there is of `source`; what it answers does not matter.
fn ask_all(source: &Source, track: &str) {
    for info in questions() {
        let mut typed = format!(r#"{{"question": "{}""#, info.name);
        if info.args.iter().any(|a| a.name == "track") {
            typed = format!(r#"{typed}, "track": "{track}""#);
        }
        if info.name == "run" {
            typed.push_str(r#", "run": "0""#);
        }
        typed.push_str(match info.name {
            "search" => r#", "above": 0"#,
            "compare" => r#", "shift": "1ms""#,
            _ => "",
        });
        typed.push('}');
        let _answered = source.ask(&question(&typed));
    }
}

#[test]
fn no_question_changes_a_byte() {
    for shown in [Shown::Stale, Shown::Done] {
        let sample = sample(shown);
        let dir = sample.store.path().and_then(Path::parent).expect("the sample is in a folder").to_owned();
        let before = files(&dir);
        ask_all(&opened(&sample), "rx.level");
        assert!(files(&dir) == before, "a file changed");
    }
}

#[test]
fn a_file_being_written_answers_and_its_writer_writes_on() {
    let mut writer = GrowingGrid::new().expect("the sample is written");
    writer.grow().expect("the writer writes");
    writer.seal().expect("the writer seals");
    let path = writer.path();
    let dir = path.parent().expect("the file is in a folder").to_owned();
    let before = files(&dir);
    let source = Source::open(&path, "eventfull_query tests").expect("a file being written opens");
    let first = ask(&source, r#"{"question": "summary"}"#);
    ask_all(&source, "0");
    assert!(files(&dir) == before, "a file changed");

    // the writer still holds its lock and goes on; the reader sees what it adds
    writer.grow().expect("the writer writes");
    writer.seal().expect("the writer seals");
    let written = files(&dir) != before;
    assert!(written, "the writer wrote nothing");
    let second = ask(&source, r#"{"question": "summary"}"#);
    assert!(second["bytes"].as_u64() > first["bytes"].as_u64());
}

#[test]
fn an_open_store_answers_with_what_is_not_sealed() {
    let mut sample = sample(Shown::Live);
    let source = Source::of(Arc::clone(&sample.store));
    let count = |source: &Source| ask(source, r#"{"question": "stats", "track": "rx.derived"}"#)["count"].as_u64();
    let before = count(&source).expect("a count");
    let writer = sample.writing.as_mut().expect("the lane is being written");
    writer.push_open(100).expect("the writer writes");
    assert_eq!(count(&source), Some(before + 100));
}

/// The tracks a source lists are those there are at the question, not at its first one: of the open store, and of the file
/// that it writes.
#[test]
fn a_track_that_came_after_the_first_question_is_listed() {
    let sample = SampleStore::short(1).expect("the sample is written");
    let open = Source::of(Arc::clone(&sample.store));
    let read = Source::open(sample.project_path(), "eventfull_query tests").expect("the file opens");
    let lists = |source: &Source| {
        let tracks = ask(source, r#"{"question": "tracks"}"#);
        rows(&tracks, "tracks").iter().any(|t| t["track"]["name"] == "late")
    };
    assert_eq!([lists(&open), lists(&read)], [false, false]);
    sample.chunk_events("late", 1, 3).expect("a run");
    sample.store.project().flush().expect("flushed");
    assert_eq!([lists(&open), lists(&read)], [true, true]);
}

#[test]
fn an_unsaved_run_is_in_an_open_stores_answers_only() {
    let sample = sample(Shown::Unsaved);
    let stats = r#"{"question": "stats", "track": "rx.derived"}"#;
    let open = Source::of(Arc::clone(&sample.store));
    assert_eq!(ask(&open, stats)["count"], 4000);
    let no = refused(&opened(&sample), stats);
    assert!(no.contains("rx.derived"), "{no}");
}

#[test]
fn a_tape_alone_answers_and_says_what_needs_the_project() {
    let sample = sample(Shown::Done);
    let dir = sample.store.path().and_then(Path::parent).expect("the sample is in a folder").to_owned();
    let tape = files(&dir)
        .into_keys()
        .find(|p| p.extension().is_some_and(|e| e == "wwt") && p.parent() != Some(&*dir));
    let tape = tape.expect("the sample has a stream file");
    let source = Source::open(&tape, "eventfull_query tests").expect("a tape opens");
    assert_eq!(ask(&source, r#"{"question": "summary"}"#)["kind"], "tape");
    let tracks = ask(&source, r#"{"question": "tracks"}"#);
    let track = rows(&tracks, "tracks")[0]["track"]["id"].as_str().expect("a track has an id").to_owned();
    let items = ask(&source, &format!(r#"{{"question": "items", "track": "{track}", "limit": 3}}"#));
    assert_eq!(rows(&items, "items").len(), 3);
    let no = refused(&source, r#"{"question": "check"}"#);
    assert!(no.contains("project"), "{no}");
}

#[test]
fn a_file_that_is_no_project_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("notes.wwt");
    std::fs::write(&path, b"not a tape").expect("the file is written");
    let e = Source::open(&path, "eventfull_query tests").expect_err("it is no project");
    assert!(e.to_string().contains("notes.wwt"), "{e}");
    assert_eq!(std::fs::read(&path).expect("the file reads"), b"not a tape");
}
