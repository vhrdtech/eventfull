//! Late items a run logged before a cut, in any order of start (CORE-249): every reader shows each once, under its number,
//! whether the writer goes on or stops.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::RunId;
use eventfull_store::check::{Verdict, check};
use eventfull_store::{CloseAs, EventItem, Follow, ProjectFile, ReadMode, RunWriter, Store, StoreOptions};
use eventfull_time::Tick;

use crate::common::{self, W};
use crate::gather::{never, unread};
use crate::gather_logs::{LATENCY, begin_logged, items};
use crate::live::{cache, track_id};

/// A run being written whose items but the first are late: they go to its backfill run, in chunks of 16, each logged.
struct Late {
    root: tempfile::TempDir,
    project: ProjectFile,
    clock: Arc<AtomicU64>,
    w: W<RunWriter>,
}

impl Late {
    fn begin() -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let project = common::project_with(root.path(), never());
        let clock = Arc::new(AtomicU64::new(0));
        let w = begin_logged(&project, 3, &clock, 16);
        let mut late = Self { root, project, clock, w };
        late.push(&[1000]);
        late
    }

    fn push(&mut self, starts: &[i64]) {
        for &s in starts {
            self.w.push(1, Tick(s), Tick(s), 0, &s.to_le_bytes()).expect("an item");
            self.clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
            self.w.tick().expect("logged");
        }
    }

    fn path(&self) -> PathBuf {
        common::project_path(self.root.path())
    }

    /// The backfill run and its items by number, as the writer has them.
    fn written(&self) -> (RunId, Vec<EventItem>) {
        let snapshot = self.w.live().snapshot();
        let b = snapshot.backfill.as_ref().expect("late items");
        (b.run, by_number(b.tracks[&track_id()].items(None, &cache()).expect("items").items))
    }

    /// The items of the file as it is now, read anew, and after the recovery of a copy: those written.
    fn assert_whole(&self, why: &str) {
        self.project.flush().expect("flushed");
        let (run, want) = self.written();
        let stopped = unread(&self.path(), "stopped.wwt");
        assert_eq!(by_number(items(&stopped, run)), want, "{why}: a reader");
        ProjectFile::open(&stopped, never()).expect("recovered").close().expect("closed");
        assert_eq!(by_number(items(&stopped, run)), want, "{why}: recovered");
        let checked = check(&stopped, &StoreOptions::deterministic()).expect("checked");
        assert_eq!(checked.verdict(), Verdict::Whole, "{why}: {checked:?}");
        assert_eq!(checked.lost_items, [], "{why}");
    }
}

fn by_number(mut items: Vec<EventItem>) -> Vec<EventItem> {
    items.sort_by_key(|i| i.ordinal);
    items
}

/// A chunk of late items and five more, all of them earlier: the chunk holds none of the five.
fn one_chunk() -> Vec<i64> {
    (100..116).chain(0..5).collect()
}

/// `n` starts from `from` on, in no order, none twice.
fn mixed(from: i64, n: i64) -> Vec<i64> {
    (0..n).map(|i| from + i * 37 % 101).collect()
}

#[test]
fn late_items_logged_before_a_cut_outlast_a_kill() {
    for (starts, why) in [(one_chunk(), "one chunk"), (mixed(0, 40), "two chunks")] {
        let mut late = Late::begin();
        late.push(&starts);
        late.assert_whole(&format!("{why}, not cut"));
        late.project.cut().expect("cut");
        late.assert_whole(&format!("{why}, cut"));
        late.push(&mixed(200, 5));
        late.assert_whole(&format!("{why}, written on"));
        late.push(&mixed(300, 20));
        late.project.cut().expect("cut");
        late.assert_whole(&format!("{why}, cut twice"));
    }
}

#[test]
fn late_items_logged_before_a_cut_stay_when_the_run_goes_on() {
    let mut late = Late::begin();
    late.push(&one_chunk());
    late.project.cut().expect("cut");
    late.push(&mixed(200, 5));
    late.project.cut().expect("cut");
    let (run, want) = late.written();
    let path = late.path();
    late.w.close(CloseAs::Closed).expect("closed");
    late.project.close().expect("closed");
    assert_eq!(by_number(items(&path, run)), want);
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    assert_eq!(checked.lost_items, []);
}

/// Readers that follow the run: one that looks after every cut, and one that finds a piece begun and closed since it looked.
#[test]
fn a_follower_shows_the_late_items_logged_before_a_cut() {
    for looks in [1, 3] {
        let mut late = Late::begin();
        late.push(&[500, 400, 450]);
        late.project.flush().expect("flushed");
        let (run, _) = late.written();
        let mut reader = common::open_run(late.root.path(), run, ReadMode::Prefix).expect("the run opens");
        let store = Store::open_read(&late.path(), StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        for n in 1..=6 {
            late.push(&mixed(100 * n, 21));
            late.project.cut().expect("cut");
            if n % looks != 0 {
                continue;
            }
            let (_, want) = late.written();
            assert!(!reader.refresh().expect("refreshed").reopened);
            let mut got = reader.items(track_id(), None).expect("items").items;
            if let Some((first, open)) = reader.unsealed(track_id()) {
                open.items(first, None, &mut got);
            }
            assert_eq!(by_number(got), want, "a reader after cut {n}, looking every {looks}");
            store.refresh().expect("refreshed");
            let snapshot = store.snapshot().expect("a snapshot");
            let followed = snapshot.runs[&run].tracks[&track_id()].items(None, &cache()).expect("items").items;
            assert_eq!(by_number(followed), want, "a store after cut {n}, looking every {looks}");
        }
    }
}
