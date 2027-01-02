//! Keep rules of a track being written (CORE-277), as data: rules set and turned off, stretches kept, let go and dropped,
//! undo and redo, cuts, compactions and opens ([KeepOp]), checked by [check_keeps] against a naive model.
//!
//! The model keeps for each item by which rule and reason it went, and works out the holes from that. After each operation
//! the project holds the rules, stretches, holes and counts the model says, and refuses what it refuses; at each open the
//! file's state is the one its entries make.

#![expect(
    clippy::indexing_slicing,
    reason = "an item's and an entry's place in lists this check made itself"
)]

use std::ops::Range;
use std::path::PathBuf;

use eventfull_core::{
    Actor, ActorId, CallOwned, DropWhyOwned, DroppedOwned, DroppedSpan, EntryRef, FactRef, HoldKept, KeepRule, KeepRuleFrom, KeepState,
    KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, NotKeptOwned, NotKeptWhy, RunId, SetKeepRule, TrackId, UnjudgedOwned,
};
use eventfull_store::check::{Check as FileCheck, Verdict, check};
use eventfull_store::{CloseAs, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes as ByteCount, Nanos};

use crate::drive::{host, options, record, track_def};
use crate::ops::Bytes;

/// Items of the track, one each 3 ticks: before each lie two ticks that may go without an item.
pub const KEEP_ITEMS: u8 = 64;

/// Ticks from one item to the next. Each is a cell of the model: two without an item, then the item.
const CELLS: u8 = 3;

/// Most operations [decode_keeps] makes from one input.
pub const KEEP_OPS_MAX: usize = 64;

/// Who sets rules and keeps stretches, undoes and redoes.
const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
/// The writer of the track, which says what its rules did.
const WRITER: Actor = Actor { id: ActorId(2), session: 0 };
const WAIT_MAX: u64 = 1 << 20;
const JUDGE: &str = "judge";

/// One operation on the keep rules of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepOp {
    /// Set the rule of this window, a number up to 3; 0 turns the rule off.
    Rule {
        window: u8,
    },
    /// The newest rule covers the items from `next` on.
    From {
        next: u8,
    },
    /// Keep `count` items from `first` on.
    Keep {
        first: u8,
        count: u8,
    },
    /// Let the `nth` kept stretch go, or hold it again.
    Hold {
        nth: u8,
        held: bool,
    },
    /// Count stretches asked for and not kept.
    NotKept {
        count: u8,
    },
    /// Say that `count` items from `first` on are gone by the first rule over them: for their age, or unjudged.
    Drop {
        first: u8,
        count: u8,
        unjudged: bool,
    },
    /// Say that the first or the `second` tick before item `next` is gone, where no item started, by the first rule over it.
    Quiet {
        next: u8,
        second: bool,
    },
    Undo,
    Redo,
    /// End the piece being written.
    Cut,
    Compact,
    /// Close the run and the store, check the file, open it and go on with the run.
    Open,
}

/// Operations from `bytes`, at most [KEEP_OPS_MAX]: a tag byte, then the operation's fields, missing bytes read as 0.
pub fn decode_keeps(bytes: &[u8]) -> Vec<KeepOp> {
    let mut r = Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < KEEP_OPS_MAX {
        ops.push(match r.byte() % 12 {
            0 => KeepOp::Rule { window: r.byte() },
            1 => KeepOp::From { next: r.byte() },
            2 => KeepOp::Keep { first: r.byte(), count: r.byte() },
            3 => KeepOp::Hold { nth: r.byte(), held: r.byte() % 2 == 1 },
            4 => KeepOp::NotKept { count: r.byte() },
            5 => KeepOp::Drop { first: r.byte(), count: r.byte(), unjudged: r.byte() % 2 == 1 },
            6 => KeepOp::Undo,
            7 => KeepOp::Redo,
            8 => KeepOp::Cut,
            9 => KeepOp::Compact,
            10 => KeepOp::Open,
            _ => KeepOp::Quiet { next: r.byte(), second: r.byte() % 2 == 1 },
        });
    }
    ops
}

/// The bytes [decode_keeps] makes `ops` from.
pub fn encode_keeps(ops: &[KeepOp]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match *op {
            KeepOp::Rule { window } => out.extend([0, window]),
            KeepOp::From { next } => out.extend([1, next]),
            KeepOp::Keep { first, count } => out.extend([2, first, count]),
            KeepOp::Hold { nth, held } => out.extend([3, nth, u8::from(held)]),
            KeepOp::NotKept { count } => out.extend([4, count]),
            KeepOp::Drop { first, count, unjudged } => out.extend([5, first, count, u8::from(unjudged)]),
            KeepOp::Undo => out.push(6),
            KeepOp::Redo => out.push(7),
            KeepOp::Cut => out.push(8),
            KeepOp::Compact => out.push(9),
            KeepOp::Open => out.push(10),
            KeepOp::Quiet { next, second } => out.extend([11, next, u8::from(second)]),
        }
    }
    out
}

/// What the keep rules of the track come to, in the numbers of a [KeepOp].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeepLook {
    /// The window of each rule data may be under, and its first item.
    pub rules: Vec<(u8, Option<u64>)>,
    /// Each stretch ever kept: its first item, the one past its last, and whether it is held.
    pub kept: Vec<(i64, i64, bool)>,
    pub holes: Vec<HoleLook>,
    pub not_kept: u64,
}

/// One hole of a [KeepLook].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoleLook {
    pub first: u64,
    /// That of the first for a hole without an item
    pub end: u64,
    /// Its ticks: from the first up to the last, not with it
    pub ticks: (i64, i64),
    /// The place of its rule among all the calls that put one in force.
    pub rule: usize,
    pub unjudged: bool,
}

/// Where the project differs from the model.
#[derive(Debug)]
pub enum KeepsMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// A call of the store that has to work failed.
    Store { after: Option<KeepOp>, error: Box<StoreError> },
    /// One takes the operation and the other refuses it.
    Taken {
        op: KeepOp,
        model: bool,
        store: Option<Box<StoreError>>,
    },
    /// The rules, stretches, holes or counts differ.
    Differs {
        after: KeepOp,
        model: Box<KeepLook>,
        store: Box<KeepLook>,
    },
    /// The file's state is not the one its entries make.
    State { after: Option<KeepOp>, check: Box<FileCheck> },
}

/// What a check saw: that its operations reached what it checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeepsSeen {
    /// Drops the project took
    pub drops: usize,
    /// Holes at the end
    pub holes: usize,
    /// Operations refused by both
    pub refused: usize,
    /// Undos and redos
    pub turned: usize,
}

/// An edit of the person's, as its undo and redo need it.
#[derive(Debug, Clone, Copy)]
enum Edit {
    Rule {
        before: u8,
        after: u8,
    },
    /// Of the stretch at this place: held after it, or let go
    Hold {
        place: usize,
        held: bool,
    },
}

/// What the operations leave, item by item.
#[derive(Default)]
struct Model {
    /// The rules in the list: which call put each in force, its window and its first item
    rules: Vec<(usize, u8, Option<u8>)>,
    /// Calls that put a rule in force
    set: usize,
    kept: Vec<(u8, u8, bool)>,
    /// By which rule each tick went, and whether unjudged
    gone: Vec<Option<(usize, bool)>>,
    not_kept: u64,
    done: Vec<Edit>,
    undone: Vec<Edit>,
}

impl Model {
    fn window(&self) -> u8 {
        self.rules.last().map_or(0, |r| r.1)
    }

    fn put_rule(&mut self, window: u8) {
        if window == 0 {
            self.rules.clear();
        } else {
            self.rules.push((self.set, window, None));
            self.set += 1;
        }
    }

    fn edit(&mut self, edit: Edit) {
        self.turn(edit, true);
        self.done.push(edit);
        self.undone.clear();
    }

    fn turn(&mut self, edit: Edit, on: bool) {
        match edit {
            Edit::Rule { before, after } => self.put_rule(if on { after } else { before }),
            Edit::Hold { place, held } => self.kept[place].2 = held == on,
        }
    }

    /// The call that put in force the first rule over item `first`.
    fn over(&self, first: u8) -> Option<(usize, u8)> {
        let over = self.rules.iter().rev().find(|r| r.2.is_some_and(|next| next <= first))?;
        Some((over.0, over.1))
    }

    fn starts(&mut self, next: u8) -> bool {
        let covered = self.rules.iter().filter_map(|r| r.2).any(|n| n > next);
        // one without an item has the number of the next, which the rule may still cover
        let gone = self.gone[item_at(next)..].iter().any(Option::is_some);
        match self.rules.last_mut() {
            Some(rule) if rule.2.is_none() && !covered && !gone => rule.2 = Some(next),
            _ => return false,
        }
        true
    }

    /// The ticks `cells` go, `first` the number of the first item in them or behind them.
    fn drops(&mut self, first: u8, cells: Range<usize>, unjudged: bool) -> bool {
        let Some((rule, _)) = self.over(first) else { return false };
        let kept = |(a, b): (u8, u8)| cells_before(a)..cells_before(b);
        let meets = |k: Range<usize>| k.start < cells.end && cells.start < k.end;
        let held = self.kept.iter().any(|(a, b, held)| *held && meets(kept((*a, *b))));
        let ticks = &mut self.gone[cells];
        if held || ticks.iter().any(Option::is_some) {
            return false;
        }
        ticks.fill(Some((rule, unjudged)));
        true
    }

    fn look(&self) -> KeepLook {
        let mut holes: Vec<HoleLook> = Vec::new();
        for (tick, by) in (0i64..).zip(&self.gone) {
            let Some((rule, unjudged)) = *by else { continue };
            let number = |tick: i64| u64::try_from(tick / i64::from(CELLS)).expect("not before the first");
            match holes.last_mut() {
                Some(h) if h.ticks.1 == tick && (h.rule, h.unjudged) == (rule, unjudged) => {
                    (h.end, h.ticks.1) = (number(tick + 1), tick + 1);
                }
                _ => holes.push(HoleLook {
                    first: number(tick),
                    end: number(tick + 1),
                    ticks: (tick, tick + 1),
                    rule,
                    unjudged,
                }),
            }
        }
        KeepLook {
            rules: self.rules.iter().map(|r| (r.1, r.2.map(u64::from))).collect(),
            kept: self.kept.iter().map(|(a, b, held)| (i64::from(*a), i64::from(*b), *held)).collect(),
            holes,
            not_kept: self.not_kept,
        }
    }
}

/// The project beside the model.
struct Project {
    store: Store,
    writer: StoreWriter,
    run: RunId,
    track: TrackId,
    path: PathBuf,
    /// The entries that put a rule in force, in order
    rules: Vec<FactRef>,
    kept: Vec<FactRef>,
    _dir: tempfile::TempDir,
}

fn rule_of(number: u8) -> KeepRule {
    let window = KeepWindow {
        age: Some(Nanos::new(u64::from(number) * 1_000_000_000)),
        bytes: None,
    };
    KeepRule::new(window, ByteCount::new(WAIT_MAX), ByteCount::new(1 << 24))
}

/// The number of the window of a rule made by [rule_of].
fn window_of(rule: &KeepRule) -> u8 {
    let window = rule.window.age.map_or(0, |a| a.get() / 1_000_000_000);
    u8::try_from(window).unwrap_or(u8::MAX)
}

fn span(cells: &Range<usize>) -> TickSpan {
    let at = |cell: usize| Tick(i64::try_from(cell).expect("few"));
    TickSpan::new(at(cells.start), at(cells.end)).expect("in order")
}

/// The cells before those of item `n`.
fn cells_before(n: u8) -> usize {
    usize::from(n) * usize::from(CELLS)
}

/// The tick of item `n`.
fn item_at(n: u8) -> usize {
    cells_before(n) + 2
}

/// The ticks a [KeepOp::Drop] or a [KeepOp::Quiet] says are gone, with the numbers of its items.
fn goes(op: KeepOp) -> Option<((u8, u8), Range<usize>, bool)> {
    match op {
        KeepOp::Drop { first, count, unjudged } => {
            let (first, end) = items(first, count);
            Some(((first, end), item_at(first)..cells_before(end), unjudged))
        }
        KeepOp::Quiet { next, second } => {
            let next = next % KEEP_ITEMS;
            let at = cells_before(next) + usize::from(second);
            Some(((next, next), at..at + 1, false))
        }
        _ => None,
    }
}

/// `count` items from `first` on, at least one, all of the track's.
fn items(first: u8, count: u8) -> (u8, u8) {
    let first = first % KEEP_ITEMS;
    (first, first + 1 + count % (KEEP_ITEMS - first))
}

fn fact(at: EntryRef) -> FactRef {
    match at {
        EntryRef::Fact(f) => f,
        EntryRef::Project(p) => unreachable!("a call about one run goes on its facts track, not at {p:?}"),
    }
}

impl Project {
    fn new() -> Result<Self, KeepsMismatch> {
        let failed = |error| KeepsMismatch::Store { after: None, error: Box::new(error) };
        let dir = tempfile::tempdir().map_err(KeepsMismatch::Scratch)?;
        let path = dir.path().join("p.wwt");
        let store = Store::open(&path, StoreOptions::deterministic()).map_err(failed)?;
        let mut writer = store.begin_run(&record(0), options()).map_err(failed)?;
        let clock = writer.add_clock(&host()).map_err(failed)?;
        let def = track_def(0, 0, (writer.next_track_number().map_err(failed)?, clock), false);
        let mut events = writer.add_events_track(&def).map_err(failed)?;
        for n in 0..KEEP_ITEMS {
            let at = span(&(item_at(n)..item_at(n))).start();
            events.push(at, at, 0, &[n]).map_err(failed)?;
        }
        drop(events);
        let (run, track) = (writer.id(), eventfull_store::describe::track_def_id(&def));
        Ok(Self {
            store,
            writer,
            run,
            track,
            path,
            rules: Vec::new(),
            kept: Vec::new(),
            _dir: dir,
        })
    }

    /// The call of `op`, for the state of `model` before it; none for an operation that is no call.
    fn call(&self, op: KeepOp, model: &Model) -> Option<(Actor, CallOwned)> {
        let (run, track) = (self.run, self.track);
        Some(match op {
            KeepOp::Rule { window } => {
                let rule = (window > 0).then(|| rule_of(window));
                (PERSON, CallOwned::SetKeepRule(SetKeepRule { run, track, rule }))
            }
            KeepOp::From { next } => (WRITER, CallOwned::KeepRuleFrom(KeepRuleFrom { run, track, next: next.into() })),
            KeepOp::Keep { first, count } => {
                let (first, end) = items(first, count);
                let span = span(&(cells_before(first)..cells_before(end)));
                let spans = vec![KeptSpan { track, span }];
                let kept = KeptStretchOwned {
                    run,
                    spans,
                    by: NamedByOwned::Hand,
                    item: None,
                    why: None,
                    instead_of: None,
                };
                (PERSON, CallOwned::KeptStretch(kept))
            }
            KeepOp::Hold { nth, held } => (PERSON, CallOwned::HoldKept(HoldKept { of: self.kept[usize::from(nth)], held })),
            KeepOp::NotKept { count } => {
                let by = NamedByOwned::Judge(JUDGE.into());
                let why = NotKeptWhy::BudgetFull;
                let span = span(&(0..1));
                (WRITER, CallOwned::NotKept(NotKeptOwned { run, track, by, why, count: count.into(), span }))
            }
            KeepOp::Drop { .. } | KeepOp::Quiet { .. } => {
                let ((first, end), cells, unjudged) = goes(op)?;
                let over = model.over(first).map(|(set, window)| (self.rules[set], window));
                // no rule covers the item: named by the newest, or by an entry that is none
                let newest = self.rules.last().copied().unwrap_or(FactRef { run, ordinal: 0 });
                let (rule, window) = over.unwrap_or((newest, 1));
                let why = if unjudged {
                    DropWhyOwned::Unjudged(UnjudgedOwned { wait_max: ByteCount::new(WAIT_MAX), judges: vec![JUDGE.into()] })
                } else {
                    DropWhyOwned::PastWindow(rule_of(window).window)
                };
                let gone = DroppedSpan {
                    span: span(&cells),
                    first: first.into(),
                    end: end.into(),
                    bytes: ByteCount::new(u64::from(end - first)),
                };
                (
                    WRITER,
                    CallOwned::Dropped(DroppedOwned { run, track, rule, spans: vec![gone], why, overview: None }),
                )
            }
            KeepOp::Undo | KeepOp::Redo | KeepOp::Cut | KeepOp::Compact | KeepOp::Open => return None,
        })
    }

    fn reopen(&mut self) -> Result<(), StoreError> {
        self.store = Store::open(&self.path, StoreOptions::deterministic())?;
        self.writer = self.store.reopen(self.run, options())?;
        Ok(())
    }

    /// Close the run and the store, and check that the file's state is the one its entries make.
    fn close(&mut self, after: Option<KeepOp>) -> Result<(), KeepsMismatch> {
        let failed = |error| KeepsMismatch::Store { after, error: Box::new(error) };
        self.writer.close(CloseAs::Closed).map_err(failed)?;
        self.store.close().map_err(failed)?;
        let check = check(&self.path, &StoreOptions::deterministic()).map_err(failed)?;
        if check.verdict() == Verdict::Whole {
            Ok(())
        } else {
            Err(KeepsMismatch::State { after, check: Box::new(check) })
        }
    }

    fn look(&self) -> KeepLook {
        let state = self.store.project().state();
        let empty = KeepState::default();
        let keep = state.runs.get(&self.run).map_or(&empty, |r| &r.keep);
        let rules = keep.rules.get(&self.track).into_iter().flatten();
        let item = |t: Tick| t.0 / i64::from(CELLS);
        let spans = |k: &[KeptSpan]| k.first().map_or((0, 0), |s| (item(s.span.start()), item(s.span.end())));
        let holes = keep.holes.get(&self.track).into_iter().flat_map(|h| h.iter());
        KeepLook {
            rules: rules.map(|r| (window_of(&r.rule), r.next)).collect(),
            kept: keep.kept.values().map(|k| (spans(&k.spans), k.held)).map(|((a, b), held)| (a, b, held)).collect(),
            holes: holes
                .map(|h| HoleLook {
                    first: h.gone.first,
                    end: h.gone.end,
                    ticks: (h.gone.span.start().0, h.gone.span.end().0),
                    rule: self.rules.iter().position(|r| *r == h.rule).unwrap_or(usize::MAX),
                    unjudged: matches!(h.why, DropWhyOwned::Unjudged(_)),
                })
                .collect(),
            not_kept: keep.not_kept.get(&self.track).into_iter().flatten().map(|c| c.count).sum(),
        }
    }
}

/// `op` in the bounds of the model, none where it would change nothing.
fn bounded(op: KeepOp, model: &Model) -> Option<KeepOp> {
    match op {
        KeepOp::Rule { window } => {
            let window = window % 4;
            (window != model.window()).then_some(KeepOp::Rule { window })
        }
        KeepOp::From { next } => Some(KeepOp::From { next: next % KEEP_ITEMS }),
        KeepOp::Hold { nth, held } => {
            let nth = usize::from(nth).checked_rem(model.kept.len())?;
            let changes = model.kept[nth].2 != held;
            changes.then(|| u8::try_from(nth).ok().map(|nth| KeepOp::Hold { nth, held })).flatten()
        }
        KeepOp::NotKept { count: 0 } => None,
        _ => Some(op),
    }
}

/// Do `op` on the model; whether it is one the project takes.
fn apply(model: &mut Model, op: KeepOp) -> bool {
    match op {
        KeepOp::Rule { window } => model.edit(Edit::Rule { before: model.window(), after: window }),
        KeepOp::From { next } => return model.starts(next),
        KeepOp::Keep { first, count } => {
            let (first, end) = items(first, count);
            model.kept.push((first, end, false));
            model.edit(Edit::Hold { place: model.kept.len() - 1, held: true });
        }
        KeepOp::Hold { nth, held } => model.edit(Edit::Hold { place: nth.into(), held }),
        KeepOp::NotKept { count } => model.not_kept += u64::from(count),
        KeepOp::Drop { .. } | KeepOp::Quiet { .. } => {
            return goes(op).is_some_and(|((first, _), cells, unjudged)| model.drops(first, cells, unjudged));
        }
        KeepOp::Undo => {
            let Some(edit) = model.done.pop() else { return false };
            model.turn(edit, false);
            model.undone.push(edit);
        }
        KeepOp::Redo => {
            let Some(edit) = model.undone.pop() else { return false };
            model.turn(edit, true);
            model.done.push(edit);
        }
        KeepOp::Cut | KeepOp::Compact | KeepOp::Open => {}
    }
    true
}

/// Apply `ops` to a track of a project file and to the model; the first operation after which they differ.
pub fn check_keeps(ops: &[KeepOp]) -> Result<KeepsSeen, KeepsMismatch> {
    let mut model = Model { gone: vec![None; cells_before(KEEP_ITEMS)], ..Model::default() };
    let mut project = Project::new()?;
    let mut seen = KeepsSeen::default();
    for op in ops {
        let Some(op) = bounded(*op, &model) else { continue };
        let call = project.call(op, &model);
        let rules_before = model.set;
        let taken = apply(&mut model, op);
        let done = match (call, op) {
            (Some((actor, call)), _) => project.store.call_as(actor, call).map(Some),
            (None, KeepOp::Undo) => project.store.undo_as(PERSON).map(Some),
            (None, KeepOp::Redo) => project.store.redo_as(PERSON).map(Some),
            (None, KeepOp::Cut) => project.store.cut().map(|()| None),
            (None, KeepOp::Compact) => project.store.compact().map(|_| None),
            (None, _) => {
                project.close(Some(op))?;
                project.reopen().map(|()| None)
            }
        };
        if done.is_ok() != taken {
            return Err(KeepsMismatch::Taken { op, model: taken, store: done.err().map(Box::new) });
        }
        if let Ok(Some(at)) = done {
            if model.set > rules_before {
                project.rules.push(fact(at));
            }
            if matches!(op, KeepOp::Keep { .. }) {
                project.kept.push(fact(at));
            }
        }
        seen.drops += usize::from(taken && matches!(op, KeepOp::Drop { .. } | KeepOp::Quiet { .. }));
        seen.turned += usize::from(taken && matches!(op, KeepOp::Undo | KeepOp::Redo));
        seen.refused += usize::from(!taken);
        let (of_model, of_store) = (model.look(), project.look());
        if of_model != of_store {
            return Err(KeepsMismatch::Differs { after: op, model: Box::new(of_model), store: Box::new(of_store) });
        }
    }
    seen.holes = model.look().holes.len();
    project.close(None)?;
    Ok(seen)
}
