//! The facts: what a project holds, how it was made, what is stale and why.

use std::path::Path;
use std::sync::Arc;

use eventfull_query::{Question, Source, questions};
use eventfull_samples::status::{INPUT_SAMPLES, Shown};
use eventfull_store::{Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Tick};
use serde_json::json;
use ww_tape::{BlockKind, FileBlocks};

use crate::support::{ask, opened, question, refused, rows, sample};

#[test]
fn every_question_listed_takes_the_arguments_it_lists() {
    for info in questions() {
        let mut typed = serde_json::Map::from_iter([("question".to_owned(), json!(info.name))]);
        for arg in info.args {
            let value = match serde_json::to_value(arg.kind).expect("a kind serialises").as_str() {
                Some("number") => json!(3),
                Some("real") => json!(1.5),
                Some("flag") => json!(true),
                _ => json!("12"),
            };
            typed.insert(arg.name.to_owned(), value);
        }
        let read: Question = serde_json::from_value(typed.into()).unwrap_or_else(|e| panic!("{}: {e}", info.name));
        assert_eq!(serde_json::to_value(&read).expect("a question serialises")["question"], info.name);
    }
}

#[test]
fn a_stale_result_says_which_input_changed_where_and_why() {
    let sample = sample(Shown::Stale);
    let source = opened(&sample);
    let one = ask(&source, r#"{"question": "made-from", "track": "rx.derived"}"#);
    assert_eq!(one["stale"], true);
    let input = &rows(&one, "inputs")[0];
    assert_eq!(input["track"]["name"], "rx.level");
    assert_eq!(input["stale"]["kind"], "replaced");
    assert_eq!(input["stale"]["why"], "rx.level was replaced in part since it was computed");
    assert_eq!(input["stale"]["replaced"].as_array().map(Vec::len), Some(1));
    assert!(input["now_on"].is_string());

    // without a track the same, over the whole project
    let all = ask(&source, r#"{"question": "made-from"}"#);
    assert_eq!(all["answer"], "stale");
    let stale = rows(&all, "stale");
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["track"]["name"], "rx.derived");
    assert_eq!(stale[0]["input"]["stale"], input["stale"]);
}

#[test]
fn a_current_result_is_not_stale() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let one = ask(&source, r#"{"question": "made-from", "track": "rx.derived"}"#);
    assert_eq!(one["stale"], false);
    assert!(rows(&one, "inputs")[0]["stale"].is_null());
    assert_eq!(rows(&ask(&source, r#"{"question": "made-from"}"#), "stale").len(), 0);
}

#[test]
fn the_summary_counts_runs_and_tracks() {
    let sample = sample(Shown::Stale);
    let source = opened(&sample);
    let s = ask(&source, r#"{"question": "summary"}"#);
    assert_eq!((&s["kind"], &s["runs"], &s["tracks"]), (&json!("project"), &json!(3), &json!(2)));
    assert!(s["bytes"].as_u64() > Some(0));
    assert_eq!(s["trouble"], json!([]));
}

#[test]
fn tracks_are_listed_with_what_they_hold_and_found_by_name_or_id() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let all = ask(&source, r#"{"question": "tracks"}"#);
    let level = rows(&all, "tracks")
        .iter()
        .find(|t| t["track"]["name"] == "rx.level")
        .expect("the input is listed")
        .clone();
    assert_eq!(level["count"], INPUT_SAMPLES);
    assert_eq!(level["kind"], "series");
    assert_eq!(level["runs"], 1);

    let id = level["track"]["id"].as_str().expect("an id is text");
    let by_id = ask(&source, &format!(r#"{{"question": "track", "track": "{}"}}"#, &id[..8]));
    assert_eq!(by_id["track"]["track"]["name"], "rx.level");
    assert_eq!(by_id["stale"], false);
    let no = refused(&source, r#"{"question": "track", "track": "rx.missing"}"#);
    assert!(no.contains("rx.missing"), "{no}");
}

#[test]
fn pages_follow_each_other() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let first = ask(&source, r#"{"question": "runs", "limit": 1}"#);
    let next = first["runs"]["next"].as_str().expect("there is another page");
    let second = ask(&source, &format!(r#"{{"question": "runs", "limit": 1, "cursor": "{next}"}}"#));
    assert_ne!(rows(&first, "runs")[0]["run"], rows(&second, "runs")[0]["run"]);
    assert!(second["runs"]["next"].is_null());
}

#[test]
fn a_run_is_found_by_its_short_id() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let runs = ask(&source, r#"{"question": "runs"}"#);
    let short = rows(&runs, "runs")[1]["run"]["short"].as_str().expect("an id is text").to_owned();
    let run = ask(&source, &format!(r#"{{"question": "run", "run": "{short}"}}"#));
    assert_eq!(run["run"]["run"]["short"], short.as_str());
    assert_eq!(run["run"]["state"], "closed");
    assert_eq!(run["inputs"].as_array().map(Vec::len), Some(1));
}

#[test]
fn layers_tell_which_run_owns_what() {
    let sample = sample(Shown::Stale);
    let source = opened(&sample);
    let l = ask(&source, r#"{"question": "layers", "track": "rx.level"}"#);
    assert_eq!(l["layers"].as_array().map(Vec::len), Some(2));
    let coverage = rows(&l, "coverage");
    // the rerun lies over a stretch in the middle of the first run
    assert_eq!(coverage.len(), 3, "{coverage:?}");
    assert_eq!(coverage[0]["run"], coverage[2]["run"]);
    assert_eq!(coverage[1]["run"], l["layers"][0]["run"]);
}

#[test]
fn samples_of_a_range_come_with_their_time_and_go_on_with_the_cursor() {
    let sample = sample(Shown::Stale);
    let source = opened(&sample);
    let whole = ask(&source, r#"{"question": "items", "track": "rx.level", "from": "+0.1s", "limit": 4}"#);
    let whole = rows(&whole, "items");
    let half = ask(&source, r#"{"question": "items", "track": "rx.level", "from": "+0.1s", "limit": 2}"#);
    let next = half["items"]["next"].as_str().expect("there are more");
    let rest = format!(r#"{{"question": "items", "track": "rx.level", "from": "+0.1s", "limit": 2, "cursor": "{next}"}}"#);
    let rest = ask(&source, &rest);
    let paged: Vec<_> = rows(&half, "items").iter().chain(rows(&rest, "items")).collect();
    assert_eq!(whole.iter().collect::<Vec<_>>(), paged);
    assert_eq!(whole.len(), 4);
    assert!(whole[0]["fields"][0]["value"].is_number());
}

#[test]
fn statistics_of_a_range_agree_with_its_samples() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let range = r#""track": "rx.level", "from": "+0.1s", "to": "+0.11s""#;
    let items = ask(&source, &format!(r#"{{"question": "items", {range}, "limit": 1000}}"#));
    let values: Vec<f64> = rows(&items, "items").iter().filter_map(|i| i["fields"][0]["value"].as_f64()).collect();
    let stats = ask(&source, &format!(r#"{{"question": "stats", {range}}}"#));
    assert_eq!(stats["count"], 100);
    assert_eq!(values.len(), 100);
    let least = values.iter().copied().fold(f64::MAX, f64::min);
    let most = values.iter().copied().fold(f64::MIN, f64::max);
    assert_eq!(stats["fields"][0]["least"].as_f64(), Some(least));
    assert_eq!(stats["fields"][0]["most"].as_f64(), Some(most));
    assert!(stats["cut_at"].is_null());
}

#[test]
fn the_type_clocks_storage_and_check_are_told() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let ty = ask(&source, r#"{"question": "type", "track": "rx.level"}"#);
    assert_eq!(ty["name"], "i16");
    let clocks = ask(&source, r#"{"question": "clocks"}"#);
    assert!(rows(&clocks, "clocks").iter().any(|c| c.to_string().contains("host")));
    let storage = ask(&source, r#"{"question": "storage", "track": "rx.level"}"#);
    assert!(storage["bytes"].as_u64() > Some(0));
    assert!(storage["parts"].as_array().is_some_and(|p| !p.is_empty()));
    assert_eq!(ask(&source, r#"{"question": "check"}"#)["verdict"], "whole");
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
fn the_check_finds_damaged_data_no_question_read() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    eventfull_samples::streams::write_run(&store).expect("written");
    store.close().expect("close");
    damage_data(&path);
    let answer = ask(&Source::open(&path, "eventfull_query tests").expect("opens"), r#"{"question": "check"}"#);
    assert_eq!((&answer["damaged_data"], &answer["verdict"]), (&1.into(), &"whole".into()), "{answer}");
}

#[test]
fn an_open_store_answers_with_what_it_is_writing() {
    let sample = sample(Shown::Computing);
    let source = Source::of(Arc::clone(&sample.store));
    let s = ask(&source, r#"{"question": "summary"}"#);
    assert!(s["writing"].as_u64() > Some(0), "{s}");
}

#[test]
fn unknown_arguments_and_bad_times_are_refused_in_words() {
    let read: Result<Question, _> = serde_json::from_str(r#"{"question": "tracks", "title": "x"}"#);
    assert!(read.is_err());
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let bad = refused(&source, r#"{"question": "items", "track": "rx.level", "from": "yesterday"}"#);
    assert!(bad.contains("from") && bad.contains("yesterday"), "{bad}");
    let _parsed = question(r#"{"question": "check"}"#);
}

/// Two recordings define one key at two rates: each is a clock of its own in the list, and both rows say so.
#[test]
fn a_key_that_runs_define_differently_is_two_clocks() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let sample = sample(Shown::Done);
    let record = sample.store.described(sample.run).expect("the definitions").run.clone().expect("a record");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
    for (n, exponent) in [(1, 9), (2, 3)] {
        let mut record = record.clone();
        (record.producer.git_sha, record.inputs, record.covers) = (format!("{n}"), Vec::new(), None);
        let mut w = store.begin_run(&record, eventfull_store::RunOptions::deterministic()).expect("a run");
        let rate = eventfull_time::Rate::new(ww_tape::Magnitude::pow10(exponent));
        let clock = Clock::with_tick_resolution(ClockKey(0xd1), ClockOrigin::Boot, rate, "device".into());
        let clock = w.add_clock(&clock.expect("a clock")).expect("added");
        let def = ww_tape::TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(&format!("track.{n}"))]),
            clock: ww_tape::ClockNum::new(clock),
            dimensions: Vec::new(),
            items: ww_tape::ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned("Marker")),
            label: format!("track.{n}"),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(ww_tape::EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        };
        let mut items = w.add_events_track(&def).expect("a track");
        items.push(Tick(1), Tick(1), 0, b"x").expect("an item");
        drop(items);
        let run = w.id();
        w.close(eventfull_store::CloseAs::Closed).expect("closes");
        store.set_current(run).expect("shown");
    }
    let key = format!("{:016x}", 0xd1);
    store.close().expect("closes");

    let source = Source::open(&path, "eventfull_query tests").expect("opens");
    let answer = ask(&source, r#"{"question": "clocks"}"#);
    let told: Vec<_> = rows(&answer, "clocks").iter().filter(|c| c["key"] == json!(key)).collect();
    assert_eq!(told.len(), 2, "both under the key that is in the file: {answer}");
    assert_ne!(told[0]["rate"], told[1]["rate"]);
    assert_ne!(told[0]["name"], told[1]["name"], "and told apart by name");
    for clock in told {
        let trouble = clock["trouble"].as_array().expect("a list");
        assert!(trouble.iter().any(|t| t.as_str().is_some_and(|t| t.contains("differently"))), "{trouble:?}");
    }
}
