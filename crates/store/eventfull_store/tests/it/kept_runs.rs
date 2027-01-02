//! The opened runs a store keeps (CORE-291): how often a question over many runs opens them, and what they hold.

use std::sync::Arc;
use std::time::Instant;

use eventfull_core::{EventsDef, InputReadOwned, RunId, TrackId, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{
    Aborted, Catalogue, CloseAs, EventsChain, EventsOptions, Follow, KeptRuns, NotedFiles, RunOptions, Stale, Storage, Store, StoreOptions,
    UNSAVED_BYTES_DEFAULT,
};
use eventfull_time::{ClockSpan, Tick, TickSpan};

use crate::common::{self, HOST, W};

/// Ticks from one pass' start to the next's.
const PASS: i64 = 1000;

/// Items [push] gives a track.
const ITEMS: i64 = 4;

/// The identity of track `label`.
fn identity(label: &str) -> TrackIdentityOwned {
    let def = common::track(1, 1, label, "a", EventsDef::INSTANTS);
    let dimensions = def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    TrackIdentityOwned::new(def.key.get(), dimensions).expect("unique names")
}

/// The id of track `label`.
fn id_of(label: &str) -> TrackId {
    identity(label).id()
}

/// The ticks of pass `n`.
fn span_of(n: usize) -> ClockSpan {
    let start = i64::try_from(n).expect("few passes") * PASS;
    ClockSpan {
        clock: HOST,
        span: TickSpan::new(Tick(start), Tick(start + PASS)).expect("a span"),
    }
}

/// A closed run of `labels`, each with a few items within `at`, that read what `inputs` says; put over `at`.
fn run(store: &Store, seed: u64, labels: &[String], at: ClockSpan, inputs: Vec<InputReadOwned>) -> RunId {
    run_in(store, (seed, EventsChain::Shared), labels, at, inputs, RunOptions::deterministic())
}

/// [run], its tracks in chains as `chain` says.
fn run_in(
    store: &Store,
    (seed, chain): (u64, EventsChain),
    labels: &[String],
    at: ClockSpan,
    inputs: Vec<InputReadOwned>,
    options: RunOptions,
) -> RunId {
    let mut record = common::run_record(seed);
    record.inputs = inputs;
    let mut w = W::new(store.begin_run(&record, options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    for (number, label) in (1..).zip(labels) {
        let def = common::track(number, 1, label, "a", EventsDef::INSTANTS);
        let events = w.add_events_track_with(&def, EventsOptions { chain, ..Default::default() }).expect("track");
        w.events.insert(number, events);
        push(&mut w, number, at.span.start());
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    let tracks: Vec<TrackId> = labels.iter().map(|l| id_of(l)).collect();
    store.put(id, &tracks, Some(at), Aborted::Refuse).expect("put");
    id
}

/// A few items of track `number` from `start` on.
fn push<R: common::Closes>(w: &mut W<R>, number: u32, start: Tick) {
    for i in 0..ITEMS {
        let tick = Tick(start.0 + i);
        w.push(number, tick, tick, 0, &[7; 16]).expect("push");
    }
}

/// The labels of the tracks each capture of [passes] has.
fn captured(tracks: usize) -> Vec<String> {
    (0..tracks).map(|t| format!("rx{t}")).collect()
}

/// `n` passes, one after the other: each a capture of `tracks` tracks and a result on `det` that read all its first one holds.
fn passes(store: &Store, n: usize, tracks: usize) {
    passes_from(store, 0, n, tracks);
}

/// [passes], the first of them pass `first`.
fn passes_from(store: &Store, first: usize, n: usize, tracks: usize) {
    let labels = captured(tracks);
    for pass in first..first + n {
        let (at, seed) = (span_of(pass), 2 * pass as u64);
        let capture = run(store, seed + 1, &labels, at, Vec::new());
        let read = TrackReadOwned { identity: identity("rx0"), range: None };
        let input = InputReadOwned { run: capture, tracks: vec![read], last_close: None };
        run(store, seed + 2, &["det".to_owned()], at, vec![input]);
    }
}

/// What the three questions of an application over all runs answer, each of a timeline of its own.
fn stale(store: &Store) -> usize {
    store.timeline().expect("timeline").stale(id_of("det")).expect("stale").len()
}

fn layers(store: &Store, tracks: usize) -> usize {
    let t = store.timeline().expect("timeline");
    captured(tracks).iter().map(|l| t.track(id_of(l)).expect("track").layers.len()).sum()
}

fn all_tracks(store: &Store) -> usize {
    let mut c = Catalogue::new();
    c.refresh(store, &[]).expect("refresh");
    c.tracks().facts().len()
}

/// How often `ask` has the store open a run.
fn openings<T>(store: &Store, ask: impl FnOnce() -> T) -> (T, u64) {
    let before = store.kept_runs().opened;
    let answer = ask();
    (answer, store.kept_runs().opened - before)
}

/// A project of `n` passes of `tracks` tracks, opened with the bounds given for opened runs and for what is known of them.
fn project(root: &std::path::Path, (n, tracks): (usize, usize), bounds: Option<(usize, usize)>) -> Store {
    let path = common::project_path(root);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    passes(&store, n, tracks);
    store.close().expect("close");
    drop(store);
    let mut options = StoreOptions::deterministic();
    if let Some((opened, facts)) = bounds {
        (options.opened_runs_bytes_max, options.run_facts_bytes_max) = (opened, facts);
    }
    Store::open(&path, options).expect("store")
}

/// Every item of track `label`, read.
fn items(store: &Store, label: &str) -> usize {
    let t = store.timeline().expect("timeline").track(id_of(label)).expect("track");
    let mut cursor = t.cursor(None).expect("cursor");
    let mut items = 0;
    while let Some(batch) = cursor.next_batch(std::num::NonZeroUsize::new(64).expect("64")).expect("items") {
        assert!(batch.holes.is_empty(), "{:?}", batch.holes);
        items += batch.items.len();
    }
    items
}

/// Runs of [project]s here, more than the 256 a store kept before.
const PASSES: usize = 150;

#[test]
fn a_question_asked_again_opens_no_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (PASSES, 3), None);
    let (found, opened) = openings(&store, || stale(&store));
    assert_eq!((found, opened), (0, 2 * PASSES as u64), "the first opens each run once");
    for _ in 0..3 {
        assert_eq!(openings(&store, || stale(&store)), (0, 0));
        assert_eq!(openings(&store, || layers(&store, 3)), (3 * PASSES, 0));
        assert_eq!(openings(&store, || all_tracks(&store)), (4, 0));
    }
    assert_eq!(store.kept_runs().runs, 2 * PASSES);
}

/// With no room for a tenth of the runs, what reads no item is still answered from what is known, and the rest opens each run
/// it reads once.
#[test]
fn with_too_little_room_each_question_opens_a_run_once() {
    let root = tempfile::tempdir().expect("scratch");
    let bound = 1 << 20;
    let store = project(root.path(), (PASSES, 3), Some((bound, 128 << 20)));
    let first = openings(&store, || stale(&store));
    assert_eq!(first.0, 0);
    assert!(first.1 <= 3 * 2 * PASSES as u64, "{} openings", first.1);
    assert!(store.kept_runs().runs < PASSES / 5, "{:?}", store.kept_runs());
    openings(&store, || all_tracks(&store));
    for _ in 0..2 {
        assert_eq!(openings(&store, || stale(&store)), (0, 0));
        assert_eq!(openings(&store, || all_tracks(&store)), (4, 0));
        let (read, opened) = openings(&store, || layers(&store, 3));
        assert_eq!(read, 3 * PASSES);
        assert!(opened <= PASSES as u64, "{opened} openings of {PASSES} captures, for three tracks");
        assert!(store.kept_runs().bytes <= bound);
    }
}

/// Nor is there room for what is known: each question costs openings in proportion to the runs, never more.
#[test]
fn with_no_room_at_all_openings_stay_linear() {
    let root = tempfile::tempdir().expect("scratch");
    let opened = |n: usize| {
        let root = root.path().join(n.to_string());
        std::fs::create_dir(&root).expect("scratch");
        let store = project(&root, (n, 2), Some((0, 0)));
        stale(&store);
        let counts = [
            openings(&store, || stale(&store)).1,
            openings(&store, || layers(&store, 2)).1,
            openings(&store, || all_tracks(&store)).1,
        ];
        assert!(store.kept_runs().runs <= 1 && store.kept_runs().facts_bytes == 0);
        counts
    };
    let (few, many) = (opened(20), opened(40));
    for (few, many) in few.into_iter().zip(many) {
        assert!(many <= 2 * few && few <= 6 * 40, "{few} openings for 20 passes, {many} for 40");
    }
}

#[test]
fn opened_runs_stay_within_their_bytes_and_one_past_them_still_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (60, 3), Some((1 << 20, 1 << 20)));
    for label in ["rx0", "rx1", "det"] {
        assert_eq!(items(&store, label), 60 * usize::try_from(ITEMS).expect("few"));
        let KeptRuns { runs, bytes, facts_bytes, .. } = store.kept_runs();
        assert!(bytes <= 1 << 20 && runs > 1, "{runs} runs of {bytes} bytes");
        assert!(facts_bytes <= 1 << 20);
    }
    drop(store);
    let mut options = StoreOptions::deterministic();
    options.opened_runs_bytes_max = 1;
    let store = Store::open(&common::project_path(root.path()), options).expect("store");
    assert_eq!(items(&store, "rx2"), 60 * usize::try_from(ITEMS).expect("few"));
    let kept = store.kept_runs();
    assert!(kept.runs == 1 && kept.bytes > 1, "{kept:?}: the one used last stays alone");
}

/// The count is what bounds them, so it is held against the allocator.
#[test]
fn the_bytes_counted_are_about_those_allocated() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (100, 8), None);
    // what all runs share, and the index of the file
    let runs: Vec<RunId> = store.project().state().runs.keys().copied().collect();
    store.described(runs[0]).expect("described");
    let (live, kept) = (crate::alloc::live_bytes(), store.kept_runs().bytes);
    for id in runs {
        _ = store.described(id).expect("described");
    }
    let (now, counted) = (crate::alloc::live_bytes() - live, store.kept_runs().bytes - kept);
    let share = counted as f64 / now as f64;
    assert!((0.7..=1.3).contains(&share), "{counted} counted of {now} allocated: {share:.2}");
}

/// The files of this process below `root` that are open.
#[cfg(target_os = "linux")]
fn files_open(root: &std::path::Path) -> usize {
    let open = std::fs::read_dir("/proc/self/fd").expect("the list of descriptors");
    let places = open.filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok());
    places.filter(|place| place.starts_with(root)).count()
}

#[cfg(target_os = "linux")]
#[test]
fn runs_with_stream_files_share_a_few_descriptors() {
    let root = tempfile::tempdir().expect("scratch");
    let root = root.path().canonicalize().expect("scratch");
    let path = common::project_path(&root);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let labels = captured(2);
    let n = 60;
    for pass in 0..n {
        let options = RunOptions::deterministic();
        run_in(&store, (pass + 1, EventsChain::Own), &labels, span_of(pass as usize), Vec::new(), options);
    }
    store.close().expect("close");
    drop(store);
    let mut options = StoreOptions::deterministic();
    options.open_files_max = std::num::NonZeroUsize::new(4).expect("4");
    let store = Store::open(&path, options).expect("store");
    let before = files_open(&root);
    for _ in 0..2 {
        for label in &labels {
            assert_eq!(items(&store, label), n as usize * usize::try_from(ITEMS).expect("few"));
        }
        assert_eq!(store.kept_runs().runs, n as usize);
        let more = files_open(&root) - before;
        // the files read last, and the project file, which every opened run holds
        assert!(more <= 5, "{more} files more open for {n} runs");
    }
}

/// A run opened again with nothing of it changed leaves the tracks kept of it; one written on takes them with it.
#[test]
fn a_changed_run_is_read_anew_and_an_unchanged_one_keeps_its_tracks() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (3, 2), None);
    let track = |label: &str| store.timeline().expect("timeline").track(id_of(label)).expect("track");
    let (rx, det) = (track("rx0"), track("det"));
    let run = *rx.current().first().expect("a run");
    // its own reader opens the run anew, as a caller that needs one does
    let ((), opened) = openings(&store, || drop(store.read_run(run).expect("run")));
    assert_eq!(opened, 1);
    assert!(std::sync::Arc::ptr_eq(&rx, &track("rx0")) && std::sync::Arc::ptr_eq(&det, &track("det")), "kept");
    drop((rx, det));
    let before = items(&store, "rx0");
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("reopen"));
    let number = w.track_number(id_of("rx0")).expect("the run's track");
    let parked = w.events(number).expect("its handle, parked");
    w.events.insert(number, parked);
    let end = store
        .timeline()
        .expect("timeline")
        .run_extent(run, id_of("rx0"))
        .expect("extent")
        .expect("items")
        .span
        .end();
    push(&mut w, number, end);
    w.close(CloseAs::Closed).expect("close");
    let (after, opened) = openings(&store, || items(&store, "rx0"));
    assert_eq!(after, before + usize::try_from(ITEMS).expect("few"), "what it was written on is read");
    assert!(opened >= 1, "opened anew");
    let now = store
        .timeline()
        .expect("timeline")
        .run_extent(run, id_of("rx0"))
        .expect("extent")
        .expect("items")
        .span;
    assert!(now.end() > end, "and its extent is the new one");
}

/// An eviction closes the run, not what is known of it: the same stale inputs are found, with room for none.
#[test]
fn a_stale_input_is_found_whatever_the_bounds() {
    let root = tempfile::tempdir().expect("scratch");
    let of_bounds = |bounds: (usize, usize)| {
        let root = root.path().join(format!("{}-{}", bounds.0, bounds.1));
        std::fs::create_dir(&root).expect("scratch");
        let store = project(&root, (10, 2), Some(bounds));
        assert_eq!(stale(&store), 0);
        // a capture made again over the third pass
        let again = run(&store, 1000, &captured(2), span_of(2), Vec::new());
        for _ in 0..2 {
            let found = store.timeline().expect("timeline").stale(id_of("det")).expect("stale");
            let [one] = found.as_slice() else { panic!("{found:?}") };
            let Stale::Replaced(parts) = &one.why else { panic!("{one:?}") };
            assert!(parts.iter().all(|p| p.owner.is_some_and(|o| o.run == again)));
        }
    };
    for bounds in [(1 << 30, 1 << 30), (0, 1 << 30), (1 << 30, 0), (0, 0)] {
        of_bounds(bounds);
    }
}

/// Runs whose bytes lie in memory alone: closing one's reader takes none of them, and none are counted as the reader's.
#[test]
fn runs_held_in_memory_are_neither_lost_nor_counted() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = StoreOptions::deterministic();
    options.opened_runs_bytes_max = 1;
    let store = Store::open(&common::project_path(root.path()), options).expect("store");
    let (n, payload) = (12, vec![9u8; 64 << 10]);
    for pass in 0..n {
        let storage = Storage::Unsaved { bytes_max: UNSAVED_BYTES_DEFAULT };
        let begun = store.begin_run(&common::run_record(pass + 1), RunOptions { storage, ..RunOptions::deterministic() });
        let mut w = W::new(begun.expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_events_track(&common::track(1, 1, "rx0", "a", EventsDef::INSTANTS)).expect("track");
        let at = span_of(pass as usize);
        for i in 0..8 {
            let tick = Tick(at.span.start().0 + i);
            w.push(1, tick, tick, 0, &payload).expect("push");
        }
        let id = w.id();
        w.close(CloseAs::Closed).expect("close");
        store.put(id, &[id_of("rx0")], Some(at), Aborted::Refuse).expect("put");
    }
    for _ in 0..3 {
        assert_eq!(items(&store, "rx0"), 8 * n as usize, "every run reads whole");
        let kept = store.kept_runs();
        assert!(kept.runs <= 1 && kept.bytes < 8 * payload.len(), "{kept:?}");
    }
}

/// The second piece of a project file restates what the first defines: an open looks for each of its tracks among what the
/// piece carries, in one walk, not one per track. Counted in bytes allocated, as each block walked is
/// read into memory of its own.
#[test]
fn an_open_past_one_piece_costs_what_the_runs_do() {
    let root = tempfile::tempdir().expect("scratch");
    let allocated = |n: usize| {
        let root = root.path().join(n.to_string());
        std::fs::create_dir(&root).expect("scratch");
        let path = common::project_path(&root);
        // cut once, past the middle of the file
        let mut options = StoreOptions::deterministic();
        options.project.cut.bytes = exact_units::Bytes::new(60_000 * n as u64);
        let store = Store::open(&path, options).expect("store");
        passes(&store, n, 24);
        store.close().expect("close");
        let before = crate::alloc::counts().1;
        let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
        let bytes = crate::alloc::counts().1 - before;
        drop(store);
        bytes
    };
    let (few, many) = (allocated(20), allocated(80));
    // four times the runs; a walk per track took five times the bytes, and more the longer the file
    assert!(2 * many <= 9 * few, "{few} bytes allocated over 20 passes, {many} over 80");
}

/// What opening each run of a project costs, once the first was open: bytes allocated and bytes read of the files, both a run.
/// `write` writes the project.
fn cost_of_opening(root: &std::path::Path, write: impl FnOnce(&std::path::Path)) -> (u64, u64) {
    std::fs::create_dir(root).expect("scratch");
    let path = common::project_path(root);
    write(&path);
    let files = Arc::new(NotedFiles::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&path, options, Follow::OnRefresh).expect("store");
    let runs: Vec<RunId> = store.project().state().runs.keys().copied().collect();
    // what the first one reads for all
    drop(store.read_run(runs[0]).expect("run"));
    let (allocated, read) = (crate::alloc::counts().1, files.bytes_read().get());
    for run in &runs {
        drop(store.read_run(*run).expect("run"));
    }
    let n = runs.len() as u64;
    ((crate::alloc::counts().1 - allocated) / n, (files.bytes_read().get() - read) / n)
}

/// Each session writes index pages of its own, and runs that share their tracks share the pages: a run takes those of its
/// tracks by reference, however many sessions wrote the file, and no page is read for it (CORE-293).
#[test]
fn a_run_opens_at_the_same_cost_however_many_sessions_wrote_the_file() {
    let root = tempfile::tempdir().expect("scratch");
    let over = |sessions: usize| {
        cost_of_opening(&root.path().join(sessions.to_string()), |path| {
            for session in 0..sessions {
                let store = Store::open(path, StoreOptions::deterministic()).expect("store");
                passes_from(&store, session * (80 / sessions), 80 / sessions, 12);
                store.close().expect("close");
            }
        })
    };
    let (few, many) = (over(1), over(40));
    assert!(4 * many.0 <= 5 * few.0, "{few:?} bytes allocated and read a run over one session, {many:?} over 40");
    assert!(many.1 <= few.1, "{few:?} bytes allocated and read a run over one session, {many:?} over 40");
}

/// A piece that holds other runs costs a run's opening a place in the list of each track they share, not its pages: 3.6 KB a
/// piece for two tracks, 11.6 KB before (CORE-293).
#[test]
fn a_piece_of_other_runs_costs_an_opening_little() {
    let root = tempfile::tempdir().expect("scratch");
    let over = |pieces: usize| {
        cost_of_opening(&root.path().join(pieces.to_string()), |path| {
            let store = Store::open(path, StoreOptions::deterministic()).expect("store");
            for piece in 0..pieces {
                passes_from(&store, piece * (60 / pieces), 60 / pieces, 2);
                store.project().cut().expect("cut");
            }
            store.close().expect("close");
        })
    };
    let (few, many) = (over(2), over(30));
    assert!(
        many.0 <= few.0 + 28 * 5_000,
        "{few:?} bytes allocated and read a run over 2 pieces, {many:?} over 30"
    );
}

/// Run records are let go with the rest of what is known. What was learned of them stays, so who read a run and which run an
/// id names are answered with no run opened (CORE-293).
#[test]
fn a_record_let_go_opens_no_run_for_what_was_learned_of_it() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (20, 2), Some((0, 0)));
    let capture = store.timeline().expect("timeline").track(id_of("rx0")).expect("track").layers[0].run;
    let ask = || {
        let readers = store.read_by(capture, id_of("rx0")).expect("readers");
        (format!("{readers:?}"), format!("{:?}", store.claim(capture).expect("claim")))
    };
    let (first, opened) = openings(&store, ask);
    assert!(opened >= 40, "{opened} openings: every run is learned");
    assert_eq!(store.kept_runs().facts_bytes, 0, "no record stays");
    assert_eq!(openings(&store, ask), (first, 0));
    // what needs the record itself finds it again in the run's file
    assert_eq!(stale(&store), 0);
}

/// The record of a run being written stays whatever the bound, and goes as the run closes.
#[test]
fn the_record_of_a_run_being_written_stays_until_it_closes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = project(root.path(), (2, 2), Some((0, 0)));
    let w = W::new(store.begin_run(&common::run_record(999), RunOptions::deterministic()).expect("begin"));
    assert!(store.kept_runs().facts_bytes > 0, "{:?}", store.kept_runs());
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(store.kept_runs().facts_bytes, 0);
    // one refused leaves none either
    let twice = W::new(store.begin_run(&common::run_record(1000), RunOptions::deterministic()).expect("begin"));
    let held = store.kept_runs().facts_bytes;
    assert!(store.begin_run(&common::run_record(1000), RunOptions::deterministic()).is_err(), "the id is taken");
    assert_eq!(store.kept_runs().facts_bytes, held);
    twice.close(CloseAs::Closed).expect("close");
}

/// Prints what each question costs over about 900 runs in a file written at once: run it with `--release --run-ignored only --no-capture`.
#[test]
#[ignore = "a measurement, of no outcome"]
fn measure_questions_over_a_file_written_at_once() {
    measure((450, 12), 1, None);
}

/// As the one before, the file written over many sessions.
#[test]
#[ignore = "a measurement, of no outcome"]
fn measure_questions_over_a_file_of_many_sessions() {
    measure((120, 12), 40, None);
}

/// As the first, with room for about a tenth of the runs.
#[test]
#[ignore = "a measurement, of no outcome"]
fn measure_questions_with_little_room() {
    measure((450, 12), 1, Some(6 << 20));
}

/// What each question costs over `n` passes of `tracks` tracks, written over `sessions` openings of the project.
#[expect(clippy::print_stdout, reason = "the measurement's report")]
fn measure((n, tracks): (usize, usize), sessions: usize, opened_max: Option<usize>) {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let each = n / sessions;
    for session in 0..sessions {
        let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
        passes_from(&store, session * each, each, tracks);
        store.close().expect("close");
    }
    let mut options = StoreOptions::deterministic();
    options.opened_runs_bytes_max = opened_max.unwrap_or(options.opened_runs_bytes_max);
    println!(
        "{} runs over {sessions} sessions, at most {} MB open",
        2 * n,
        options.opened_runs_bytes_max / 1_000_000
    );
    let store = Store::open(&path, options).expect("store");
    let before = crate::alloc::live_bytes();
    for round in 1..=3 {
        for (name, ask) in [
            ("stale", &stale as &dyn Fn(&Store) -> usize),
            ("track", &|s| layers(s, tracks)),
            ("list", &all_tracks),
        ] {
            let (opened, at) = (store.kept_runs().opened, Instant::now());
            std::hint::black_box(ask(&store));
            let took = at.elapsed();
            let kept = store.kept_runs();
            println!(
                "round {round} {name}: {:.0} ms, {} openings, {:.1} MB held, {} runs kept of {:.1} MB, {:.1} MB of facts",
                took.as_secs_f64() * 1e3,
                kept.opened - opened,
                (crate::alloc::live_bytes() - before) as f64 / 1e6,
                kept.runs,
                kept.bytes as f64 / 1e6,
                kept.facts_bytes as f64 / 1e6,
            );
        }
    }
}
