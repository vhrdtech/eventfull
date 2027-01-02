//! A keep rule at work on a track in pieces of its own, in memory or in files (CORE-277), as data: items in time and late ones,
//! rules set and turned off, stretches kept and let go, judges that pass, hang and come back, undo and redo, a run closed
//! and taken up again, bytes written out, a move to a file and a restart ([WindowOp]), checked by [check_windows].
//!
//! What it holds whatever the operations:
//! - each item pushed is read as pushed, or an entry of what a rule let go of names it: never neither, never both;
//! - no item goes that no rule covers, that a kept stretch holds, or that is among the newest of the window;
//! - no item goes that a judge has not passed, but for the reason that more waits than may, and a run stops only then;
//! - what a stretch holds goes only for the reason the rule names, and not while all of it is less than it may hold;
//! - the bytes held stay under what [KeepRule] states, past what was there before a rule;
//! - from the move to a file on nothing goes, and the file closed and opened again reads the same.

#![expect(clippy::indexing_slicing, reason = "an item's place in lists this check made itself")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use eventfull_core::{
    Actor, ActorId, CallOwned, FactRef, HoldKept, KeepOnDisk, KeepRule, KeepWindow, NamedByOwned, OnHungJudge, OnKeptFull, Refusal, RunId,
    SetKeepRule, TrackId,
};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, EventsWriter, HeldPastRule, HoleWhy, Judge, KeepAsk, KeepHoleWhy, KeptBy, MemoryBound, Refused,
    Store, StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes as ByteCount;

use crate::drive::{Backing, host, record, track_def};
use crate::lanes::LaneAsker;

/// Most items one [WindowOp::Push] pushes.
pub const WINDOW_PUSH_MAX: u8 = 128;

const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
const MIB: u64 = 1 << 20;
/// Ticks from one item to the next.
const APART: i64 = 10;

/// One operation on a track with a keep rule. One that doesn't apply is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOp {
    /// Push 1 to [WINDOW_PUSH_MAX] items of 4 KiB.
    Push {
        count: u8,
    },
    /// Push `count` late items, the first `back` items before the newest.
    Late {
        count: u8,
        back: u8,
    },
    /// Set a rule of a window of 1 to 3 MiB, whose stretches hold as much as `kept` says and where as much as `wait` says
    /// waits for a judge; 0 turns the rule off. With 4 more the window lies on the disk, of a run in a file, and in memory else.
    Rule {
        mib: u8,
        kept: KeptMax,
        wait: WaitMax,
    },
    /// Keep the ticks of `count` items, `back` before the newest.
    Keep {
        back: u8,
        count: u8,
    },
    /// Judge `who` of [JUDGES] begins, or begins again after its handle was dropped.
    Judge {
        who: u8,
    },
    /// Judge `who` passes all up to the item `back` before the newest.
    Pass {
        who: u8,
        back: u8,
    },
    /// The handle of judge `who` is dropped without a word.
    Lose {
        who: u8,
    },
    /// Judge `who` finishes.
    Finish {
        who: u8,
    },
    /// Let the newest stretch held go.
    LetGo,
    Undo,
    Redo,
    /// Close the run and take it up again.
    Reopen,
    /// Write the bytes of a file, and read them.
    Bytes,
    /// Move to a file, once; a store of a file is closed and opened again, its run taken up.
    Spill,
    Read,
}

/// What the stretches kept of a track may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptMax {
    /// 0 to 3 MiB; past that more than a check pushes.
    pub mib: u8,
    /// What goes once it is full.
    pub full: OnKeptFull,
}

impl KeptMax {
    /// All that is kept stays.
    pub const ALL: Self = Self { mib: u8::MAX, full: OnKeptFull::KeepFirst };

    fn bytes(self) -> u64 {
        if self.mib > 3 { 1 << 30 } else { u64::from(self.mib) * MIB + 1 }
    }
}

/// What of a track may wait for its judges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitMax {
    /// 0 to 3 MiB.
    pub mib: u8,
    /// What comes of it once it is full.
    pub hung: OnHungJudge,
}

impl WaitMax {
    /// Nothing waits.
    pub const NONE: Self = Self { mib: 0, hung: OnHungJudge::DropAndTell };

    fn bytes(self) -> u64 {
        u64::from(self.mib % 4) * MIB + 1
    }
}

/// Judges a check has at most.
pub const JUDGES: u8 = 2;

/// A store that differs from what the operations say.
#[derive(Debug)]
pub enum WindowMismatch {
    Scratch(std::io::Error),
    /// A call refused.
    Refused {
        op: Option<WindowOp>,
        error: Box<StoreError>,
    },
    Differs {
        op: Option<WindowOp>,
        why: String,
    },
}

/// What a check saw: that its operations reached what it checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowsSeen {
    pub dropped: u64,
    pub late_dropped: u64,
    /// The most holes the track had at once
    pub holes: usize,
    /// Items that stretches held and that went at what those may hold
    pub kept_dropped: u64,
    /// Items that went before every judge had passed them
    pub unjudged: u64,
    /// How often the run stopped as a judge was behind
    pub stopped: u64,
    pub moved: bool,
}

/// The items of one run: the track's own, or its late ones.
#[derive(Debug, Default)]
struct Items {
    /// The start of each, by its number
    starts: Vec<i64>,
    /// Of each, by its number, whether a rule was in force as it came
    covered: Vec<bool>,
    /// The numbers that went
    gone: BTreeSet<u64>,
    /// Those that went at what stretches may hold
    gone_kept: BTreeSet<u64>,
    /// How many went before every judge had passed them
    gone_unjudged: u64,
    /// The items pushed that the last read lacked
    missing: BTreeSet<usize>,
}

/// A judge as the operations have it.
#[derive(Debug, Default)]
struct JudgeNow {
    handle: Option<Judge>,
    /// Up to where it passed, once it began, until it finishes
    mark: Option<i64>,
}

impl JudgeNow {
    /// Judge `who` of the track `at` begins, or takes its place again with the mark it had; moved to a file it has none.
    fn begin(&mut self, store: &Store, at: (RunId, TrackId), who: u8, moved: bool) -> Result<(), StoreError> {
        if self.handle.is_some() {
            return Ok(());
        }
        let handle = store.add_judge(at, &format!("judge {who}"))?;
        let had = self.mark.filter(|m| *m > i64::MIN).map(Tick);
        assert!(moved || handle.mark() == had, "its mark is {:?}, it had {had:?}", handle.mark());
        self.mark = Some(self.mark.unwrap_or(i64::MIN));
        self.handle = Some(handle);
        Ok(())
    }

    /// It passes all before tick `at`, while it has a handle.
    fn pass(&mut self, at: i64) -> Result<(), StoreError> {
        if let Some(handle) = &mut self.handle {
            handle.passed(Tick(at))?;
            self.mark = self.mark.max(Some(at));
        }
        Ok(())
    }

    /// It finishes, while it has a handle.
    fn finish(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.finished();
            self.mark = None;
        }
    }
}

struct Check {
    dir: tempfile::TempDir,
    backing: Backing,
    /// None while the store is opened again
    open: Option<Store>,
    asker: LaneAsker,
    run: RunId,
    track: TrackId,
    writer: Option<(StoreWriter, EventsWriter)>,
    main: Items,
    late: Items,
    late_run: Option<RunId>,
    /// The stretches held at the last read
    held_before: BTreeMap<FactRef, TickSpan>,
    /// How often a rule was set or turned off: a piece may hold items of before and after
    rules: u64,
    /// Whether a stretch was let go: it stays one more window
    let_go: bool,
    holes: usize,
    judges: [JudgeNow; JUDGES as usize],
    /// The most that any rule let wait for them
    wait_max: u64,
    /// Whether a rule said to stop the run for a judge
    may_stop: bool,
    /// The run refused an item for one
    is_stopped: bool,
    stopped: u64,
    moved: bool,
}

/// The project in the scratch folder.
const PROJECT: &str = "p.wwt";

/// Bytes of an item's payload.
const ITEM_BYTES: u64 = 4096;

fn payload(is_late: bool, n: usize) -> Vec<u8> {
    crate::unsaved::payload(usize::from(is_late), 0, n, u16::try_from(ITEM_BYTES).expect("small"))
}

/// Apply `ops` to a store with one track, of memory and of a file, checking after each; then once more in the file opened again.
/// What either saw, memory first.
pub fn check_windows(ops: &[WindowOp]) -> Result<[WindowsSeen; 2], WindowMismatch> {
    Ok([check_in(Backing::Memory, ops)?, check_in(Backing::File, ops)?])
}

fn check_in(backing: Backing, ops: &[WindowOp]) -> Result<WindowsSeen, WindowMismatch> {
    let refused = |op, error| WindowMismatch::Refused { op, error: Box::new(error) };
    let differs = |op, why| WindowMismatch::Differs { op, why };
    let mut c = Check::new(crate::drive::scratch().map_err(WindowMismatch::Scratch)?, backing).map_err(|e| refused(None, e))?;
    for op in ops {
        c.apply(*op).map_err(|e| refused(Some(*op), e))?;
        c.look().and_then(|()| c.kept_fits(*op)).map_err(|why| differs(Some(*op), why))?;
        if matches!(op, WindowOp::Read | WindowOp::Keep { .. } | WindowOp::LetGo | WindowOp::Spill | WindowOp::Reopen) {
            c.read_own().map_err(|why| differs(Some(*op), why))?;
        }
    }
    c.read_own().map_err(|why| differs(None, why))?;
    let seen = WindowsSeen {
        dropped: c.main.gone.len() as u64,
        late_dropped: c.late.gone.len() as u64,
        holes: c.holes,
        unjudged: c.main.gone_unjudged + c.late.gone_unjudged,
        stopped: c.stopped,
        kept_dropped: (c.main.gone_kept.len() + c.late.gone_kept.len()) as u64,
        moved: c.moved,
    };
    if c.writer.is_some() {
        c.close_run().map_err(|e| refused(None, e))?;
        c.look().map_err(|why| differs(None, why))?;
        c.read_own().map_err(|why| differs(None, why))?;
    }
    if c.moved || backing == Backing::File {
        let path = c.path();
        c.open.take().expect("open").close().map_err(|e| refused(None, e))?;
        let again = Store::open(&path, StoreOptions::deterministic()).map_err(|e| refused(None, e))?;
        c.read(&again, true).map_err(|why| differs(None, format!("in the file: {why}")))?;
    }
    Ok(seen)
}

impl Check {
    fn new(dir: tempfile::TempDir, backing: Backing) -> Result<Self, StoreError> {
        let store = match backing {
            Backing::Memory => Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 30))?,
            Backing::File => Store::open(&dir.path().join(PROJECT), StoreOptions::deterministic())?,
        };
        let mut w = store.begin_run(&record(0), options())?;
        let clock = w.add_clock(&host())?;
        let def = track_def(0, 0, (w.next_track_number()?, clock), false);
        let h = w.add_events_track_with(&def, EventsOptions { window: None, chain: EventsChain::Pieces })?;
        store.set_current(w.id())?;
        Ok(Self {
            dir,
            backing,
            asker: LaneAsker::new(&store, 20_000),
            open: Some(store),
            run: w.id(),
            track: eventfull_store::describe::track_def_id(&def),
            writer: Some((w, h)),
            main: Items::default(),
            late: Items::default(),
            late_run: None,
            held_before: BTreeMap::new(),
            rules: 0,
            let_go: false,
            holes: 0,
            judges: Default::default(),
            wait_max: 0,
            may_stop: false,
            is_stopped: false,
            stopped: 0,
            moved: false,
        })
    }

    fn store(&self) -> &Store {
        self.open.as_ref().expect("open between the operations")
    }

    /// Where its project lies, or moves to.
    fn path(&self) -> PathBuf {
        self.dir.path().join(PROJECT)
    }

    /// Take the run up again, closed before.
    fn reopen_run(&mut self) -> Result<(), StoreError> {
        let w = self.store().reopen(self.run, options())?;
        let h = w.track_number(self.track).and_then(|n| w.events(n)).expect("its track");
        self.writer = Some((w, h));
        Ok(())
    }

    /// Close the store and open it again: each judge's handle is gone, its mark is not.
    fn restart(&mut self) -> Result<(), StoreError> {
        self.close_run()?;
        self.judges.iter_mut().for_each(|j| j.handle = None);
        self.open.take().expect("open").close()?;
        let store = Store::open(&self.path(), StoreOptions::deterministic())?;
        self.asker = LaneAsker::new(&store, 20_000);
        self.open = Some(store);
        self.reopen_run()
    }

    /// Open a copy of the project as its files are now, and read it.
    fn read_copy(&self) -> Result<(), StoreError> {
        let copy = crate::drive::scratch().expect("a scratch folder");
        crate::banks::copy(self.dir.path(), copy.path()).expect("the files are copied");
        let store = Store::open(&copy.path().join(PROJECT), StoreOptions::deterministic())?;
        // the open items are not in it
        if let Err(why) = self.read(&store, false) {
            panic!("the files copied: {why}");
        }
        Ok(())
    }

    /// Push an item; not once the run stopped for a judge.
    fn push(&mut self, is_late: bool, at: i64) -> Result<(), StoreError> {
        let covered = self.rule().is_some();
        let items = if is_late { &mut self.late } else { &mut self.main };
        let n = items.starts.len();
        items.starts.push(at);
        items.covered.push(covered);
        let (_, h) = self.writer.as_mut().expect("a run being written");
        let pushed = h.push(Tick(at), Tick(at), 0, &payload(is_late, n));
        if !matches!(pushed, Err(StoreError::Refused(Refused::StoppedForJudge { .. }))) || !self.may_stop {
            return pushed;
        }
        items.starts.pop();
        items.covered.pop();
        self.stopped += u64::from(!self.is_stopped);
        self.is_stopped = true;
        Ok(())
    }

    /// Close the run; it ends aborted where it stopped for a judge.
    fn close_run(&mut self) -> Result<(), StoreError> {
        let (mut w, h) = self.writer.take().expect("a run being written");
        drop(h);
        w.close(CloseAs::Closed)?;
        let aborted = self.store().run_state(self.run).is_some_and(|s| s.ended_aborted());
        // the last chunk, sealed by the close, may stop it too
        assert!(
            aborted == self.is_stopped || (aborted && self.may_stop),
            "aborted {aborted}, stopped {}",
            self.is_stopped
        );
        self.is_stopped = false;
        Ok(())
    }

    /// The rule in force.
    fn rule(&self) -> Option<KeepRule> {
        self.store().run_state(self.run)?.keep.rule(self.track).map(|r| r.rule.clone())
    }

    /// The start of the item `back` before the newest.
    fn start_back(&self, back: u8) -> Option<i64> {
        let n = self.main.starts.len().checked_sub(1 + usize::from(back))?;
        self.main.starts.get(n).copied()
    }

    fn apply(&mut self, op: WindowOp) -> Result<(), StoreError> {
        match op {
            WindowOp::Push { count } => {
                for _ in 0..=count % WINDOW_PUSH_MAX {
                    let n = i64::try_from(self.main.starts.len()).expect("few items");
                    self.push(false, n * APART)?;
                }
            }
            WindowOp::Late { count, back } => {
                // the run's own open items wait for no late one
                for i in 0..=count % WINDOW_PUSH_MAX {
                    if let Some(at) = self.start_back(back.max(8).wrapping_mul(i | 1).max(8)) {
                        self.push(true, at + 3)?;
                    }
                }
            }
            WindowOp::Rule { mib, kept, wait } => {
                let window = KeepWindow { age: None, bytes: Some(ByteCount::new(u64::from(mib % 4) * MIB)) };
                let rule = || KeepRule {
                    disk: if mib & 4 == 0 {
                        KeepOnDisk::KeptWhileRecording
                    } else {
                        KeepOnDisk::Window
                    },
                    full: kept.full,
                    hung: wait.hung,
                    ..KeepRule::new(window, ByteCount::new(wait.bytes()), ByteCount::new(kept.bytes()))
                };
                let rule = (mib % 4 > 0).then(rule);
                self.wait_max = self.wait_max.max(wait.bytes());
                self.may_stop |= rule.as_ref().is_some_and(|r| r.hung == OnHungJudge::StopRecording);
                self.rules += 1;
                self.store()
                    .call_as(PERSON, CallOwned::SetKeepRule(SetKeepRule { run: self.run, track: self.track, rule }))?;
            }
            WindowOp::Keep { back, count } => {
                if let Some(from) = self.start_back(back) {
                    let end = from + APART * i64::from(count % 32 + 1);
                    let span = TickSpan::new(Tick(from), Tick(end)).expect("in order");
                    let ask = KeepAsk { span, by: NamedByOwned::Hand, item: None, why: None };
                    let kept = self.store().keep(Some(PERSON), (self.run, self.track), ask)?;
                    let is_gone = |t: i64| kept.gone.iter().any(|h| h.span.contains(Tick(t)));
                    let asked = self.main.starts.iter().filter(|t| span.contains(Tick(**t)));
                    assert!(kept.entry.is_some() || asked.clone().all(|t| is_gone(*t)), "nothing of {span:?} is there: {kept:?}");
                }
            }
            WindowOp::Judge { who } => {
                let who = who % JUDGES;
                let (store, run, track, moved) = (self.open.as_ref().expect("open"), self.run, self.track, self.moved);
                self.judges[usize::from(who)].begin(store, (run, track), who, moved)?;
            }
            WindowOp::Pass { who, back } => {
                if let Some(at) = self.start_back(back) {
                    self.judges[usize::from(who % JUDGES)].pass(at)?;
                }
            }
            WindowOp::Lose { who } => self.judges[usize::from(who % JUDGES)].handle = None,
            WindowOp::Finish { who } => self.judges[usize::from(who % JUDGES)].finish(),
            WindowOp::LetGo => {
                if let Some(of) = self.held().last().map(|(at, _)| *at) {
                    self.let_go = true;
                    self.store().call_as(PERSON, CallOwned::HoldKept(HoldKept { of, held: false }))?;
                }
            }
            WindowOp::Undo | WindowOp::Redo => {
                // of a rule, or of a stretch
                self.rules += 1;
                self.let_go = true;
                let made = if op == WindowOp::Undo {
                    self.store().undo_as(PERSON)
                } else {
                    self.store().redo_as(PERSON)
                };
                done(made.map(|_| ()))?;
            }
            WindowOp::Reopen => {
                self.close_run()?;
                self.reopen_run()?;
            }
            WindowOp::Bytes if self.backing == Backing::File => self.read_copy()?,
            WindowOp::Bytes => {
                let mut bytes = Vec::new();
                if !self.moved {
                    self.store().write_file_bytes(&mut bytes)?;
                    let path = self.dir.path().join("bytes.wwt");
                    std::fs::write(&path, bytes).expect("the scratch folder takes a file");
                    let copy = Store::open(&path, StoreOptions::deterministic())?;
                    // the open items are not in it
                    if let Err(why) = self.read(&copy, false) {
                        panic!("the bytes written: {why}");
                    }
                }
            }
            WindowOp::Spill if self.backing == Backing::File => self.restart()?,
            WindowOp::Spill => {
                if !self.moved {
                    self.store().spill(&self.path())?;
                    self.moved = true;
                }
            }
            WindowOp::Read => {}
        }
        Ok(())
    }

    /// The stretches held, oldest first.
    fn held(&self) -> Vec<(FactRef, TickSpan)> {
        let Some(state) = self.store().run_state(self.run) else {
            return Vec::new();
        };
        let held = state.keep.kept.iter().filter(|(_, k)| k.held);
        held.flat_map(|(at, k)| k.spans.iter().map(|s| (*at, s.span))).collect()
    }

    /// Look at what went since the last look, and whether it might.
    fn look(&mut self) -> Result<(), String> {
        if self.late_run.is_none() && !self.late.starts.is_empty() {
            let has = |r: &RunId| *r != self.run && self.store().run_state(*r).is_some_and(|s| s.tracks.contains(&self.track));
            self.late_run = self.store().project().state().runs.keys().copied().find(has);
        }
        let Some(rule) = self.rule() else {
            return self.nothing_goes();
        };
        let window = rule.window.bytes.map_or(0, ByteCount::get);
        let kept_max = rule.kept_max.get();
        // what came before a rule stays, with the rest of the pieces it is in
        let extra = self.rules * (MIB + MIB / 4) + if self.let_go { window } else { 0 };
        let (store, track, moved) = (self.open.as_ref().expect("open"), self.track, self.moved);
        // the judge furthest behind; none holds nothing
        let mark = self.judges.iter().filter_map(|j| j.mark).min();
        let wait_max = mark.map_or(0, |_| self.wait_max);
        for (is_late, run, items) in [(false, Some(self.run), &mut self.main), (true, self.late_run, &mut self.late)] {
            let Some(run) = run else { continue };
            let holes = gone_of(store, (run, track))?;
            self.holes = self.holes.max(holes.len());
            let pushed = items.starts.len() as u64;
            for (range, why) in holes {
                let is_kept = matches!(why, KeepHoleWhy::KeptFull(_) | KeepHoleWhy::LetGo(_));
                for n in range.filter(|n| !items.gone.contains(n)).collect::<Vec<_>>() {
                    if n >= pushed {
                        return Err(format!("item {n} went of {pushed}"));
                    }
                    if moved {
                        return Err("items went from a file".into());
                    }
                    if !items.covered[at(n)] {
                        return Err(format!("item {n} went, from before any rule"));
                    }
                    // definitions of the pieces held take a part of the window
                    let newer = (pushed - n) * ITEM_BYTES;
                    if newer < window / 2 {
                        return Err(format!("item {n} went, {newer} bytes back in a window of {window}"));
                    }
                    // late items are numbered by their chunks: where one started is not known here
                    let passed = mark.is_none_or(|m| is_late || m > items.starts[at(n)]);
                    if why == KeepHoleWhy::PastWindow(rule.window) && !passed {
                        return Err(format!("item {n} went, a judge being at {mark:?}"));
                    }
                    if matches!(why, KeepHoleWhy::Unjudged(_)) {
                        let drops = rule.hung == OnHungJudge::DropAndTell && why == KeepHoleWhy::Unjudged(rule.wait_max);
                        if mark.is_none() || !drops || pushed * ITEM_BYTES < u64::midpoint(window, rule.wait_max.get()) {
                            return Err(format!("item {n} went for {why:?}, a judge being at {mark:?}, at {pushed} items"));
                        }
                        items.gone_unjudged += 1;
                    }
                    if is_kept {
                        let expected = match rule.full {
                            OnKeptFull::KeepFirst => KeepHoleWhy::KeptFull(rule.kept_max),
                            _ => KeepHoleWhy::LetGo(rule.kept_max),
                        };
                        if why != expected || pushed * ITEM_BYTES < kept_max / 2 {
                            return Err(format!("item {n} went for {why:?} of {kept_max} bytes at {pushed} items"));
                        }
                        items.gone_kept.insert(n);
                    }
                    items.gone.insert(n);
                }
            }
            let uncovered = (0..pushed).filter(|n| !items.covered[at(*n)] && !items.gone.contains(n)).count() as u64;
            let left = (pushed - items.gone.len() as u64) * ITEM_BYTES;
            // a batch is one piece at these windows; an open chunk is less than a piece
            let bound = window + 4 * (MIB + MIB / 4) + extra + uncovered * ITEM_BYTES + kept_max + wait_max;
            if !moved && left > bound {
                return Err(format!("{left} bytes held of a window of {window} and {kept_max} kept, {bound} at most"));
            }
        }
        Ok(())
    }

    /// Once `op` pushed items into a run, its stretches hold no more than the rule says: a new rule or stretch waits for a chunk.
    fn kept_fits(&self, op: WindowOp) -> Result<(), String> {
        let pushed = match op {
            WindowOp::Push { .. } => Some(self.run),
            WindowOp::Late { .. } => self.late_run,
            _ => None,
        };
        // pieces to go wait for a batch: a quarter of the window, or one piece
        let batch = MIB + MIB / 4;
        let over = |h: &HeldPastRule| Some(h.run) == pushed && matches!(h.by, KeptBy::Stretch(_)) && h.bytes > h.kept_max + batch;
        match self.store().held_past_rule().into_iter().find(over) {
            Some(held) => Err(format!("stretches hold more than they may, and a batch: {held:?}")),
            None => Ok(()),
        }
    }

    /// Without a rule in force nothing goes.
    fn nothing_goes(&self) -> Result<(), String> {
        for (run, items) in [(Some(self.run), &self.main), (self.late_run, &self.late)] {
            let Some(run) = run else { continue };
            let gone: u64 = gone_of(self.store(), (run, self.track))?.into_iter().map(|(r, _)| r.end - r.start).sum();
            if gone != items.gone.len() as u64 {
                return Err(format!("{gone} items went, {} while a rule was in force", items.gone.len()));
            }
        }
        Ok(())
    }

    /// [Self::read] of its own store: nothing went meanwhile that a stretch held then and now.
    fn read_own(&mut self) -> Result<(), String> {
        let missing = self.read(self.store(), true)?;
        let held: BTreeMap<FactRef, TickSpan> = self.held().into_iter().collect();
        for (is_late, (items, missing)) in [false, true].into_iter().zip([&mut self.main, &mut self.late].into_iter().zip(missing)) {
            for n in missing.difference(&items.missing) {
                let t = items.starts[*n];
                let by = self.held_before.iter().find(|(at, s)| held.contains_key(at) && s.start().0 <= t && t < s.end().0);
                // late items are numbered by their chunks: which of them a hole names is not known here
                let at_most = items.gone_kept.contains(&(*n as u64)) || (is_late && !items.gone_kept.is_empty());
                if let Some((by, _)) = by.filter(|_| !at_most) {
                    return Err(format!("the item at {t} went, held by {by:?}"));
                }
            }
            items.missing = missing;
        }
        self.held_before = held;
        let store = self.open.as_ref().expect("open between the operations");
        self.asker.check(store, &[])
    }

    /// Read `store`: every item that did not go once, as pushed, and no other; all of them, or those that are sealed.
    fn read(&self, store: &Store, all: bool) -> Result<[BTreeSet<usize>; 2], String> {
        let said = |e: StoreError| format!("{e:?}");
        if self.main.starts.is_empty() {
            return Ok(Default::default());
        }
        let track = store.timeline().map_err(said)?;
        let track = track.track(self.track).map_err(said)?;
        let got = track.items(None).map_err(said)?;
        let mut left: [BTreeSet<usize>; 2] = [&self.main, &self.late].map(|items| (0..items.starts.len()).collect());
        for i in &got.items {
            let head = |r: std::ops::Range<usize>| i.payload.get(r).ok_or("an item cut short");
            let n = u32::from_le_bytes(head(0..4)?.try_into().expect("four")) as usize;
            let is_late = head(4..5)? == [1];
            let items = if is_late { &self.late } else { &self.main };
            if items.starts.get(n) != Some(&i.start) || i.payload != payload(is_late, n) {
                return Err(format!("item {n}, late {is_late}, is not as pushed"));
            }
            if !left[usize::from(is_late)].remove(&n) {
                return Err(format!("item {n}, late {is_late}, twice or after it went"));
            }
        }
        // late items are numbered by their chunks, in another order than they came
        let went: BTreeSet<usize> = self.main.gone.iter().map(|n| at(*n)).collect();
        if all && (left[0] != went || left[1].len() != self.late.gone.len()) {
            let first: Vec<_> = left.iter().map(|l| (l.first(), l.last(), l.len())).collect();
            return Err(format!("{} and {} went, not read: {first:?}", went.len(), self.late.gone.len()));
        }
        let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).ok_or("the whole tick line")?;
        let overview = store.overview((self.run, self.track), every, std::num::NonZeroU32::MIN);
        let counted: u64 = overview.spans().iter().map(|s| s.count).sum();
        if all && (counted != self.main.gone.len() as u64 || overview.lacks_some || overview.has_more) {
            return Err(format!("{} went, and the overview tells {counted}: {overview:?}", self.main.gone.len()));
        }
        let told = got.holes.iter().filter(|h| matches!(h.why, HoleWhy::Dropped(_))).count();
        if !self.main.gone.is_empty() && told == 0 {
            return Err(format!("no hole told: {:?}", got.holes));
        }
        if all && got.holes.iter().any(|h| !matches!(h.why, HoleWhy::Dropped(_))) {
            return Err(format!("another hole: {:?}", got.holes));
        }
        Ok(left)
    }
}

/// The numbers that rules let go of, with the reason, each range behind the one before.
fn gone_of(store: &Store, (run, track): (RunId, TrackId)) -> Result<Vec<(std::ops::Range<u64>, KeepHoleWhy)>, String> {
    let holes = store.dropped_by_rules(run, track);
    if holes.iter().zip(holes.iter().skip(1)).any(|(a, b)| a.items.1 > b.items.0) {
        return Err(format!("an item is named twice: {holes:?}"));
    }
    Ok(holes.into_iter().map(|h| (h.items.0..h.items.1, h.why)).collect())
}

/// Chunks of the size a writer gives them.
fn options() -> eventfull_store::RunOptions {
    let mut o = eventfull_store::RunOptions::deterministic();
    o.window = 0;
    o
}

/// An undo or a redo does not apply where there is none to make, and where a later entry says the same rule again.
fn done(r: Result<(), StoreError>) -> Result<(), StoreError> {
    match r {
        Err(StoreError::Refused(Refused::NothingToUndo | Refused::NothingToRedo) | StoreError::Project(Refusal::ChangedSince { .. })) => {
            Ok(())
        }
        r => r,
    }
}

fn at(n: u64) -> usize {
    usize::try_from(n).expect("few items")
}
