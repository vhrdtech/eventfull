//! Runs opened by the store's threads for what draws ([RunOpener], CORE-250), over a link whose gate the test holds: each
//! run is opened once however its blocks come, no answer is older than the files, and a store or an opener that goes calls
//! its threads back.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{Catalogue, Missed, OpenedRun, ReadView, RunOpener, Store, StoreError, Subscription};

use crate::growth::sealed;
use crate::project::{Writing, notes_id, packets_id, put, volts_id, writer_in};
use crate::reads::{end, items, samples_end, timeline_items};
use crate::{PROJECT, World, until_told};

/// More than the threads of a store open at a time.
const RUNS: u64 = 24;
/// Items of each: a run's stream files take a block each.
const ITEMS: u64 = 60;

/// A project of [RUNS] closed runs on one timeline.
fn many() -> (World, Vec<RunId>) {
    World::new(|folder| {
        let store = writer_in(folder);
        let one = |seed| {
            let mut w = Writing::begin(&store, seed);
            w.push(ITEMS);
            let run = w.close();
            put(&store, run);
            run
        };
        let runs = (1..=RUNS).map(one).collect();
        store.close().expect("close the project");
        runs
    })
}

/// What `f` reads as what draws reads it: nothing waits.
fn drawing<R>((view, opener): (&ReadView, &RunOpener), f: impl FnOnce() -> R) -> R {
    view.read(|| opener.read(f))
}

/// Whether `run` is open; a panic when it failed.
fn is_open(store: &Store, run: RunId) -> bool {
    match store.opened_run(run) {
        Ok(_) => true,
        Err(StoreError::Opening { run: of }) => {
            assert_eq!(of, run);
            false
        }
        Err(e) => panic!("{run:?} does not open: {e}"),
    }
}

/// Blocks that come one at a time raise the store again and again, and what draws looks each time. No look opens a run a
/// second time, and the end is the timeline as this PC reads it.
#[test]
fn a_run_is_opened_once_however_its_blocks_come() {
    let (w, runs) = many();
    let store = w.remote();
    let mut told = store.subscribe();
    let (view, opener) = (ReadView::new(), store.run_opener());
    let mut catalogue = Catalogue::new();
    w.home.shut();
    let given = w.home.given().len();
    let mut looks = 0;
    until_told(&mut told, || {
        looks += 1;
        let is_whole = drawing((&view, &opener), || {
            opener.begin();
            catalogue.refresh(&store, &[]).expect("a refresh");
            assert!(catalogue.failed().is_empty(), "a run being opened did not fail");
            let timeline = store.timeline().expect("a timeline");
            timeline.track(packets_id()).expect("the track, whatever its runs lack");
            let open = runs.iter().filter(|run| is_open(&store, **run)).count();
            opener.let_go();
            open == runs.len() && catalogue.missed().is_none()
        });
        w.home.let_through(1);
        is_whole
    });
    assert!(w.home.given().len() - given >= runs.len(), "each run lacked a block at least");
    assert!(looks > 2, "it was looked at while blocks came");
    w.home.open_gate();
    for run in &runs {
        assert_eq!(store.openings_of(*run), 1, "{run:?}");
    }
    assert_eq!(catalogue.tracks().facts().count(), 3);
    let local = w.local();
    let got = opener.read(|| timeline_items(&store, packets_id())).expect("the timeline");
    assert!(got == timeline_items(&local, packets_id()).expect("the local timeline"), "the timeline's items");
    for run in &runs {
        assert_eq!(store.openings_of(*run), 1, "a read of an open run opens nothing: {run:?}");
    }
}

/// With the gate shut a look ends at once, says that the runs are on their way, and they come once it opens, those
/// in view without the rest.
#[test]
fn a_look_waits_for_no_run() {
    let (w, runs) = many();
    let store = w.remote();
    let mut told = store.subscribe();
    let (view, opener) = (ReadView::new(), store.run_opener());
    w.home.shut();
    let count = |store: &Store| runs.iter().filter(|run| is_open(store, **run)).count();
    assert_eq!(drawing((&view, &opener), || count(&store)), 0);
    assert_eq!(view.take_missed(), Some(Missed::Opening));
    assert!(opener.is_waiting());

    // the last asked for, which none of the threads has yet
    let last = *runs.last().expect("runs");
    let front = std::collections::BTreeSet::from([last]);
    opener.put_first(front);
    until_told(&mut told, || {
        let is_there = drawing((&view, &opener), || is_open(&store, last));
        w.home.let_through(1);
        is_there
    });
    w.home.open_gate();
    until_told(&mut told, || drawing((&view, &opener), || count(&store)) == runs.len());
    // a run is found open a moment before its opener is told so
    until_told(&mut told, || !opener.is_waiting());
}

/// A project whose one run is written on, and its writers.
fn being_written() -> (World, (Store, Writing)) {
    World::new(|folder| {
        let store = writer_in(folder);
        let mut writing = Writing::begin(&store, 1);
        put(&store, writing.run());
        writing.push(ITEMS);
        writing.seal();
        store.project().flush().expect("flush");
        (store, writing)
    })
}

/// Copies the files of folder `from`, and of the folders in it, to folder `to`.
fn copy_folder(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("the folder reads") {
        let entry = entry.expect("its entry");
        let to = to.join(entry.file_name());
        if entry.file_type().expect("its kind").is_dir() {
            std::fs::create_dir(&to).expect("a folder");
            copy_folder(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).expect("a file");
        }
    }
}

/// Refreshes `store` until it knows that `run` is closed.
fn until_closed((store, told): (&Store, &mut Subscription), run: RunId) {
    until_told(told, || {
        store.refresh().expect("refresh the remote one");
        store.snapshot().expect("snapshot").closed.contains(&run)
    });
}

/// Whether closed run `run` is open in `opened`; a panic when it failed, or lacks an item that `local` reads.
fn is_whole(opened: Result<OpenedRun, StoreError>, (local, run): (&Store, RunId)) -> bool {
    let opened = match opened {
        Err(StoreError::Opening { .. }) => return false,
        opened => opened.expect("the run opens"),
    };
    for track in [packets_id(), notes_id()] {
        let got = format!("{:?}", opened.chain_of(track).items(track, None).expect("its items"));
        assert!(got == items(local, run, track).expect("the local items"), "all of the closed run");
    }
    let samples = end(&opened, volts_id()).expect("its samples");
    assert_eq!(samples, samples_end(local, run).expect("the local samples"), "all of its samples");
    true
}

/// A run its owner writes on while it is being opened is read as its files are once the store knows of the change, never as
/// the answer that was on its way says.
#[test]
fn a_run_written_on_while_it_is_opened_is_never_shown_older() {
    let (w, (writer, mut writing)) = being_written();
    let run = writing.run();
    let (local, store) = (w.local(), w.remote());
    let mut told = store.subscribe();
    let (view, opener) = (ReadView::new(), store.run_opener());
    let reads = (&view, &opener);

    // while it is written, with a reader of its own
    w.home.shut();
    assert!(matches!(drawing(reads, || store.read_run(run)), Err(StoreError::Opening { .. })));
    writing.push(300);
    writing.seal();
    writer.project().flush().expect("flush");
    w.publish();
    w.home.open_gate();
    local.refresh().expect("refresh the local one");
    until_told(&mut told, || {
        store.refresh().expect("refresh the remote one");
        sealed(&store, run) == sealed(&local, run)
    });
    let want = items(&local, run, notes_id()).expect("the local items");
    until_told(&mut told, || match drawing(reads, || store.read_run(run)) {
        Err(StoreError::Opening { .. }) => false,
        Err(e) => panic!("{e}"),
        Ok(held) => {
            let got = format!("{:?}", held.chain_of(notes_id()).items(notes_id(), None).expect("its items"));
            assert!(got == want, "it reads on to what the store knows");
            true
        }
    });

    // and closed while the shared one is opened
    w.home.shut();
    assert!(!drawing(reads, || is_open(&store, run)));
    writing.push(300);
    writing.close();
    writer.project().flush().expect("flush");
    w.publish();
    w.home.open_gate();
    local.refresh().expect("refresh the local one");
    until_closed((&store, &mut told), run);
    until_told(&mut told, || is_whole(drawing(reads, || store.opened_run(run)), (&local, run)));
    writer.close().expect("close the project");
}

/// The store learns from the project file that a run was closed while the last bytes of the run's stream files are on their
/// way. The run is opened once they are here, never without them (CORE-260).
#[test]
fn a_closed_run_waits_for_the_last_bytes_of_its_stream_files() {
    let (w, (writer, mut writing)) = being_written();
    let run = writing.run();
    let (local, store) = (w.local(), w.remote());
    let mut told = store.subscribe();
    let (view, opener) = (ReadView::new(), store.run_opener());
    // it keeps the stream files open at the length they have now
    let held = store.read_run(run).expect("the run as it is written");

    w.home.shut();
    w.home.let_files_through(PROJECT);
    writing.push(300);
    writing.close();
    writer.project().flush().expect("flush");
    w.publish();
    local.refresh().expect("refresh the local one");
    until_closed((&store, &mut told), run);
    let at_once = view.read(|| store.opened_run(run));
    assert!(matches!(at_once, Err(StoreError::NotHere(_))), "the stream files still grow: {at_once:?}");
    assert_eq!(view.take_missed(), Some(Missed::NotHere));
    assert!(!drawing((&view, &opener), || is_open(&store, run)));

    w.home.open_gate();
    until_told(&mut told, || is_whole(drawing((&view, &opener), || store.opened_run(run)), (&local, run)));
    assert_eq!(store.openings_of(run), 1, "opened once for the state its files have now");
    drop(held);
    writer.close().expect("close the project");
}

/// The other PC lists the project file with a run's close before it lists the last bytes of the run's stream files.
#[test]
#[ignore = "CORE-261: a run opened from a list that lags stays short"]
fn a_closed_run_is_opened_again_once_its_stream_files_are_listed_whole() {
    let (w, (writer, mut writing)) = being_written();
    let run = writing.run();
    let (local, store) = (w.local(), w.remote());
    let mut told = store.subscribe();
    let (view, opener) = (ReadView::new(), store.run_opener());
    let held = store.read_run(run).expect("the run as it is written");
    // a folder whose project file is newer than its stream files
    let lagging = tempfile::tempdir().expect("scratch");
    copy_folder(&w.folder, lagging.path());
    writing.push(300);
    writing.close();
    writer.project().flush().expect("flush");
    std::fs::copy(w.folder.join(PROJECT), lagging.path().join(PROJECT)).expect("the newer project file");
    w.home.publish(lagging.path()).expect("the folder reads");
    local.refresh().expect("refresh the local one");
    until_closed((&store, &mut told), run);
    until_told(&mut told, || drawing((&view, &opener), || is_open(&store, run)));

    w.publish();
    // a reader of its own opens the files anew
    let samples = samples_end(&local, run).expect("the local samples");
    until_told(&mut told, || samples_end(&store, run).expect("the samples") == samples);
    assert!(is_whole(drawing((&view, &opener), || store.opened_run(run)), (&local, run)), "opened again");
    drop(held);
    writer.close().expect("close the project");
}

/// A store closed, or dropped, while its threads wait for blocks that never come ends them: this test would hang.
#[test]
fn a_store_that_goes_calls_its_threads_back() {
    let (w, runs) = many();
    for closes in [true, false] {
        let (files, _) = w.files_in(if closes { "closed" } else { "dropped" }, eventfull_remote_store::LONG);
        let store = crate::open(&files, eventfull_store::Follow::OnRefresh);
        let (view, opener) = (ReadView::new(), store.run_opener());
        w.home.shut();
        drawing((&view, &opener), || runs.iter().for_each(|run| assert!(!is_open(&store, *run))));
        w.home.wait_asked(1);
        if closes {
            store.close().expect("close the store");
            let after = drawing((&view, &opener), || store.opened_run(*runs.first().expect("runs")));
            assert!(after.is_err(), "a closed store opens no run over a link");
        }
        drop(store);
        w.home.open_gate();
    }
}

/// An opener that goes takes what it alone asked for with it, and another of the same store opens what it asks for.
#[test]
fn an_opener_that_goes_leaves_nothing_behind() {
    let (w, runs) = many();
    let (&first, others) = runs.split_first().expect("runs");
    let store = w.remote();
    let mut told = store.subscribe();
    let view = ReadView::new();
    w.home.shut();
    let opener = store.run_opener();
    drawing((&view, &opener), || runs.iter().for_each(|run| assert!(!is_open(&store, *run))));
    w.home.wait_asked(1);
    drop(opener);
    w.home.open_gate();
    let opener = store.run_opener();
    until_told(&mut told, || drawing((&view, &opener), || is_open(&store, first)));
    // threads were opening some of the others as the first opener went, and none was begun after
    let begun = others.iter().filter(|run| store.openings_of(**run) > 0).count();
    assert!(begun < others.len(), "{begun} runs were opened for nobody");
}
