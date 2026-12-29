//! Runs opened by the store's threads for what draws ([RunOpener], CORE-250), over a link whose gate the test holds: each
//! run is opened once however its blocks come, no answer is older than the files, and a store or an opener that goes calls
//! its threads back.

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_remote_store::LONG;
use eventfull_store::{
    Aborted, Catalogue, Change, CloseAs, Follow, Missed, OpenedRun, ReadView, RunOpener, Store, StoreError, StoreOptions, Subscription,
};

use crate::growth::sealed;
use crate::project::{Writing, notes_id, one_run, packets_id, put, tracks, volts_id, writer_in};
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
    // a thread opens it again: until it did the run is on its way, and never short once it is open
    until_told(&mut told, || is_whole(drawing((&view, &opener), || store.opened_run(run)), (&local, run)));
    assert_eq!(store.openings_of(run), 2, "opened again once");
    drop(held);
    writer.close().expect("close the project");
}

/// A closed run whose stream files the other PC lists cut by `cut`, opened from that list.
struct Lagging {
    w: World,
    run: RunId,
    local: Store,
    store: Store,
    told: Subscription,
    view: ReadView,
    opener: RunOpener,
}

impl Lagging {
    fn new(cut: impl Fn(usize) -> Option<usize>) -> Self {
        Self::of(cut, one_run)
    }

    /// [Self::new] of the run that `write` writes.
    fn of(cut: impl Fn(usize) -> Option<usize>, write: impl FnOnce(&Path) -> RunId) -> Self {
        let (w, run) = World::new(write);
        w.publish_cut(cut);
        let (local, store) = (w.local(), w.remote());
        let (told, opener) = (store.subscribe(), store.run_opener());
        let mut lagging = Self { w, run, local, store, told, view: ReadView::new(), opener };
        lagging.open();
        assert_eq!(lagging.openings(), 1);
        lagging
    }

    /// Waits until the run is open, as far as its files are listed.
    fn open(&mut self) {
        let Self { store, told, view, opener, run, .. } = self;
        until_told(told, || drawing((view, opener), || is_open(store, *run)));
    }

    fn openings(&self) -> u64 {
        self.store.openings_of(self.run)
    }

    /// What the timeline gives of `track`; None while the run is being opened.
    fn timeline(&self, track: TrackId) -> Option<String> {
        // what was missed before is not this read's
        self.view.take_missed();
        let got = drawing((&self.view, &self.opener), || timeline_items(&self.store, track));
        self.view.take_missed().is_none().then(|| got.expect("the timeline"))
    }

    /// [Self::timeline] once all it reads is here.
    fn timeline_here(&self, track: TrackId) -> String {
        let mut found = None;
        until_told(&mut self.store.subscribe(), || {
            found = self.timeline(track);
            found.is_some()
        });
        found.expect("waited for")
    }

    /// Waits until the run and the timeline are those of this PC's files.
    fn until_whole(&mut self) {
        let want = timeline_items(&self.local, packets_id()).expect("the local timeline");
        until_told(&mut self.store.subscribe(), || {
            let opened = drawing((&self.view, &self.opener), || self.store.opened_run(self.run));
            is_whole(opened, (&self.local, self.run)) && self.timeline(packets_id()).is_some_and(|got| got == want)
        });
    }
}

/// Half of a file of so many bytes, as [World::publish_cut] takes it.
const HALF: fn(usize) -> Option<usize> = |len| Some(len / 2);

/// What the timeline kept of a run opened short is let go once a newer list has the stream files whole, and who follows the
/// store is told of the run. A stream file not listed at all is no other case.
#[test]
fn a_timeline_kept_from_a_short_run_shows_the_whole_one() {
    for cut in [HALF, |_| None] {
        let mut l = Lagging::new(cut);
        let want = timeline_items(&l.local, packets_id()).expect("the local timeline");
        assert_ne!(l.timeline_here(packets_id()), want, "the run is short");
        l.told.take();

        l.w.publish();
        let again = Change::Run { run: l.run, writer: false };
        let since = std::time::Instant::now();
        // bytes that come tell of nothing
        while !l.told.wait(LONG).contains(&again) {
            assert!(since.elapsed() < LONG, "nobody was told that the run is to be read again");
        }
        l.until_whole();
        assert_eq!(l.openings(), 2, "opened again once");
        // and whole it stays, whatever is listed
        l.w.publish();
        l.until_whole();
        assert_eq!(l.openings(), 2);
    }
}

/// An aborted run states no length of its stream files: one whose last piece is not closed lacks its end.
#[test]
fn a_short_run_that_states_no_lengths_is_opened_again() {
    let mut l = Lagging::of(HALF, |folder| {
        let store = writer_in(folder);
        let mut writing = Writing::begin(&store, 1);
        writing.push(ITEMS);
        let run = writing.end(CloseAs::Aborted { why: "a test" });
        store.put(run, &tracks(), None, Aborted::Allow).expect("put");
        store.close().expect("close the project");
        run
    });
    l.w.publish();
    l.until_whole();
    assert_eq!(l.openings(), 2, "opened again once");
}

/// A newer list with the stream files as short as before opens nothing. One with more of them gives what more there is, and
/// the one that has them whole gives the run.
#[test]
fn a_run_stays_short_until_its_files_are_listed_longer() {
    let mut l = Lagging::new(HALF);
    let short = l.timeline_here(packets_id());
    l.w.publish_cut(HALF);
    l.open();
    assert_eq!(l.timeline_here(packets_id()), short, "nothing changed");
    assert_eq!(l.openings(), 1);

    l.w.publish_cut(|len| Some(len * 3 / 4));
    l.open();
    assert_eq!(l.openings(), 2);
    let longer = l.timeline_here(packets_id());
    assert!(longer.len() > short.len(), "what more there is");

    l.w.publish();
    l.until_whole();
    assert_eq!(l.openings(), 3);

    std::fs::write(l.w.folder.join("other.txt"), "another file").expect("write");
    l.w.publish();
    l.until_whole();
    assert_eq!(l.openings(), 3, "whole, it is not opened again");
}

/// A stream file cut short for good never has the length that the run's close states. The run opens at once with what there
/// is, as over files of this PC, and is not opened again, whatever else the lists that come say.
#[test]
fn a_run_cut_short_for_good_is_opened_once() {
    let l = Lagging::new(HALF);
    let cut = tempfile::tempdir().expect("scratch");
    copy_folder(&l.w.folder, cut.path());
    cut_files(cut.path(), false);
    let near = Store::open_read(&cut.path().join(PROJECT), StoreOptions::deterministic(), Follow::OnRefresh).expect("open the cut project");
    let want = timeline_items(&near, packets_id()).expect("the timeline of the cut project");
    assert_eq!(l.timeline_here(packets_id()), want, "what there is");
    // a read of a block not here yet would say so
    l.w.home.shut();
    for n in 0..5 {
        std::fs::write(l.w.folder.join(format!("{n}.txt")), "another file").expect("write");
        l.w.publish_cut(HALF);
        assert!(drawing((&l.view, &l.opener), || is_open(&l.store, l.run)), "it stays open");
        assert_eq!(l.timeline(packets_id()).as_ref(), Some(&want), "and as it was");
    }
    l.w.home.open_gate();
    assert_eq!(l.openings(), 1);
}

/// Halves every file in the folders of `folder`; `is_within` for the files of a folder in it.
fn cut_files(folder: &Path, is_within: bool) {
    for entry in std::fs::read_dir(folder).expect("the folder reads") {
        let entry = entry.expect("its entry");
        let len = entry.metadata().expect("its length").len();
        if entry.file_type().expect("its kind").is_dir() {
            cut_files(&entry.path(), true);
        } else if is_within {
            let file = std::fs::File::options().write(true).open(entry.path()).expect("a stream file");
            file.set_len(len / 2).expect("cut it");
        }
    }
}

/// Runs that are whole are never opened again, and ask for no block, however often the files are listed anew.
#[test]
fn whole_runs_are_opened_once_whatever_is_listed() {
    let (w, runs) = many();
    let store = w.remote();
    let mut told = store.subscribe();
    let reads = (&ReadView::new(), &store.run_opener());
    let are_open = || drawing(reads, || runs.iter().filter(|run| is_open(&store, **run)).count()) == runs.len();
    until_told(&mut told, are_open);
    // a run opened again would wait behind it
    w.home.shut();
    for n in 0..5 {
        std::fs::write(w.folder.join(format!("{n}.txt")), "another file").expect("write");
        w.publish();
        assert!(are_open(), "they stay open");
    }
    w.home.open_gate();
    for run in &runs {
        assert_eq!(store.openings_of(*run), 1, "{run:?}");
    }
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
