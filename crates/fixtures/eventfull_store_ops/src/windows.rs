//! A keep rule at work on a track in pieces of its own of a memory project (CORE-277), as data: items in time and late ones,
//! rules set and turned off, stretches kept and let go, undo and redo, a run closed and taken up again, bytes written out and a
//! move to a file ([WindowOp]), checked by [check_windows].
//!
//! What it holds whatever the operations:
//! - each item pushed is read as pushed, or an entry of what a rule let go of names it: never neither, never both;
//! - no item goes that no rule covers, that a kept stretch holds, or that is among the newest of the window;
//! - where nothing keeps the front, the bytes held stay under what [KeepRule] states;
//! - from the move to a file on nothing goes, and the file closed and opened again reads the same.

#![expect(clippy::indexing_slicing, reason = "an item's place in lists this check made itself")]

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{
    Actor, ActorId, CallOwned, FactRef, HoldKept, KeepRule, KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, Refusal, RunId,
    SetKeepRule, TrackId,
};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, EventsWriter, HoleWhy, MemoryBound, Refused, Store, StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes as ByteCount;

use crate::drive::{host, record, track_def};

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
    /// Set a rule of a window of 1 to 3 MiB; 0 turns the rule off.
    Rule {
        mib: u8,
    },
    /// Keep the ticks of `count` items, `back` before the newest.
    Keep {
        back: u8,
        count: u8,
    },
    /// Let the newest stretch held go.
    LetGo,
    Undo,
    Redo,
    /// Close the run and take it up again.
    Reopen,
    /// Write the bytes of a file, and read them.
    Bytes,
    /// Move to a file, once.
    Spill,
    Read,
}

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
    pub moved: bool,
}

/// The items of one run: the track's own, or its late ones.
#[derive(Debug, Default)]
struct Items {
    /// The start of each, by its number
    starts: Vec<i64>,
    /// How many went, the oldest by number
    gone: u64,
    /// From which number a rule covers, while one is in force
    covered: Option<u64>,
    /// The items pushed that the last read lacked
    missing: BTreeSet<usize>,
}

struct Check {
    dir: tempfile::TempDir,
    store: Store,
    run: RunId,
    track: TrackId,
    writer: Option<(StoreWriter, EventsWriter)>,
    main: Items,
    late: Items,
    late_run: Option<RunId>,
    /// The stretches held at the last read
    held_before: BTreeMap<FactRef, TickSpan>,
    moved: bool,
}

/// Bytes of an item's payload.
const ITEM_BYTES: u64 = 4096;

fn payload(is_late: bool, n: usize) -> Vec<u8> {
    crate::unsaved::payload(usize::from(is_late), 0, n, u16::try_from(ITEM_BYTES).expect("small"))
}

/// Apply `ops` to a memory store with one track, checking after each; then once more in the file, when it moved to one.
pub fn check_windows(ops: &[WindowOp]) -> Result<WindowsSeen, WindowMismatch> {
    let refused = |op, error| WindowMismatch::Refused { op, error: Box::new(error) };
    let differs = |op, why| WindowMismatch::Differs { op, why };
    let mut c = Check::new(tempfile::tempdir().map_err(WindowMismatch::Scratch)?).map_err(|e| refused(None, e))?;
    for op in ops {
        c.apply(*op).map_err(|e| refused(Some(*op), e))?;
        c.look().map_err(|why| differs(Some(*op), why))?;
        if matches!(op, WindowOp::Read | WindowOp::Keep { .. } | WindowOp::LetGo | WindowOp::Spill | WindowOp::Reopen) {
            c.read_own().map_err(|why| differs(Some(*op), why))?;
        }
    }
    c.read_own().map_err(|why| differs(None, why))?;
    let seen = WindowsSeen { dropped: c.main.gone, late_dropped: c.late.gone, moved: c.moved };
    if let Some((w, h)) = c.writer.take() {
        drop(h);
        let mut w = w;
        w.close(CloseAs::Closed).map_err(|e| refused(None, e))?;
        drop(w);
        c.look().map_err(|why| differs(None, why))?;
        c.read_own().map_err(|why| differs(None, why))?;
    }
    if let Some(path) = c.store.spilled_to() {
        c.store.close().map_err(|e| refused(None, e))?;
        let again = Store::open(&path, StoreOptions::deterministic()).map_err(|e| refused(None, e))?;
        c.read(&again, true).map_err(|why| differs(None, format!("in the file: {why}")))?;
    }
    Ok(seen)
}

impl Check {
    fn new(dir: tempfile::TempDir) -> Result<Self, StoreError> {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 30))?;
        let mut w = store.begin_run(&record(0), options())?;
        let clock = w.add_clock(&host())?;
        let def = track_def(0, 0, (w.next_track_number()?, clock), false);
        let h = w.add_events_track_with(&def, EventsOptions { window: None, chain: EventsChain::Pieces })?;
        store.set_current(w.id())?;
        Ok(Self {
            dir,
            store,
            run: w.id(),
            track: eventfull_store::describe::track_def_id(&def),
            writer: Some((w, h)),
            main: Items::default(),
            late: Items::default(),
            late_run: None,
            held_before: BTreeMap::new(),
            moved: false,
        })
    }

    fn push(&mut self, is_late: bool, at: i64) -> Result<(), StoreError> {
        let items = if is_late { &mut self.late } else { &mut self.main };
        let n = items.starts.len();
        items.starts.push(at);
        let (_, h) = self.writer.as_mut().expect("a run being written");
        h.push(Tick(at), Tick(at), 0, &payload(is_late, n))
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
            WindowOp::Rule { mib } => {
                let window = KeepWindow { age: None, bytes: Some(ByteCount::new(u64::from(mib % 4) * MIB)) };
                let rule = (mib % 4 > 0).then(|| KeepRule::new(window, ByteCount::new(1), ByteCount::new(1)));
                self.store
                    .call_as(PERSON, CallOwned::SetKeepRule(SetKeepRule { run: self.run, track: self.track, rule }))?;
            }
            WindowOp::Keep { back, count } => {
                if let Some(from) = self.start_back(back) {
                    let end = from + APART * i64::from(count % 32 + 1);
                    let span = TickSpan::new(Tick(from), Tick(end)).expect("in order");
                    let kept = KeptStretchOwned {
                        run: self.run,
                        spans: vec![KeptSpan { track: self.track, span }],
                        by: NamedByOwned::Hand,
                        item: None,
                        why: None,
                        instead_of: None,
                    };
                    self.store.call_as(PERSON, CallOwned::KeptStretch(kept))?;
                }
            }
            WindowOp::LetGo => {
                if let Some(of) = self.held().last().map(|(at, _)| *at) {
                    self.store.call_as(PERSON, CallOwned::HoldKept(HoldKept { of, held: false }))?;
                }
            }
            WindowOp::Undo => done(self.store.undo_as(PERSON).map(|_| ()))?,
            WindowOp::Redo => done(self.store.redo_as(PERSON).map(|_| ()))?,
            WindowOp::Reopen => {
                let (mut w, h) = self.writer.take().expect("a run being written");
                drop(h);
                w.close(CloseAs::Closed)?;
                drop(w);
                let w = self.store.reopen(self.run, options())?;
                let h = w.track_number(self.track).and_then(|n| w.events(n)).expect("its track");
                self.writer = Some((w, h));
            }
            WindowOp::Bytes => {
                let mut bytes = Vec::new();
                if !self.moved {
                    self.store.write_file_bytes(&mut bytes)?;
                    let path = self.dir.path().join("bytes.wwt");
                    std::fs::write(&path, bytes).expect("the scratch folder takes a file");
                    let copy = Store::open(&path, StoreOptions::deterministic())?;
                    // the open items are not in it
                    if let Err(why) = self.read(&copy, false) {
                        panic!("the bytes written: {why}");
                    }
                }
            }
            WindowOp::Spill => {
                if !self.moved {
                    self.store.spill(&self.dir.path().join("p.wwt"))?;
                    self.moved = true;
                }
            }
            WindowOp::Read => {}
        }
        Ok(())
    }

    /// The stretches held, oldest first.
    fn held(&self) -> Vec<(FactRef, TickSpan)> {
        let Some(state) = self.store.run_state(self.run) else {
            return Vec::new();
        };
        let held = state.keep.kept.iter().filter(|(_, k)| k.held);
        held.flat_map(|(at, k)| k.spans.iter().map(|s| (*at, s.span))).collect()
    }

    /// Look at what went since the last look, and whether it might.
    fn look(&mut self) -> Result<(), String> {
        if self.late_run.is_none() && !self.late.starts.is_empty() {
            let has = |r: &RunId| *r != self.run && self.store.run_state(*r).is_some_and(|s| s.tracks.contains(&self.track));
            self.late_run = self.store.project().state().runs.keys().copied().find(has);
        }
        let rule = self.store.run_state(self.run).and_then(|s| s.keep.rule(self.track).map(|r| r.rule));
        let (store, track, moved) = (&self.store, self.track, self.moved);
        let mut bounded = rule.is_some() && store.held_past_rule().is_empty();
        for (run, items) in [(Some(self.run), &mut self.main), (self.late_run, &mut self.late)] {
            let Some(run) = run else {
                // a rule covers late items from the first on, when they come after it
                items.covered = rule.and(items.covered.or(Some(items.starts.len() as u64)));
                continue;
            };
            let holes = store.dropped_by_rules(run, track);
            let mut gone = 0;
            for h in &holes {
                if h.items.0 != gone {
                    return Err(format!("numbers from {gone} on went and none names them: {holes:?}"));
                }
                gone = h.items.1;
            }
            if gone > items.gone {
                if gone > items.starts.len() as u64 {
                    return Err(format!("{gone} went of {}", items.starts.len()));
                }
                if moved {
                    return Err("items went from a file".into());
                }
                if items.covered.is_none_or(|from| from > items.gone) {
                    return Err(format!("items {}..{gone} went, covered from {:?}", items.gone, items.covered));
                }
                let left = (items.starts.len() as u64 - gone) * ITEM_BYTES;
                let window = rule.and_then(|r| r.window.bytes).map_or(0, ByteCount::get);
                // definitions of the pieces held take a part of the window
                if left < window / 2 {
                    return Err(format!("{left} bytes left of a window of {window}"));
                }
            }
            items.gone = gone;
            items.covered = rule.and(items.covered.or(Some(items.starts.len() as u64)));
            bounded &= items.covered.is_some_and(|c| c <= items.gone);
            let window = rule.and_then(|r| r.window.bytes).map_or(0, ByteCount::get);
            let left = (items.starts.len() as u64 - items.gone) * ITEM_BYTES;
            // a batch is one piece at these windows; an open chunk is less than a piece
            if bounded && !moved && left > window + 4 * (MIB + MIB / 4) {
                return Err(format!("{left} bytes held of a window of {window}"));
            }
        }
        Ok(())
    }

    /// [Self::read] of its own store: nothing went meanwhile that a stretch held then and now.
    fn read_own(&mut self) -> Result<(), String> {
        let missing = self.read(&self.store, true)?;
        let held: BTreeMap<FactRef, TickSpan> = self.held().into_iter().collect();
        for (items, missing) in [&mut self.main, &mut self.late].into_iter().zip(missing) {
            for n in missing.difference(&items.missing) {
                let t = items.starts[*n];
                let by = self.held_before.iter().find(|(at, s)| held.contains_key(at) && s.start().0 <= t && t < s.end().0);
                if let Some((by, _)) = by {
                    return Err(format!("the item at {t} went, held by {by:?}"));
                }
            }
            items.missing = missing;
        }
        self.held_before = held;
        Ok(())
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
        let went = [&self.main, &self.late].map(|items| at(items.gone));
        if all && (left[0] != (0..went[0]).collect() || left[1].len() != went[1]) {
            let first: Vec<_> = left.iter().map(|l| (l.first(), l.last(), l.len())).collect();
            return Err(format!("{went:?} went, not read: {first:?}"));
        }
        let told = got.holes.iter().filter(|h| matches!(h.why, HoleWhy::Dropped(_))).count();
        if self.main.gone > 0 && told == 0 {
            return Err(format!("no hole told: {:?}", got.holes));
        }
        if all && got.holes.iter().any(|h| !matches!(h.why, HoleWhy::Dropped(_))) {
            return Err(format!("another hole: {:?}", got.holes));
        }
        Ok(left)
    }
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
