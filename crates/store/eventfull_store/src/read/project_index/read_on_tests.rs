//! An index read on by the blocks written since gives every reader what the index of the whole file gives.

use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick};
use proptest::prelude::*;

use super::tests::record;
use super::*;
use crate::{CloseAs, LiveLog, ProjectFile, ProjectOptions, RunOptions, RunWriter};

/// One thing a writer does to the project file.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Begin a run with two clocks, a map between them and tracks; with a live log or not
    Begin {
        logged: bool,
    },
    /// Items on the tracks of an open run
    Push {
        run: u8,
        items: u8,
    },
    /// The map between an open run's clocks measured again
    Remap {
        run: u8,
        by: u8,
    },
    /// A track more in an open run
    Track {
        run: u8,
    },
    Close {
        run: u8,
    },
    /// Entries: a put of the newest run over its first track
    Put,
    Cut,
    Gather,
    Reopen,
}

fn step() -> impl Strategy<Value = Step> {
    let n = any::<u8>;
    prop_oneof![
        3 => any::<bool>().prop_map(|logged| Step::Begin { logged }),
        6 => (n(), 1..60_u8).prop_map(|(run, items)| Step::Push { run, items }),
        2 => (n(), 1..9_u8).prop_map(|(run, by)| Step::Remap { run, by }),
        1 => n().prop_map(|run| Step::Track { run }),
        3 => n().prop_map(|run| Step::Close { run }),
        3 => Just(Step::Put),
        1 => Just(Step::Cut),
        1 => Just(Step::Gather),
        1 => Just(Step::Reopen),
    ]
}

/// A run being written.
struct Open {
    w: RunWriter,
    tracks: Vec<crate::EventsWriter>,
    clock: u32,
    tick: i64,
    now: Arc<AtomicU64>,
}

struct Writing {
    dir: tempfile::TempDir,
    project: Option<ProjectFile>,
    open: Vec<Open>,
    runs: Vec<RunId>,
    first_track: Option<TrackId>,
}

fn clock(key: u64) -> Clock {
    let rate = Rate::new(ww_tape::Magnitude::pow10(9));
    Clock::with_tick_resolution(ClockKey(key), ClockOrigin::Boot, rate, format!("c{key}")).expect("a clock")
}

fn map(by: i64) -> ClockMap {
    let segment = MapSegment::offset(Tick(0), Tick(by));
    ClockMap::new(ClockKey(7), ClockKey(8), vec![segment]).expect("a map")
}

impl Writing {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("scratch");
        let project = ProjectFile::create(&dir.path().join("p.wwt"), ProjectOptions::deterministic()).expect("created");
        Self {
            dir,
            project: Some(project),
            open: Vec::new(),
            runs: Vec::new(),
            first_track: None,
        }
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("p.wwt")
    }

    fn project(&self) -> &ProjectFile {
        self.project.as_ref().expect("open between steps")
    }

    fn at(&mut self, run: u8) -> Option<&mut Open> {
        let count = self.open.len().max(1);
        self.open.get_mut(usize::from(run) % count)
    }

    fn close(mut open: Open) {
        drop(open.tracks);
        open.w.close(CloseAs::Closed).expect("closed");
    }

    /// Do `step`, whose bytes are then in the file.
    fn step(&mut self, step: Step) {
        match step {
            Step::Begin { logged } => {
                let now = Arc::new(AtomicU64::new(0));
                let log = LiveLog {
                    latency: std::time::Duration::from_millis(1),
                    clock: crate::LiveClock::Manual(Arc::clone(&now)),
                };
                let options = RunOptions {
                    live_log: logged.then_some(log),
                    chunk_items: 9,
                    ..RunOptions::deterministic()
                };
                let mut run = record();
                run.producer.git_sha = format!("{}", self.runs.len());
                let mut w = RunWriter::begin_in(self.project(), &run, options).expect("run");
                let number = w.add_clock(&clock(7)).expect("defined");
                w.add_clock(&clock(8)).expect("defined");
                w.add_map(&map(1)).expect("mapped");
                self.runs.push(w.id());
                let mut open = Open { w, tracks: Vec::new(), clock: number, tick: 0, now };
                open.add_track();
                open.add_track();
                self.open.push(open);
            }
            Step::Push { run, items } => {
                let Some(open) = self.at(run) else { return };
                for n in 0..items {
                    open.tick += 1;
                    for t in &mut open.tracks {
                        t.push(Tick(open.tick), Tick(open.tick), 0, &[n; 20]).expect("an item");
                    }
                    if n % 5 == 0 {
                        open.now.fetch_add(2_000_000, Ordering::Release);
                        open.w.tick().expect("logged");
                    }
                }
            }
            Step::Remap { run, by } => {
                if let Some(open) = self.at(run) {
                    open.w.add_map(&map(i64::from(by))).expect("mapped");
                }
            }
            Step::Track { run } => {
                if let Some(open) = self.at(run) {
                    open.add_track();
                }
            }
            Step::Close { run } => {
                if !self.open.is_empty() {
                    let at = usize::from(run) % self.open.len();
                    Self::close(self.open.remove(at));
                }
            }
            Step::Put => {
                let first = *self
                    .first_track
                    .get_or_insert_with(|| crate::describe::track_def_id(&crate::describe::store_track(1, 1, "t0", "Entry")));
                if let Some(run) = self.runs.last() {
                    let put = eventfull_core::PutOwned {
                        run: *run,
                        tracks: vec![first],
                        range: None,
                        over: Vec::new(),
                        from: None,
                        withheld: false,
                    };
                    self.project().call(eventfull_core::CallOwned::Put(put)).expect("put");
                }
            }
            Step::Cut => self.project().cut().expect("cut"),
            Step::Gather => _ = self.project().gather(),
            Step::Reopen => {
                self.open.drain(..).for_each(Self::close);
                self.project.take().expect("open").close().expect("closed");
                self.project = Some(ProjectFile::open(&self.path(), ProjectOptions::deterministic()).expect("open again"));
            }
        }
        self.project().flush().expect("flush");
    }

    /// The open file, as an index is read of it.
    fn file(&self) -> Arc<PieceFile> {
        let files = PieceFiles::pinned(self.path(), crate::sources::default_open_files()).expect("pinned");
        files.open(0).expect("open")
    }
}

impl Open {
    fn add_track(&mut self) {
        let n = u32::try_from(self.tracks.len()).expect("few");
        let def = crate::describe::store_track(1 + n, self.clock, &format!("t{n}"), "Entry");
        self.tracks.push(self.w.add_events_track(&def).expect("added"));
    }
}

/// What a scan of a block doesn't say, and the list of a checkpoint does: no reader needs it of a block listed by a scan.
fn scanned(found: &mut PieceFound) {
    for e in &mut found.entries {
        (e.unit, e.unhashed, e.range) = (ww_tape::UnitHash::NONE, false, None);
    }
}

/// What `index` says to the readers of `runs` and to that of the entries.
fn says(index: &ProjectIndex, runs: &[RunId]) -> Vec<String> {
    let piece = |f: Option<PieceFound>| {
        f.map(|mut f| {
            scanned(&mut f);
            if index.is_tail {
                // the last copy of a definition is the one to check there, and the walk checked each it met
                f.check = Arc::default();
            }
            format!("{f:?}")
        })
    };
    let mut out = vec![format!("{} {:?} {:?} {}", index.len, index.damage, index.stretches, index.in_order)];
    out.extend(
        index
            .infos
            .iter()
            .map(|i| format!("{} {} {:?} {:?} {:?} {:?}", i.start, i.end, i.cut, i.tail, i.close, i.summary)),
    );
    out.extend(index.of_entries().2.into_iter().filter_map(piece));
    for run in runs {
        for owner in [run.to_tape(), crate::project::stream_tracks::owner_of(*run)] {
            out.extend(index.of(owner).2.into_iter().filter_map(piece));
            out.push(format!("{:?} {:?} {:?}", index.numbers_of(owner), index.clocks_of(owner), index.log_blocks(owner)));
        }
    }
    let mut d = Described::of(TrackOwner::Entries);
    index.describe(&mut d);
    out.push(format!("{d:?} {:?}", index.log_ends()));
    out.push(format!("{:?} {:?} {}", index.shared_blocks(), index.held_definitions(), index.definition_bytes()));
    out
}

/// Whether `on` says what `fresh` says, the first difference shown.
fn check_same(on: &ProjectIndex, fresh: &ProjectIndex, runs: &[RunId], after: &str) {
    assert_eq!(on.is_tail, fresh.is_tail, "{after}");
    for (n, (on, fresh)) in says(on, runs).into_iter().zip(says(fresh, runs)).enumerate() {
        assert!(on == fresh, "{after}, part {n}:\n{on}\n-- and read anew:\n{fresh}");
    }
}

/// How many of the indexes of a history were read on, and how many anew.
#[derive(Debug, Default)]
struct Count {
    on: usize,
    anew: usize,
}

fn check_history(steps: &[Step]) -> Count {
    let mut writing = Writing::new();
    writing.project().flush().expect("flush");
    let mut count = Count::default();
    let mut index = ProjectIndex::read_file(&writing.file()).expect("the index");
    for step in steps {
        writing.step(*step);
        let file = writing.file();
        let fresh = ProjectIndex::read_file(&file).expect("the index");
        if fresh.len == index.len {
            continue;
        }
        // one that a reader holds goes on as a copy, and the reader's stays as it is
        index = if let Some(on) = index.clone().read_on(&*file).expect("reads") {
            check_same(&on, &fresh, &writing.runs, &format!("{step:?}"));
            count.on += 1;
            on
        } else {
            count.anew += 1;
            fresh
        };
    }
    count
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn an_index_read_on_says_what_one_read_anew_says(steps in prop::collection::vec(step(), 1..40)) {
        check_history(&steps);
    }
}

/// Runs begun, written, closed and put one after the other leave one index that goes on, whatever lies before; a cut, a gather
/// and a reopening take one read of the whole file each.
#[test]
fn runs_one_after_the_other_are_read_on() {
    let round = [
        Step::Begin { logged: false },
        Step::Push { run: 0, items: 50 },
        Step::Remap { run: 0, by: 3 },
        Step::Close { run: 0 },
        Step::Put,
    ];
    let rounds: Vec<Step> = round.into_iter().cycle().take(round.len() * 6).collect();
    let alone = check_history(&rounds);
    // the empty file has no block to go on from, and not every step writes
    assert!(alone.anew <= 1 && alone.on >= 12, "rounds alone: {alone:?}");
    for between in [Step::Cut, Step::Reopen] {
        let steps: Vec<Step> = rounds.iter().copied().chain([between]).chain(rounds.iter().copied()).collect();
        let count = check_history(&steps);
        assert!(count.anew <= 3, "{between:?}: {count:?}");
    }
}

/// A byte changed or lacking in what was written since is never passed over: the index is then read anew, or says the same.
#[test]
fn damage_in_what_was_written_since_is_told() {
    let mut writing = Writing::new();
    for step in [Step::Begin { logged: true }, Step::Push { run: 0, items: 30 }, Step::Put] {
        writing.step(step);
    }
    let before = std::fs::read(writing.path()).expect("the file");
    for step in [
        Step::Push { run: 0, items: 40 },
        Step::Close { run: 0 },
        Step::Begin { logged: false },
        Step::Put,
    ] {
        writing.step(step);
    }
    let bytes = std::fs::read(writing.path()).expect("the file");
    let index = ProjectIndex::read(&before[..]).expect("the index");
    let on = |bytes: &[u8]| index.clone().read_on(bytes).expect("reads");
    assert!(on(&bytes).is_some(), "whole, it goes on");
    let more = before.len()..bytes.len();
    let (mut cut, mut changed) = (0, 0);
    for at in more.step_by(37) {
        let (short, _) = bytes.split_at(at);
        if let Some(on) = on(short) {
            check_same(&on, &ProjectIndex::read(short).expect("the index"), &writing.runs, &format!("cut at {at}"));
        } else {
            cut += 1;
        }
        let mut flipped = bytes.clone();
        *flipped.get_mut(at).expect("within the file") ^= 0x10;
        if let Some(on) = on(&flipped) {
            check_same(
                &on,
                &ProjectIndex::read(&flipped[..]).expect("the index"),
                &writing.runs,
                &format!("changed at {at}"),
            );
        } else {
            changed += 1;
        }
    }
    assert!(cut > 20 && changed > 20, "{cut} cut and {changed} changed are read anew");
}
