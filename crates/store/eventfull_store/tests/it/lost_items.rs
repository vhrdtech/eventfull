//! What a build with the faults of CORE-249 lost of a run's log is told by a check, for good and as it was, and nothing is
//! told of a sound file.
//!
//! The files of `fixtures/lost_items` were made with generated items by the build at commit c6a8ec923, its `LOG_ITEMS_MAX`
//! lowered to 64 so that a long log is a small file. Each holds a run that logged its items, in chunks of 16, and stopped
//! right after a cut; that build recovered it. In `long.wwt` the log held 100 items, more than the limit. In `late.wwt` five
//! items came late. Those `_written_on` were opened to write again by that build, three items added. In `left_written_on.wwt`
//! nothing was cut: the run of 40 items was closed by its entry alone, eight of them in its log, before that build wrote on.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::{RunId, TrackId};
use eventfull_store::check::{LostItems, LostItemsRule, LostWhy, check};
use eventfull_store::{CloseAs, ProjectFile, RunWriter, Store, StoreError, StoreOptions};
use eventfull_time::Tick;

use crate::common::{self, W};
use crate::gather::{always, never, unread};
use crate::gather_logs::{LATENCY, begin_logged, items};
use crate::live::track_id;

/// A copy of fixture `name` in `root`.
fn fixture(root: &Path, name: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lost_items").join(name);
    let to = root.join(name);
    std::fs::copy(from, &to).expect("copied");
    to
}

fn lost(path: &Path) -> Vec<LostItems> {
    check(path, &StoreOptions::deterministic()).expect("checked").lost_items
}

/// What a check tells, without the run.
type Told = (TrackId, u64, (i64, i64), LostWhy);

fn told(path: &Path) -> Vec<Told> {
    lost(path).into_iter().map(|l| (l.track, l.items, (l.first.0, l.last.0), l.why)).collect()
}

/// The five late items, whose numbers the last of the first chunk have, shown twice.
fn late() -> Vec<Told> {
    vec![(track_id(), 5, (0, 4), LostWhy::NumbersReused { numbers: 16..21, twice: 5 })]
}

/// The last four of a long log, whose numbers later items have.
fn long() -> Vec<Told> {
    vec![(track_id(), 4, (96, 99), LostWhy::NumbersReused { numbers: 96..100, twice: 0 })]
}

/// The eight a run closed by its entry alone had in its log, whose numbers the items written on have.
fn left() -> Vec<Told> {
    vec![(track_id(), 8, (32, 39), LostWhy::NumbersReused { numbers: 32..40, twice: 0 })]
}

#[test]
fn a_check_tells_the_items_an_older_build_lost() {
    let root = tempfile::tempdir().expect("scratch");
    for (name, want) in [
        ("long.wwt", vec![]),
        ("long_written_on.wwt", long()),
        ("late.wwt", late()),
        ("late_written_on.wwt", late()),
        ("left_written_on.wwt", left()),
    ] {
        assert_eq!(told(&fixture(root.path(), name)), want, "{name}");
    }
}

/// The items of a long log whose numbers nobody took are shown again.
#[test]
fn items_in_the_log_alone_are_shown_again_after_an_older_recovery() {
    let root = tempfile::tempdir().expect("scratch");
    let path = fixture(root.path(), "long.wwt");
    let project = ProjectFile::open(&unread(&path, "runs.wwt"), never()).expect("opened");
    let run = *project.state().runs.keys().next().expect("the run");
    let starts: Vec<i64> = items(&path, run).iter().map(|i| i.start).collect();
    assert_eq!(starts, (0..100).collect::<Vec<_>>());
}

/// The records of lost items stay in the file, whatever is done to it but a removal of the run or of its pieces.
#[test]
fn a_gather_and_a_cut_leave_lost_items_told() {
    let root = tempfile::tempdir().expect("scratch");
    for (name, want) in [
        ("long_written_on.wwt", long()),
        ("late.wwt", late()),
        ("late_written_on.wwt", late()),
        ("left_written_on.wwt", left()),
    ] {
        let path = fixture(root.path(), name);
        for n in 1..=2 {
            ProjectFile::gather_at(&path, always()).expect("gathered");
            assert_eq!(told(&path), want, "{name}, gather {n}");
        }
        let project = ProjectFile::open(&path, never()).expect("opened");
        project.cut().expect("cut");
        project.close().expect("closed");
        assert_eq!(told(&path), want, "{name}, cut");
    }
}

#[test]
fn a_compact_refuses_to_drop_the_only_copy_of_lost_items_unless_told() {
    let root = tempfile::tempdir().expect("scratch");
    let path = fixture(root.path(), "late.wwt");
    let run = lost(&path)[0].run;
    let options = |lost_items| StoreOptions { project: never(), lost_items, ..StoreOptions::deterministic() };

    let store = Store::open(&path, options(LostItemsRule::Refuse)).expect("a store");
    store.compact().expect("no run to remove");
    store.delete_run(run).expect("deleted");
    let error = store.compact().expect_err("refused");
    let text = error.to_string();
    let StoreError::State(refused) = error else { panic!("{text}") };
    assert_eq!((refused.lost_items.len(), refused.lost_items[0].run, refused.lost_items[0].items), (1, run, 5));
    for part in ["5 items, ticks 0 to 4", "16 to 20, 5 of them held twice", "LostItemsRule::Drop"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    store.close().expect("closed");
    assert_eq!(told(&path), late(), "nothing removed");

    let store = Store::open(&path, options(LostItemsRule::Drop)).expect("a store");
    assert_eq!(store.compact().expect("compacted").runs, [run]);
    store.close().expect("closed");
    assert_eq!(told(&path), []);
}

/// Items of one start and one payload are as many as were pushed: none is taken for a copy, none for a lost one.
#[test]
fn equal_items_at_one_start_are_no_loss() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(&project, 3, &clock, 16);
    let run = w.id();
    for n in 0..60 {
        push(&mut w, &clock, n / 20);
        if n % 25 == 24 {
            project.cut().expect("cut");
        }
    }
    project.flush().expect("flushed");
    let stopped = unread(&common::project_path(root.path()), "stopped.wwt");
    for _ in 0..2 {
        ProjectFile::open(&stopped, always()).expect("recovered").close().expect("closed");
        assert_eq!((told(&stopped), items(&stopped, run).len()), (vec![], 60));
    }
}

/// A run opened again logs from the number after its last item, also one that stopped with items in its log.
#[test]
fn a_run_opened_again_is_no_loss() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(&project, 3, &clock, 16);
    let run: RunId = w.id();
    (0..20).for_each(|n| push(&mut w, &clock, n));
    project.cut().expect("cut");
    project.flush().expect("flushed");
    let stopped = unread(&common::project_path(root.path()), "stopped.wwt");
    for from in [20, 40, 60] {
        let project = ProjectFile::open(&stopped, never()).expect("opened");
        let options = crate::gather_logs::logged_options(&clock, (16, 0));
        let mut r = RunWriter::reopen_in(&project, run, options).expect("opened again");
        let number = r.track_number(track_id()).expect("the track");
        let mut events = r.events(number).expect("its writer");
        for t in from..from + 20 {
            events.push(Tick(t), Tick(t), 0, &[1]).expect("an item");
            if t == from + 7 {
                project.cut().expect("cut");
            }
        }
        drop(events);
        r.close(CloseAs::Closed).expect("closed");
        project.close().expect("closed");
        assert_eq!(told(&stopped), [], "from {from}");
    }
    assert_eq!(items(&stopped, run).len(), 80);
}

fn push(w: &mut W<RunWriter>, clock: &AtomicU64, start: i64) {
    w.push(1, Tick(start), Tick(start), 0, &[1]).expect("an item");
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("logged");
}
