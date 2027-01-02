//! A track with a keep rule in a project file (CORE-277): its pieces are files in a folder of its own, the oldest go by a delete,
//! and what went is a hole to every reader, now and opened anew.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{CallOwned, KeepOnDisk, KeepRule, KeptSpan, KeptStretchOwned, NamedByOwned, OnHungJudge, RunId};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, Follow, HoleWhy, JudgeNoticeWhat, NoJudge, NoKeepRule, OpLog, Refused, RunOptions, Store,
    StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, push, read, rx_id, set, window, window_on_disk};

fn open(root: &Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("the project")
}

fn folder(root: &Path, run: RunId) -> PathBuf {
    eventfull_store::layout::stream_folder(&eventfull_store::layout::files_dir(&common::project_path(root)), run, rx_id())
}

/// The numbers of the piece files there.
fn files(root: &Path, run: RunId) -> Vec<u64> {
    let names = std::fs::read_dir(folder(root, run)).expect("its folder").map(|e| e.expect("a file").file_name());
    let mut seqs: Vec<u64> = names
        .map(|n| n.to_str().and_then(|n| n.strip_suffix(".wwt")).expect("a piece").parse().expect("a number"))
        .collect();
    seqs.sort_unstable();
    seqs
}

fn tick(n: u64) -> Tick {
    Tick(i64::try_from(10 * n).expect("small"))
}

fn ticks(from: u64, to: u64) -> TickSpan {
    TickSpan::new(tick(from), tick(to)).expect("a span")
}

/// The numbers of the items gone; each of `0..to` is there or in a hole by the rule.
fn gone(store: &Store, to: u64) -> Vec<(u64, u64)> {
    let (items, holes) = read(store);
    let holes: Vec<(u64, u64)> = holes
        .into_iter()
        .map(|h| match h {
            HoleWhy::Dropped(h) => h.items,
            why => panic!("nothing else is missing: {why:?}"),
        })
        .collect();
    let went: BTreeSet<u64> = holes.iter().flat_map(|(a, b)| *a..*b).collect();
    assert_eq!(
        items,
        (0..to).filter(|n| !went.contains(n)).collect::<Vec<_>>(),
        "every item outside the holes, once"
    );
    holes
}

/// Its run written on after the project was opened anew.
pub(crate) fn again(store: &Store, run: RunId) -> W<StoreWriter> {
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("reopened"));
    let number = w.track_number(rx_id()).expect("its track");
    let h = w.events(number).expect("its handle");
    w.events.insert(1, h);
    w
}

fn keep(store: &Store, run: RunId, span: TickSpan) {
    let stretch = KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track: rx_id(), span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    };
    store.call(CallOwned::KeptStretch(stretch)).expect("kept");
}

/// A window of bytes in a file: the folder holds no more than the window and a few pieces, readers see one hole, the same closed,
/// opened anew and written on.
#[test]
fn a_window_in_a_file_lets_its_oldest_files_go() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    let answer = store.set_keep_rule(None, (run, rx_id()), window_on_disk(None, Some(4 * MIB))).expect("a rule");
    assert_eq!(answer.kept_by, None, "it takes effect");
    push(&mut w, 0, 20_000);
    let holes = gone(&store, 20_000);
    let [(0, first)] = holes[..] else { panic!("one hole: {holes:?}") };
    assert!(first > 12_000, "{first}");
    w.close(CloseAs::Closed).expect("close");
    // the close seals what waited, and the window moves once more
    let holes = gone(&store, 20_000);
    assert!(matches!(holes[..], [(0, to)] if to >= first), "{holes:?}");
    store.close().expect("closed");
    let there = files(root.path(), run);
    assert!(there[0] > 0 && there.len() < 12, "the oldest are deleted: {there:?}");
    let store = open(root.path());
    assert_eq!(gone(&store, 20_000), holes, "opened anew, the same");
    let mut w = again(&store, run);
    push(&mut w, 20_000, 30_000);
    w.close(CloseAs::Closed).expect("close");
    let later = gone(&store, 30_000);
    assert!(matches!(later[..], [(0, to)] if to > first), "it goes on: {later:?}");
    store.close().expect("closed");
    assert!(files(root.path(), run)[0] > there[0], "more are deleted");
    assert_eq!(gone(&open(root.path()), 30_000), later);
}

/// A kept stretch stays in its files between two holes.
#[test]
fn a_kept_stretch_keeps_its_files() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window_on_disk(None, Some(2 * MIB))));
    keep(&store, run, ticks(5000, 5100));
    push(&mut w, 0, 20_000);
    let holes = gone(&store, 20_000);
    let [(0, a), (b, c)] = holes[..] else {
        panic!("two holes: {holes:?}")
    };
    assert!(a <= 5000 && b >= 5100 && c > 14_000, "{holes:?}");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let there = files(root.path(), run);
    assert!(there.windows(2).any(|p| p[1] > p[0] + 1), "a piece between others went: {there:?}");
    let store = open(root.path());
    assert_eq!(gone(&store, 20_000), holes);
    let mut w = again(&store, run);
    push(&mut w, 20_000, 26_000);
    let later = gone(&store, 26_000);
    assert_eq!(later[0], holes[0], "the stretch is kept on");
    assert!(later[1].1 > c, "{later:?}");
}

/// Another process follows the run while its files go: each item is there or told gone by the rule, never lost.
#[test]
fn a_follower_reads_holes_where_files_went() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window_on_disk(None, Some(2 * MIB))));
    keep(&store, run, ticks(3000, 3100));
    let mut reader: Option<Arc<Store>> = None;
    for n in 0..12 {
        push(&mut w, n * 1000, (n + 1) * 1000);
        w.seal_all().expect("sealed");
        let reader = reader.get_or_insert_with(|| {
            Arc::new(
                Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::default()).expect("a reader"),
            )
        });
        reader.refresh().expect("refreshed");
        let (items, holes) = read(reader);
        let gone: BTreeSet<u64> = holes
            .iter()
            .flat_map(|h| match h {
                HoleWhy::Dropped(h) => h.items.0..h.items.1,
                why => panic!("nothing else is missing: {why:?}"),
            })
            .collect();
        assert_eq!(items, (0..(n + 1) * 1000).filter(|n| !gone.contains(n)).collect::<Vec<_>>(), "{holes:?}");
    }
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
}

/// A reader that has looked at the files and not since: what goes meanwhile it reads on, or tells gone once it looks again. It never
/// tells damage.
#[test]
fn a_reader_behind_the_deletes_tells_no_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window_on_disk(None, Some(2 * MIB))));
    push(&mut w, 0, 2000);
    w.seal_all().expect("sealed");
    let path = common::project_path(root.path());
    let opened = || Store::open_read(&path, StoreOptions::deterministic(), Follow::default()).expect("a reader");
    // one has read each file, one has only listed them
    let (has_read, has_listed) = (opened(), opened());
    assert_eq!(read(&has_read).0.len(), 2000);
    let listed = has_listed.timeline().expect("a timeline");
    let track = listed.track(rx_id()).expect("the track");
    push(&mut w, 2000, 9000);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let first = files(root.path(), run)[0];
    assert!(first > 0, "files went");
    match track.items(None) {
        // the files were open
        Ok(got) => assert_eq!((got.items.len(), got.holes.len()), (2000, 0)),
        // asked for anew it tells the hole, as of a run in memory
        Err(e) => assert!(matches!(e, StoreError::NoLongerHeld { piece: 0 }), "{e:?}"),
    }
    for reader in [has_read, has_listed] {
        reader.refresh().expect("refreshed");
        let gone = gone(&reader, 9000);
        assert!(matches!(gone[..], [(0, to)] if to > 4000), "{gone:?}");
    }
}

/// A rule that wants nothing on the disk is refused in a file, with its own reason.
#[test]
fn a_rule_for_nothing_on_the_disk_is_refused_in_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let w = begin(&store);
    let rule = KeepRule { disk: KeepOnDisk::Nothing, ..window(None, Some(2 * MIB)) };
    let refused = store.set_keep_rule(None, (w.id(), rx_id()), rule);
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::NoKeepRule { why: NoKeepRule::NothingOnDisk, .. }))),
        "{refused:?}"
    );
}

/// A folder and a stream file of one track: neither is taken, and both stay.
#[test]
fn a_folder_beside_a_stream_file_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0, 3000);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let folder = folder(root.path(), run);
    let beside =
        eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&common::project_path(root.path())), run, rx_id());
    std::fs::copy(folder.join("00000000.wwt"), &beside).expect("a copy");
    let store = open(root.path());
    let (items, _) = read_lossy(&store);
    assert_eq!(items, 0, "neither is guessed");
    let refused = store.reopen(run, RunOptions::deterministic());
    assert!(
        matches!(refused.as_ref().map(drop), Err(StoreError::Refused(Refused::TwoPlaces { .. }))),
        "told why: {:?}",
        refused.err()
    );
    drop(store);
    assert!(beside.exists() && folder.exists());
    std::fs::remove_file(&beside).expect("removed");
    assert_eq!(gone(&open(root.path()), 3000), []);
}

/// How many items the timeline gives, and its holes.
fn read_lossy(store: &Store) -> (usize, usize) {
    let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
    let got = track.items(None).expect("items");
    (got.items.len(), got.holes.len())
}

/// A rule whose window is waited past by up to 16 MiB for a judge.
fn judged() -> KeepRule {
    KeepRule {
        wait_max: Bytes::new(16 * MIB),
        hung: OnHungJudge::DropAndTell,
        ..window_on_disk(None, Some(2 * MIB))
    }
}

/// A judge's mark is there after a restart. It counts as hung until one of its name begins, which reads on from the mark.
#[test]
fn a_judge_is_taken_up_after_a_restart() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(judged()));
    let mut judge = store.add_judge((run, rx_id()), "errors").expect("a judge");
    push(&mut w, 0, 6000);
    judge.passed(tick(4000)).expect("a mark");
    push(&mut w, 6000, 7000);
    let before = gone(&store, 7000);
    assert!(matches!(before[..], [(0, to)] if to <= 4000 && to > 2000), "{before:?}");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    drop(judge);

    let store = open(root.path());
    let mut w = again(&store, run);
    push(&mut w, 7000, 9000);
    assert_eq!(gone(&store, 9000), before, "it waits for the judge that is not back");
    let now = store.keep_now((run, rx_id())).expect("a track of its own");
    assert_eq!(
        (now.judges[0].name.as_str(), now.judges[0].mark, now.judges[0].is_lost),
        ("errors", Some(tick(4000)), true)
    );
    let mut judge = store.add_judge((run, rx_id()), "errors").expect("its place");
    assert_eq!(judge.mark(), Some(tick(4000)));
    judge.passed(tick(9000)).expect("a mark");
    push(&mut w, 9000, 9500);
    assert!(gone(&store, 9500)[0].1 > 5000, "what it passed goes");
    judge.finished();
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = open(root.path());
    let left = &store.run_state(run).expect("the run").keep.judges;
    assert!(left.is_empty(), "one that finished is not waited for: {left:?}");
}

/// A judge whose module is gone for good: a person is told its name, and the host lets it go, over a restart too.
#[test]
fn a_judge_that_never_comes_back_is_let_go_by_name() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(judged()));
    let judge = store.add_judge((run, rx_id()), "gone for good").expect("a judge");
    let refused = store.let_judge_go((run, rx_id()), "gone for good");
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::NoJudge { why: NoJudge::NameTaken, .. }))),
        "it is at work: {refused:?}"
    );
    push(&mut w, 0, 3000);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    drop(judge);

    let store = open(root.path());
    let mut w = again(&store, run);
    push(&mut w, 3000, 12_000);
    let notices = store.take_judge_notices();
    let [notice] = &notices[..] else {
        panic!("one notice: {notices:?}")
    };
    assert_eq!((notice.what, &notice.judges[..]), (JudgeNoticeWhat::HalfWaits, &["gone for good".to_owned()][..]));
    assert_eq!(gone(&store, 12_000), []);
    assert!(!store.let_judge_go((run, rx_id()), "another").expect("asked"), "there is none");
    assert!(store.let_judge_go((run, rx_id()), "gone for good").expect("let go"));
    push(&mut w, 12_000, 12_500);
    assert!(gone(&store, 12_500)[0].1 > 8000, "nothing waits any more");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = open(root.path());
    assert!(store.run_state(run).expect("the run").keep.judges.is_empty(), "nor after a restart");
}

/// A judge of a closed run that nothing writes is let go too.
#[test]
fn a_judge_of_a_closed_run_is_let_go() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let w = begin(&store);
    let run = w.id();
    drop(store.add_judge((run, rx_id()), "errors").expect("a judge"));
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = open(root.path());
    assert_eq!(store.run_state(run).expect("the run").keep.judges.len(), 1);
    assert!(store.let_judge_go((run, rx_id()), "errors").expect("let go"));
    store.close().expect("closed");
    assert!(open(root.path()).run_state(run).expect("the run").keep.judges.is_empty());
}

/// Files that can't be deleted are told and read as gone; they go once they can, also by the next open to write.
#[test]
fn a_delete_that_fails_is_told_and_tried_again() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    log.refuse_deletes(true);
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window_on_disk(None, Some(2 * MIB))));
    push(&mut w, 0, 9000);
    w.close(CloseAs::Closed).expect("no failed delete keeps a run from its close");
    let holes = gone(&store, 9000);
    assert!(matches!(holes[..], [(0, to)] if to > 4000), "{holes:?}");
    store.close().expect("closed");
    assert_eq!(files(root.path(), run)[0], 0, "the files are there");
    let store = open(root.path());
    assert_eq!(gone(&store, 9000), holes, "what an entry names is never read again");
    let w = again(&store, run);
    let undeleted = |store: &Store| store.keep_now((run, rx_id())).expect("a track of its own").undeleted;
    let left = undeleted(&store).expect("told");
    assert_eq!(left.pieces[0], 0, "{left:?}");
    log.refuse_deletes(false);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = open(root.path());
    let w = again(&store, run);
    assert!(files(root.path(), run)[0] > 0, "gone by now");
    assert_eq!(undeleted(&store), None);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(gone(&store, 9000), holes);
}

/// A run whose track has a window of `age` ns, in small chunks and files.
fn of_time(store: &Store, age: u64) -> W<StoreWriter> {
    let mut options = RunOptions { chunk_items: 16, ..RunOptions::deterministic() };
    options.cut.bytes = Bytes::new(8192);
    let mut w = W::new(store.begin_run(&common::run_record(7), options).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: false });
    let h = w
        .add_events_track_with(&rx, EventsOptions { window: None, chain: EventsChain::Pieces })
        .expect("track");
    w.events.insert(1, h);
    let run = w.id();
    store.set_current(run).expect("current");
    let mut rule = window_on_disk(None, None);
    rule.window.age = Some(Nanos::new(age));
    set(store, run, rx_id(), Some(rule));
    w
}

/// A window of time cuts by it: what is older goes, whatever its bytes.
#[test]
fn a_window_of_time_in_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = of_time(&store, 20_000);
    push(&mut w, 0, 8000);
    let holes = gone(&store, 8000);
    assert!(matches!(holes[..], [(0, to)] if to > 5000 && to <= 6000), "{holes:?}");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    assert_eq!(gone(&open(root.path()), 8000), holes);
}

/// A prune of a track that a rule let go of a part of: its folder goes, its holes stay told, and its tree reads on from the head.
#[test]
fn a_track_with_holes_is_pruned() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(4 * MIB))));
    push(&mut w, 0, 20_000);
    w.close(CloseAs::Closed).expect("close");
    let holes = store.dropped_by_rules(run, rx_id());
    let first = holes.last().expect("a hole").items.1;
    let tree = |store: &Store| {
        let r = store.read_run(run).expect("the run");
        let chain = r.chain_of(rx_id());
        let level = chain.event_tree_levels(rx_id()).expect("levels").first().expect("a level").0;
        let nodes = chain.event_tree(rx_id(), level, 0..20_000).expect("a tree");
        (r.pruned.contains(&rx_id()), format!("{nodes:?}"))
    };
    let (_, before) = tree(&store);
    store.prune_track(run, rx_id()).expect("pruned");
    assert!(!folder(root.path(), run).exists(), "its files went");
    store.close().expect("closed");
    let store = open(root.path());
    assert_eq!(tree(&store), (true, before), "the tree of what was there");
    assert_eq!(store.dropped_by_rules(run, rx_id()), holes);
    assert!(first > 12_000, "{first}");
}

/// A power failure after everything but the newest piece was let go of, and that piece's bytes lost: what comes next is numbered
/// behind what an entry names.
#[test]
fn numbers_go_on_behind_what_is_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = of_time(&store, 1000);
    let run = w.id();
    // each piece goes once the next is begun, which happens at item 1536
    set(&store, run, rx_id(), Some(window_on_disk(None, Some(1))));
    push(&mut w, 0, 1700);
    // stopped with the run open, the newest file's bytes lost
    drop(w);
    drop(store);
    let newest = *files(root.path(), run).last().expect("a file");
    let file = folder(root.path(), run).join(format!("{newest:08}.wwt"));
    std::fs::OpenOptions::new().write(true).open(file).expect("there").set_len(0).expect("cut");
    let store = open(root.path());
    let holes = store.dropped_by_rules(run, rx_id());
    assert_eq!(holes.first().map(|h| h.items.0), Some(0), "{holes:?}");
    let end = holes.last().expect("a hole").items.1;
    assert_eq!(end, 1536, "{holes:?}");
    assert_eq!(read(&store).0, [] as [u64; 0], "nothing else is there");
    let mut w = again(&store, run);
    push(&mut w, 3000, 3100);
    w.close(CloseAs::Closed).expect("close");
    let r = store.read_run(run).expect("the run");
    let read = r.chain_of(rx_id()).items(rx_id(), None).expect("items");
    assert_eq!(read.items.first().map(|i| (i.ordinal, i.start)), Some((end, tick(3000).0)));
    assert_eq!(read.items.len(), 100);
}
