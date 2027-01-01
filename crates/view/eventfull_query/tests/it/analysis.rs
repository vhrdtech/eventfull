//! What a range looks like: its shape, values, spectrum, what is found in it, and two side by side.
//!
//! `rx.level` is a triangle of 200 samples at 10 kHz, from -1 up to 1 and back, 20 times.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_core::Burst;
use eventfull_query::{Budget, QueryError, Source};
use eventfull_samples::hosts;
use eventfull_samples::status::Shown;
use eventfull_samples::store::{LiveSample, SampleStore};
use eventfull_store::{MemoryBound, Store, StoreOptions};
use eventfull_time::{ClockKey, ClockMap, Tick, Ticks};
use exact_units::Fixed;
use serde_json::Value;

use crate::support::{ask, opened, question, refused, rows, sample};

fn real(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("{v} is no number"))
}

#[track_caller]
fn near(v: &Value, expected: f64) {
    assert!((real(v) - expected).abs() <= 1e-3 * expected.abs().max(1e-3), "{v} is not {expected}");
}

#[test]
fn buckets_have_the_shape_of_the_samples_in_them() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let answer = ask(
        &source,
        r#"{"question": "buckets", "track": "rx.level", "from": "0s", "to": "0.4s", "buckets": 40}"#,
    );
    let buckets = answer["buckets"].as_array().expect("there are buckets");
    assert_eq!(buckets.len(), 40);
    assert!(buckets.iter().all(|b| b["count"] == 100), "{answer}");
    // up in one, down in the next
    for (b, (least, most)) in buckets.iter().zip([(-1.0, 0.98), (-0.98, 1.0)].into_iter().cycle()) {
        near(&b["least"], least);
        near(&b["most"], most);
    }
    // they say together what the figures of the whole range say
    let stats = &ask(&source, r#"{"question": "stats", "track": "rx.level"}"#);
    let figures = &stats["fields"][0];
    assert_eq!(stats["count"], 4000);
    assert!(stats["rate"].is_null(), "samples have the rate of their track");
    let square = buckets.iter().map(|b| real(&b["rms"]).powi(2)).sum::<f64>() / 40.0;
    near(&figures["rms"], square.sqrt());
    near(&figures["rms"], (1.0_f64 / 3.0).sqrt());
    near(&figures["deviation"], (1.0_f64 / 3.0).sqrt());
}

#[test]
fn a_histogram_counts_every_sample_once() {
    let sample = sample(Shown::Done);
    let answer = ask(&opened(&sample), r#"{"question": "histogram", "track": "rx.level", "bins": 10}"#);
    let bins = answer["bins"].as_array().expect("there are bins");
    assert!(!bins.is_empty() && bins.len() <= 10, "{answer}");
    let counted: u64 = bins.iter().filter_map(|b| b["count"].as_u64()).sum();
    assert_eq!((counted, answer["count"].as_u64()), (4000, Some(4000)));
    assert!(bins.windows(2).all(|w| w[0]["end"] == w[1]["least"]), "{answer}");
}

#[test]
fn a_spectrum_names_the_tone_and_its_harmonics() {
    let sample = sample(Shown::Done);
    let answer = ask(&opened(&sample), r#"{"question": "spectrum", "track": "rx.level", "fft": 2048, "peaks": 2}"#);
    near(&answer["rate"], 10_000.0);
    let peaks = answer["peaks"].as_array().expect("there are peaks");
    assert_eq!(peaks.len(), 2);
    // a triangle: 8/pi^2 of its peak at 50 Hz, a ninth of that at 150 Hz
    let tone = 8.0 / std::f64::consts::PI.powi(2) / 2.0_f64.sqrt();
    for (p, (hz, rms)) in peaks.iter().zip([(50.0, tone), (150.0, tone / 9.0)]) {
        assert!((real(&p["frequency"]) - hz).abs() < 1.0, "{p}");
        assert!((real(&p["rms"]) / rms - 1.0).abs() < 0.05, "{p}");
    }
    let bands = answer["bands"].as_array().expect("there are bands");
    let all = bands.iter().map(|b| real(&b["rms"]).powi(2)).sum::<f64>().sqrt();
    assert!((all / real(&answer["rms"]) - 1.0).abs() < 0.05, "the bands hold {all}: {answer}");
}

#[test]
fn a_search_gives_each_stretch_past_a_level() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let answer = ask(&source, r#"{"question": "search", "track": "rx.level", "above": 0.5}"#);
    let found = rows(&answer, "found");
    assert_eq!(found.len(), 20);
    for (k, f) in (0_u64..).zip(found) {
        assert_eq!((f["number"].as_u64(), f["count"].as_u64()), (Some(200 * k + 76), Some(49)), "{f}");
        near(&f["value"], 1.0);
        assert_eq!((&f["open_start"], &f["open_end"]), (&false.into(), &false.into()));
    }
    // the first and the last go on past what was read
    let answer = ask(&source, r#"{"question": "search", "track": "rx.level", "below": -0.9}"#);
    let found = rows(&answer, "found");
    let counts: Vec<_> = found.iter().filter_map(|f| f["count"].as_u64()).collect();
    assert_eq!((counts.len(), counts[0], counts[1], counts[20]), (21, 5, 9, 4));
    assert_eq!((&found[0]["open_start"], &found[20]["open_end"]), (&true.into(), &true.into()));
}

#[test]
fn pages_of_a_search_find_the_same_as_one() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    for (condition, limit) in [(r#""above": 0.5"#, 3), (r#""below": -0.9"#, 1), (r#""below": -0.9"#, 7)] {
        let whole = ask(&source, &format!(r#"{{"question": "search", "track": "rx.level", {condition}}}"#));
        let mut paged: Vec<Value> = Vec::new();
        let mut cursor = String::new();
        for _ in 0..100 {
            let page = format!(r#"{{"question": "search", "track": "rx.level", {condition}, "limit": {limit}{cursor}}}"#);
            let page = ask(&source, &page);
            paged.extend(rows(&page, "found").iter().cloned());
            let Some(next) = page["found"]["next"].as_str() else { break };
            cursor = format!(r#", "cursor": "{next}""#);
        }
        assert_eq!(&paged, rows(&whole, "found"), "{condition}, {limit} at a time");
    }
}

/// Three clicks a second apart, each 60 ms of a triangle at 10 kHz: it passes a level three times, 20 ms apart.
fn clicks() -> (SampleStore, Source) {
    let store = SampleStore::short(1).expect("the sample is written");
    let stretches = [(0, 600), (1_000_000_000, 600), (2_000_000_000, 600)];
    store.gapped_series("mic", Ticks(100_000), &stretches).expect("the clicks are written");
    let source = Source::open(store.project_path(), "eventfull_query tests").expect("the sample opens");
    (store, source)
}

#[test]
fn a_least_gap_makes_one_row_of_a_click_that_rings() {
    let (_store, source) = clicks();
    let search = |more: &str| ask(&source, &format!(r#"{{"question": "search", "track": "mic", "above": 0.5{more}}}"#));
    assert_eq!(rows(&search(""), "found").len(), 9, "each peak by itself");
    // from the last sample of a peak to the first of the next: 15.2 ms
    assert_eq!(rows(&search(r#", "gap": "15.2ms""#), "found").len(), 9, "no gap is under the least");
    let whole = search(r#", "gap": "20ms""#);
    let found = rows(&whole, "found");
    let told: Vec<_> = found.iter().map(|f| (f["number"].as_u64(), f["count"].as_u64())).collect();
    assert_eq!(told, [76, 676, 1_276].map(|first| (Some(first), Some(3 * 49))), "{whole}");
    for f in found {
        near(&f["value"], 1.0);
        assert_eq!((&f["open_start"], &f["open_end"]), (&false.into(), &false.into()), "{f}");
    }
    let page = search(r#", "gap": "20ms", "limit": 2"#);
    let cursor = page["found"]["next"].as_str().expect("a third click");
    let rest = search(&format!(r#", "gap": "20ms", "limit": 2, "cursor": "{cursor}""#));
    assert_eq!(rows(&rest, "found"), &found[2..]);
}

#[test]
fn a_click_cut_by_the_budget_says_that_it_goes_on() {
    let (_store, source) = clicks();
    // each page ends between two peaks
    let budget = Budget { values_max: 200, ..Budget::default() };
    let (mut found, mut cursor) = (Vec::new(), String::new());
    for _ in 0..100 {
        let asked = format!(r#"{{"question": "search", "track": "mic", "above": 0.5, "gap": "20ms"{cursor}}}"#);
        let answer = source.ask_within(&question(&asked), &budget).unwrap_or_else(|e| panic!("{asked}: {e}"));
        let answer = serde_json::to_value(&answer).expect("an answer serialises");
        found.extend(rows(&answer, "found").iter().cloned());
        let Some(next) = answer["found"]["next"].as_str() else { break };
        cursor = format!(r#", "cursor": "{next}""#);
    }
    assert!(found.len() > 3, "the pages cut the clicks: {found:?}");
    // a click on two pages is a row of each, the later one open at its start
    let clicks = found.iter().filter(|row| row["open_start"] == false).count();
    let counted: u64 = found.iter().filter_map(|row| row["count"].as_u64()).sum();
    assert_eq!((clicks, counted), (3, 9 * 49), "{found:?}");
    for pair in found.windows(2) {
        assert!(pair[1]["open_start"] == false || pair[0]["open_end"] == true, "{pair:?}");
    }
}

#[test]
fn a_search_says_what_it_lacks() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let no = refused(&source, r#"{"question": "search", "track": "rx.level"}"#);
    assert!(no.contains("above") && no.contains("contains"), "{no}");
    let no = refused(&source, r#"{"question": "search", "track": "rx.level", "contains": "x"}"#);
    assert!(no.contains("samples hold no texts"), "{no}");
    let no = refused(&source, r#"{"question": "search", "track": "rx.level", "above": 1, "below": 0}"#);
    assert!(no.contains("above"), "{no}");
    for gap in ["0ms", "-5ms", "soon"] {
        let no = refused(&source, &format!(r#"{{"question": "search", "track": "rx.level", "above": 0, "gap": "{gap}"}}"#));
        assert!(no.contains("gap"), "{no}");
    }
}

#[test]
fn two_tracks_that_hold_the_same_are_equal_and_a_moved_one_is_not() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let same = ask(&source, r#"{"question": "compare", "track": "rx.level", "other": "rx.derived"}"#);
    for (what, n) in [("pairs", 4000), ("equal", 4000), ("only_one", 0), ("only_other", 0)] {
        assert_eq!(same[what], n, "{what}: {same}");
    }
    assert!(same["first"].is_null(), "{same}");
    near(&same["correlation"], 1.0);
    near(&same["gain"], 1.0);
    // half a period later the triangle is upside down
    let moved = ask(&source, r#"{"question": "compare", "track": "rx.level", "shift": "10ms"}"#);
    assert_eq!((&moved["pairs"], &moved["only_one"]), (&3900.into(), &100.into()), "{moved}");
    near(&moved["correlation"], -1.0);
    near(&moved["gain"], -1.0);
    near(&moved["difference"]["most"], 2.0);
    let no = refused(&source, r#"{"question": "compare", "track": "rx.level"}"#);
    assert!(no.contains("other_run") && no.contains("shift"), "{no}");
}

#[test]
fn two_takes_are_put_together_by_their_starts() {
    let sample = sample(Shown::Stale);
    let source = opened(&sample);
    // the second take of rx.level is 1000 samples, 0.1 s later
    let runs = ask(&source, r#"{"question": "runs"}"#);
    let takes: Vec<&str> = rows(&runs, "runs")
        .iter()
        .filter_map(|r| r["run"]["short"].as_str())
        .filter(|r| {
            source
                .ask(&question(&format!(r#"{{"question": "stats", "track": "rx.level", "run": "{r}"}}"#)))
                .is_ok()
        })
        .collect();
    let count = |run: &str| ask(&source, &format!(r#"{{"question": "stats", "track": "rx.level", "run": "{run}"}}"#))["count"].as_u64();
    let whole = takes.iter().find(|r| count(r) == Some(4000)).expect("the first take");
    let again = takes.iter().find(|r| count(r) == Some(1000)).expect("the second take");
    let compared = |more: &str| {
        let typed = format!(r#"{{"question": "compare", "track": "rx.level", "run": "{again}", "other_run": "{whole}"{more}}}"#);
        ask(&source, &typed)
    };
    let placed = compared("");
    assert_eq!(
        (&placed["pairs"], &placed["equal"], &placed["only_one"]),
        (&1000.into(), &1000.into(), &0.into()),
        "{placed}"
    );
    let aligned = compared(r#", "align": true"#);
    assert_eq!((&aligned["pairs"], &aligned["equal"]), (&1000.into(), &1000.into()), "{aligned}");
    assert!(aligned["brought"].as_str().is_some_and(|b| b.contains("starts")), "{aligned}");
}

fn burst(peak: f32) -> Burst {
    Burst {
        peak: Fixed::try_new(peak).expect("it fits"),
        rise: zero(),
        energy: zero(),
        centroid: zero(),
        ratio: zero(),
        cut: false,
    }
}

fn zero<U>() -> Fixed<U, exact_units::prefix::One, f32> {
    Fixed::try_new(0.0).expect("zero fits")
}

/// Ten bursts 10 ms apart, each 1 ms, their peaks 0.0 to 0.9; the one at 5 comes 5 ms late.
fn bursts() -> (SampleStore, Source) {
    let store = SampleStore::short(1).expect("the sample is written");
    let items: Vec<_> = (0_u8..10)
        .map(|i| {
            let at = i64::from(i) * 10_000_000 + if i == 5 { 5_000_000 } else { 0 };
            (at, at + 1_000_000, burst(f32::from(i) / 10.0))
        })
        .collect();
    store.bursts("crackle", &items).expect("the bursts are written");
    let source = Source::open(store.project_path(), "eventfull_query tests").expect("the sample opens");
    (store, source)
}

#[test]
fn items_are_searched_by_field_length_and_interval() {
    let (_store, source) = bursts();
    let search = |more: &str| {
        let answer = ask(&source, &format!(r#"{{"question": "search", "track": "crackle", {more}}}"#));
        rows(&answer, "found")
            .iter()
            .map(|r| r["number"].as_u64().expect("it is in the file"))
            .collect::<Vec<_>>()
    };
    assert_eq!(search(r#""field": "peak", "above": 0.65"#), [7, 8, 9]);
    assert_eq!(search(r#""field": "peak", "above": 0.65, "edges": true"#), [7]);
    // nine starts 10 ms after another, each 1 ms long: 9 ms from the end of one to the next
    assert_eq!(search(r#""field": "peak", "above": 0.65, "gap": "9ms""#), [7, 8, 9]);
    assert_eq!(search(r#""field": "peak", "above": 0.65, "gap": "10ms""#), [7]);
    let joined = ask(
        &source,
        r#"{"question": "search", "track": "crackle", "field": "peak", "above": 0.65, "gap": "10ms"}"#,
    );
    let row = &rows(&joined, "found")[0];
    assert_eq!(row["count"], 3, "{row}");
    near(&row["value"], 0.9);
    assert_eq!(search(r#""field": "peak", "equals": "0.3""#), [3]);
    assert_eq!(search(r#""field": "(interval)", "above": 0.012"#), [5]);
    assert_eq!(search(r#""field": "(length)", "above": 0.5"#), [0_u64; 0]);
    // the next one from a time
    assert_eq!(search(r#""field": "cut", "equals": "false", "from": "21ms", "limit": 1"#), [3]);
    let no = refused(&source, r#"{"question": "search", "track": "crackle", "field": "paek", "above": 0}"#);
    assert!(no.contains("paek") && no.contains("peak"), "{no}");
}

#[test]
fn intervals_and_values_of_items_are_counted() {
    let (_store, source) = bursts();
    let of = |typed: &str| ask(&source, &format!(r#"{{"question": {typed}, "track": "crackle"}}"#));
    near(&of(r#""stats""#)["rate"], 100.0);
    let intervals = of(r#""histogram", "field": "(interval)""#);
    let counted: u64 = intervals["bins"].as_array().expect("bins").iter().filter_map(|b| b["count"].as_u64()).sum();
    assert_eq!(counted, 9, "{intervals}");
    let cut = of(r#""histogram", "field": "cut""#);
    assert_eq!((&cut["common"][0]["value"], &cut["common"][0]["count"]), (&false.into(), &10.into()), "{cut}");
    let buckets = of(r#""buckets", "from": "0ms", "to": "100ms", "buckets": 10"#);
    assert!(buckets["buckets"].as_array().expect("buckets").iter().all(|b| b["count"] == 1), "{buckets}");
}

#[test]
fn times_are_read_and_told_on_the_clock_asked_for() {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("hosts.wwt"), StoreOptions::deterministic()).expect("a project");
    hosts::write_runs(&store).expect("the runs are written");
    let source = Source::of(Arc::new(store));
    let starts = |more: &str| {
        let answer = ask(&source, &format!(r#"{{"question": "items", {more}}}"#));
        rows(&answer, "items")
            .iter()
            .map(|r| r["at"]["start"].as_i64().expect("a tick"))
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(r#""track": "pc-a.job", "clock": "host""#), hosts::STEPS_A.map(|s| s.0));
    assert_eq!(starts(r#""track": "pc-a.job""#), hosts::STEPS_A.map(|s| s.0 - hosts::HOST_A_AT));
    assert_eq!(starts(r#""track": "pc-a.job", "clock": "host", "from": "0.5s""#), [hosts::STEPS_A[1].0]);
    let there = starts(r#""track": "pc-b.job", "clock": "host""#);
    assert!((there[0] - hosts::STEPS_B[0].0).abs() <= 1, "{there:?}");

    // the steps of both hosts by the maps between their clocks: 0.3 s long on one, 0.4 s on the other
    let compared =
        r#"{"question": "compare", "track": "pc-a.job", "other": "pc-b.job", "clock": "host", "field": "(length)", "tolerance": "400ms"}"#;
    let compared = ask(&source, compared);
    assert_eq!((&compared["pairs"], &compared["only_one"]), (&1.into(), &1.into()), "{compared}");
    near(&compared["difference"]["mean"], 0.1);
    assert_eq!(compared["difference"]["largest_at"]["start"], hosts::STEPS_A[0].0);
    let no = refused(&source, r#"{"question": "items", "track": "pc-a.job", "clock": "moon"}"#);
    assert!(no.contains("moon"), "{no}");
}

#[test]
fn times_are_told_on_the_clock_of_the_program_where_none_is_named() {
    const SESSION: ClockKey = ClockKey(0x5E55);
    const SESSION_AT: i64 = 7_000_000_000;
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("hosts.wwt"), StoreOptions::deterministic()).expect("a project");
    hosts::write_runs(&store).expect("the runs are written");
    let store = Arc::new(store);
    let clock = |key| eventfull_samples::clock(key, exact_units::Magnitude::pow10(9), "session").expect("a clock");
    let placed = vec![ClockMap::offset(hosts::HOST_A, SESSION, Tick(0), Tick(SESSION_AT))];
    let source = Source::of(Arc::clone(&store)).on_clock(clock(SESSION), placed);
    let items = |source: &Source, more: &str| {
        let answer = ask(source, &format!(r#"{{"question": "items", {more}}}"#));
        let starts = rows(&answer, "items").iter().map(|r| r["at"]["start"].as_i64().expect("a tick"));
        (answer["clock"].as_str().expect("a clock").to_owned(), starts.collect::<Vec<_>>())
    };
    let on = |name: &str, starts: &[i64]| (name.to_owned(), starts.to_vec());
    let own = hosts::STEPS_A.map(|s| s.0 - hosts::HOST_A_AT);
    let told = own.map(|t| t + SESSION_AT);
    assert_eq!(items(&source, r#""track": "pc-a.job""#), on("session", &told));
    assert_eq!(items(&source, r#""track": "pc-a.job", "clock": "session""#), on("session", &told));
    assert_eq!(items(&source, r#""track": "pc-a.job", "from": "8s""#), on("session", &told[1..]), "typed on it too");
    assert_eq!(items(&source, r#""track": "pc-a.job", "clock": "pc-a""#), on("pc-a", &own));
    assert_eq!(items(&source, r#""track": "pc-b.job""#).0, "pc-b", "no map leads from its clock");

    let listed = ask(&source, r#"{"question": "tracks", "name": "pc-a"}"#);
    let row = &rows(&listed, "tracks")[0];
    assert_eq!((&row["clock"], &row["span"]["start"]), (&"session".into(), &told[0].into()), "{listed}");
    let one = ask(&source, r#"{"question": "track", "track": "pc-a.job"}"#);
    assert_eq!(one["runs"][0]["span"]["start"], told[0], "{one}");
    let layers = ask(&source, r#"{"question": "layers", "track": "pc-a.job"}"#);
    assert_eq!(
        (&layers["clock"], &layers["layers"][0]["reach"]["start"]),
        (&"session".into(), &told[0].into()),
        "{layers}"
    );

    // the track counts the program's own clock, which the file calls by another name
    let same = Source::of(store).on_clock(clock(hosts::HOST_A), Vec::new());
    assert_eq!(items(&same, r#""track": "pc-a.job""#), on("session", &own));
}

#[test]
fn a_project_in_memory_is_checked_once_it_is_saved() {
    let dir = tempfile::tempdir().expect("a folder");
    let bound = MemoryBound::keeping(1 << 24, 1 << 23);
    let store = Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a project in memory"));
    hosts::write_runs(&store).expect("the runs are written");
    let source = Source::of(Arc::clone(&store));
    let no = refused(&source, r#"{"question": "check"}"#);
    assert!(no.contains("only in memory"), "{no}");
    let file = dir.path().join("saved.wwt");
    store.spill(&file).expect("saved");
    assert_eq!(source.path(), Some(file));
    let checked = ask(&source, r#"{"question": "check"}"#);
    assert_eq!(checked["verdict"], "whole", "{checked}");
}

#[test]
fn an_open_store_is_looked_into_with_what_is_not_saved() {
    let mut live = sample(Shown::Live);
    live.writing.as_mut().expect("the lane is being written").push_open(100).expect("the writer writes");
    let source = Source::of(Arc::clone(&live.store));
    let buckets = ask(
        &source,
        r#"{"question": "buckets", "track": "rx.derived", "from": "0s", "to": "0.11s", "buckets": 11}"#,
    );
    assert!(buckets["buckets"].as_array().expect("buckets").iter().all(|b| b["count"] == 100), "{buckets}");
    let found = ask(&source, r#"{"question": "search", "track": "rx.derived", "above": 0.9, "from": "0.1s"}"#);
    assert_eq!(rows(&found, "found").len(), 1, "{found}");

    let unsaved = sample(Shown::Unsaved);
    let source = Source::of(Arc::clone(&unsaved.store));
    let same = ask(&source, r#"{"question": "compare", "track": "rx.level", "other": "rx.derived"}"#);
    assert_eq!(same["equal"], 4000, "{same}");
}

#[test]
fn a_budget_cuts_what_is_read_and_a_flag_stops_it() {
    let sample = sample(Shown::Done);
    let source = opened(&sample);
    let small = Budget { values_max: 1000, ..Budget::default() };
    for typed in [
        r#""question": "stats""#,
        r#""question": "buckets""#,
        r#""question": "histogram""#,
        r#""question": "search", "above": 0.5"#,
        r#""question": "compare", "other": "rx.derived""#,
    ] {
        let asked = question(&format!(r#"{{{typed}, "track": "rx.level"}}"#));
        let answer = source.ask_within(&asked, &small).unwrap_or_else(|e| panic!("{typed}: {e}"));
        let answer = serde_json::to_value(&answer).expect("an answer serialises");
        assert_eq!(answer["cut_at"], 100_000_000, "{typed}: {answer}");
        let stop = Budget {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            ..Budget::default()
        };
        assert!(matches!(source.ask_within(&asked, &stop), Err(QueryError::Cancelled)), "{typed}");
    }
}

/// A second, in ticks.
const S: i64 = 1_000_000_000;

/// The items of a run of track `label` that is recorded now, put over every tick from `from` on: they start at `starts`.
fn recorded(store: &SampleStore, label: &str, (from, starts): (i64, &[i64])) -> LiveSample {
    let mut live = store.live_put(label, from).expect("a run is recorded");
    for at in starts {
        live.push_at(Tick(*at)).expect("an item is recorded");
    }
    live
}

/// The range of the buckets of track `label` without `from` and `to`, and the items in all of them.
fn whole_range(source: &Source, label: &str) -> (i64, i64, u64) {
    let answer = ask(source, &format!(r#"{{"question": "buckets", "track": "{label}", "buckets": 4}}"#));
    let tick = |end: &str| answer["range"][end].as_i64().unwrap_or_else(|| panic!("no {end} in {answer}"));
    let counts = answer["buckets"].as_array().expect("buckets").iter().map(|b| b["count"].as_u64().expect("a count"));
    (tick("start"), tick("end"), counts.sum())
}

#[test]
fn buckets_of_a_track_being_recorded_reach_from_its_first_item_to_its_last() {
    let store = SampleStore::short(1).expect("the sample is written");
    let source = Source::of(Arc::clone(&store.store));
    // the run is put from 0 on, its first item comes later
    let mut live = recorded(&store, "alone", (0, &[2 * S, 3 * S, 5 * S]));
    assert_eq!(whole_range(&source, "alone"), (2 * S, 5 * S + 1, 3));
    live.push_at(Tick(9 * S)).expect("an item is recorded");
    assert_eq!(whole_range(&source, "alone"), (2 * S, 9 * S + 1, 4), "what came since counts");

    // a closed run of three items in the first second, and one that goes on after it
    store.chunk_events("beside", 1, 3).expect("a closed run");
    let closed = whole_range(&source, "beside");
    assert_eq!((closed.0, closed.2), (0, 3), "{closed:?}");
    let _beside = recorded(&store, "beside", (4 * S, &[6 * S, 7 * S]));
    assert_eq!(whole_range(&source, "beside"), (0, 7 * S + 1, 5), "the newer items of the run still open count");

    let layers = ask(&source, r#"{"question": "layers", "track": "alone"}"#);
    let run = layers["layers"][0]["run"]["short"].as_str().unwrap_or_else(|| panic!("no run in {layers}"));
    let no = refused(&source, &format!(r#"{{"question": "buckets", "track": "alone", "run": "{run}"}}"#));
    assert!(no.contains("The last 4 items of the run are not in the file yet"), "{no}");

    let _empty = recorded(&store, "empty", (0, &[]));
    let no = refused(&source, r#"{"question": "buckets", "track": "empty"}"#);
    assert!(no.contains("the track has no data in this range"), "{no}");
}

#[test]
fn the_start_of_a_track_being_recorded_is_its_first_item() {
    let store = SampleStore::short(1).expect("the sample is written");
    let source = Source::of(Arc::clone(&store.store));
    let _one = recorded(&store, "one", (0, &[2 * S, 3 * S, 5 * S]));
    let _two = recorded(&store, "two", (S, &[12 * S, 13 * S, 15 * S]));
    let aligned = ask(
        &source,
        r#"{"question": "compare", "track": "one", "other": "two", "field": "(length)", "align": true}"#,
    );
    assert_eq!((&aligned["pairs"], &aligned["only_one"]), (&3.into(), &0.into()), "{aligned}");
    let after = ask(&source, r#"{"question": "items", "track": "one", "from": "+1s"}"#);
    let starts: Vec<_> = rows(&after, "items").iter().map(|r| r["at"]["start"].as_i64()).collect();
    assert_eq!(starts, [Some(3 * S), Some(5 * S)], "a second after the first item");
}

/// A run named answers with its late items in their place, each under the run and the number it has, as the track does.
#[test]
fn a_run_named_gives_its_late_items() {
    let store = SampleStore::short(1).expect("the sample is written");
    let mut live = store.live_put("bus.live", 0).expect("a live run");
    live.push(150).expect("pushed");
    live.push_at(Tick(S / 1000 / 2)).expect("a late one");
    live.close().expect("closed");
    let source = Source::of(Arc::clone(&store.store));
    let all = ask(&source, r#"{"question": "items", "track": "bus.live", "limit": 3}"#);
    let run = rows(&all, "items")[0]["run"].as_str().expect("the run of the first item").to_owned();
    let of_run = ask(&source, &format!(r#"{{"question": "items", "track": "bus.live", "run": "{run}", "limit": 3}}"#));
    let items = rows(&of_run, "items");
    assert_eq!(items, rows(&all, "items"), "as the track without a run");
    let named: Vec<_> = items.iter().map(|i| (i["run"] == run.as_str(), i["number"].as_u64())).collect();
    assert_eq!(named, [(true, Some(0)), (false, Some(0)), (true, Some(1))], "the late one between the first two");
    let stats = ask(&source, &format!(r#"{{"question": "stats", "track": "bus.live", "run": "{run}"}}"#));
    assert_eq!(stats["count"], 151, "{stats}");
}
