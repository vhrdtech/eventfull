//! A bank of digital signals (CORE-284) as data: levels, gaps and pauses ([BankOp]), checked by [check_banks] on a memory
//! store and a file store, the bank in the project file, in a stream file and in pieces of its own, there with a keep rule too.
//!
//! What it holds whatever the operations:
//! - every read gives each change, gap and level said anew before the tick passed once, in order;
//! - a copy of the files taken at any moment, as a kill leaves them, opens and gives all of that before some tick, which is
//!   no earlier than the last seal's, or tells that the rest was in memory alone;
//! - a keep rule lets go of what its entries name, never of a tick that a stretch keeps, and every read gives the rest;
//! - a close, a compact, a reopen and a spill change nothing of it, and the file's state is what its entries make.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eventfull_core::{CallOwned, KeepOnDisk, KeepRule, KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, RunId, TrackId};
use eventfull_store::{
    Aborted, BankChain, BankOptions, BankWriter, CloseAs, Instants, KeepHoleWhy, MemoryBound, Refused, RunReader, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{GapCause, LevelBuf, StretchBuf};

use crate::drive::{Backing, host, options, record, track_def};

/// The window of the keep rule, in ticks of the bank.
const WINDOW_TICKS: u64 = 6;

/// Signals of the bank.
pub const BANK_SIGNALS: usize = 3;

/// The wires of each signal.
const WIRES: [u32; BANK_SIGNALS] = [1, 8, 1];

/// Changes after which a chunk is written: a few.
const CHUNK_CHANGES: u32 = 8;

/// The bound of the memory store: far more than a sequence writes.
const MEMORY_BOUND_BYTES: u64 = 1 << 30;

/// One operation on a run with a bank. Signals are named by their place, modulo [BANK_SIGNALS].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BankOp {
    /// Say a level, `step` ticks behind the signal's last one or the tick passed.
    Push { signal: u8, step: u8, value: u8 },
    /// The signal is not known from `step` ticks behind its last level or the tick passed on.
    Gap { signal: u8, step: u8 },
    /// Everything before a tick `by` behind the one passed is in.
    Advance { by: u8 },
    /// Write what is known as a chunk.
    Seal,
    /// Go on after `skip` ticks without data; 0 leaves none out.
    Restart { skip: u8 },
    /// End the project's piece being written.
    Cut,
    /// Close the run, compact the file where there is one and `compact` says so, and take the run again.
    Reopen { skip: u8, compact: bool },
    /// Move the memory store to a new file; a file store does nothing.
    Spill,
    /// Pass up to 64 stretches of 4 ticks in which nothing changes, each written as a chunk.
    Quiet { chunks: u8 },
    /// Keep `len` ticks from `back` before the tick passed on, one at least, where a rule is set.
    Keep { back: u8, len: u8 },
    /// Read the bank and check it.
    Read,
    /// Copy the files as they are, open the copy and check it.
    Kill,
}

/// What one signal is from a tick on; None where that is not known.
pub type Said = (i64, Option<u64>);

/// Where the store differs from the model, or a call refused that should not be.
#[derive(Debug)]
pub enum BanksMismatch {
    /// No scratch folder, or no copy.
    Scratch(std::io::Error),
    /// A call refused.
    Refused { at: &'static str, error: Box<StoreError> },
    /// What a read gave of a signal.
    Said {
        at: &'static str,
        signal: usize,
        got: Vec<Said>,
        want: Vec<Said>,
    },
    /// The bank does not read, or up to another tick.
    Differs { at: &'static str, why: String },
    /// The closed project's state is not what its entries make.
    State(Box<eventfull_store::check::Check>),
}

fn refused(at: &'static str) -> impl Fn(StoreError) -> BanksMismatch {
    move |error| BanksMismatch::Refused { at, error: Box::new(error) }
}

/// The bank as a list per signal.
#[derive(Default)]
struct BankModel {
    said: [Vec<Said>; BANK_SIGNALS],
    /// Where it began or went on last
    since: i64,
    known_to: i64,
    /// Behind everything said
    end: i64,
    /// Known up to here in a chunk; None without one
    sealed_to: Option<i64>,
}

impl BankModel {
    fn now(&self, signal: usize) -> Option<u64> {
        self.said.get(signal).and_then(|s| s.last()).and_then(|(_, v)| *v)
    }

    fn after(&self, signal: usize, step: u8) -> i64 {
        let last = self.said.get(signal).and_then(|s| s.last()).map_or(0, |(t, _)| *t);
        last.max(self.known_to) + i64::from(step)
    }

    fn say(&mut self, signal: usize, tick: i64, what: Option<u64>) {
        if self.now(signal) != what
            && let Some(said) = self.said.get_mut(signal)
        {
            said.push((tick, what));
            self.end = self.end.max(tick + 1);
        }
    }

    fn pass(&mut self, to: i64) {
        self.known_to = self.known_to.max(to);
        self.end = self.end.max(to);
    }

    /// Everything said is in a chunk, and the bank goes on at `at`.
    fn go_on(&mut self, at: i64) {
        self.seal(self.end);
        let end = self.end;
        for signal in 0..BANK_SIGNALS {
            self.say(signal, end, None);
        }
        self.since = at;
        self.pass(at);
    }

    /// What is known before `to` is in a chunk, where a tick passed since the bank went on.
    fn seal(&mut self, to: i64) {
        if to > self.since {
            self.sealed_to = Some(to);
        }
    }

    /// The tick a read says the bank is known to: none for one that holds nothing.
    fn told_to(&self) -> i64 {
        if self.sealed_to.is_none() && self.known_to == self.since {
            i64::MIN
        } else {
            self.known_to
        }
    }

    fn before(&self, signal: usize, to: i64) -> Vec<Said> {
        self.said.get(signal).into_iter().flatten().copied().filter(|(t, _)| *t < to).collect()
    }
}

struct Check {
    model: BankModel,
    backing: Backing,
    /// What of its window the disk has, under a keep rule; None without one
    rule: Option<KeepOnDisk>,
    bank: Option<BankWriter>,
    writer: Option<StoreWriter>,
    store: Store,
    run: RunId,
    track: TrackId,
    /// The file it lies in
    file: Option<PathBuf>,
    copies: u32,
    /// The ticks that stretches keep, those gone before left out
    kept: BTreeSet<i64>,
    /// The most holes the bank had at once
    holes: usize,
    /// Goes last
    dir: tempfile::TempDir,
}

/// Apply `ops` to a bank of a memory store and of a file store, its chunks in either chain.
pub fn check_banks(ops: &[BankOp]) -> Result<(), BanksMismatch> {
    check_banks_seen(ops).map(drop)
}

/// What the keep rule did in a check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BanksSeen {
    /// The tick behind the last one it let go of
    pub gone_to: i64,
    /// The most holes the bank had at once
    pub holes: usize,
}

/// [check_banks], and what the keep rule did.
pub fn check_banks_seen(ops: &[BankOp]) -> Result<BanksSeen, BanksMismatch> {
    let mut seen = BanksSeen::default();
    let (on_disk, in_memory) = (Some(KeepOnDisk::Window), Some(KeepOnDisk::KeptWhileRecording));
    for (backing, chain, rule) in [
        (Backing::Memory, BankChain::Shared, None),
        (Backing::File, BankChain::Shared, None),
        (Backing::File, BankChain::Own, None),
        (Backing::Memory, BankChain::Pieces, None),
        (Backing::Memory, BankChain::Pieces, in_memory),
        (Backing::File, BankChain::Pieces, None),
        (Backing::File, BankChain::Pieces, on_disk),
        (Backing::File, BankChain::Pieces, in_memory),
    ] {
        let mut c = Check::new(backing, chain, rule)?;
        for op in ops {
            c.apply(op)?;
        }
        c.kill()?;
        seen.gone_to = seen.gone_to.max(c.gone(&c.store).last().map_or(0, |(_, end)| *end));
        seen.holes = seen.holes.max(c.holes);
        c.finish()?;
    }
    Ok(seen)
}

fn def((number, clock): (u32, u32)) -> ww_tape::TrackDefOwned {
    let signal = |width: &u32| SignalDefOwned {
        width: UNib32(*width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    ww_tape::TrackDefOwned {
        items: ww_tape::ItemsOwned::RawBytes,
        kind: ww_tape::TrackKindOwned::Levels(LevelsDefOwned {
            signals: WIRES.iter().map(signal).collect(),
            scopes: Vec::new(),
            names: Vec::new(),
            value_names: Vec::new(),
            early: 0,
        }),
        ..track_def(0, 0, (number, clock), false)
    }
}

/// How the bank is written.
fn written(chain: BankChain) -> BankOptions {
    BankOptions {
        chunk_changes: CHUNK_CHANGES,
        instants: Instants::Every,
        chain,
        ..BankOptions::default()
    }
}

impl Check {
    fn new(backing: Backing, chain: BankChain, rule: Option<KeepOnDisk>) -> Result<Self, BanksMismatch> {
        let dir = crate::drive::scratch().map_err(BanksMismatch::Scratch)?;
        let (store, file) = match backing {
            Backing::File => {
                let path = dir.path().join("p.wwt");
                (Store::open(&path, StoreOptions::deterministic()), Some(path))
            }
            Backing::Memory => {
                let bound = MemoryBound::keeping(MEMORY_BOUND_BYTES, MEMORY_BOUND_BYTES);
                (Store::memory(StoreOptions::deterministic(), bound), None)
            }
        };
        let store = store.map_err(refused("open"))?;
        let mut writer = store.begin_run(&record(0), options()).map_err(refused("begin"))?;
        let clock = writer.add_clock(&host()).map_err(refused("clock"))?;
        let def = def((writer.next_track_number().map_err(refused("number"))?, clock));
        let bank = writer.add_bank_track(&def, Tick(0), written(chain)).map_err(refused("track"))?;
        let track = eventfull_store::describe::track_def_id(&def);
        store.put(writer.id(), &[track], None, Aborted::Allow).map_err(refused("put"))?;
        if let Some(disk) = rule {
            // a tick of the clock is a nanosecond
            let window = KeepWindow { age: Some(Nanos::new(WINDOW_TICKS)), bytes: None };
            let rule = KeepRule {
                disk,
                ..KeepRule::new(window, Bytes::new(1), Bytes::new(1 << 20))
            };
            store.set_keep_rule(None, (writer.id(), track), rule).map_err(refused("rule"))?;
        }
        Ok(Self {
            model: BankModel::default(),
            backing,
            rule,
            bank: Some(bank),
            run: writer.id(),
            writer: Some(writer),
            store,
            track,
            file,
            copies: 0,
            kept: BTreeSet::new(),
            holes: 0,
            dir,
        })
    }

    fn bank(&mut self) -> &mut BankWriter {
        self.bank.as_mut().expect("written until the check ends")
    }

    fn apply(&mut self, op: &BankOp) -> Result<(), BanksMismatch> {
        match *op {
            BankOp::Push { signal, step, value } => {
                let i = usize::from(signal) % BANK_SIGNALS;
                let value = u64::from(value) & ((1 << WIRES.get(i).expect("one of them")) - 1);
                let tick = self.model.after(i, step);
                let was = self.model.now(i);
                let taken = self.bank().push_word(i as u32, Tick(tick), value).map_err(refused("push"))?;
                self.model.say(i, tick, Some(value));
                self.model.end = self.model.end.max(tick + 1);
                if taken > 1 || (taken == 1 && was == Some(value)) || (taken == 0 && was.is_some_and(|w| w != value)) {
                    return Err(differs("push", format!("{taken} changes from {was:?} to {value}")));
                }
                Ok(())
            }
            BankOp::Gap { signal, step } => {
                let i = usize::from(signal) % BANK_SIGNALS;
                let tick = self.model.after(i, step);
                self.model.say(i, tick, None);
                self.bank().gap(i as u32, Tick(tick), GapCause::LOST).map_err(refused("gap"))
            }
            BankOp::Advance { by } => {
                let to = self.model.known_to + i64::from(by);
                self.model.pass(to);
                self.bank().advance(Tick(to)).map_err(refused("advance"))
            }
            BankOp::Seal => {
                self.model.seal(self.model.known_to);
                self.bank().seal().map_err(refused("seal"))
            }
            BankOp::Restart { skip } => {
                let at = self.model.end + i64::from(skip);
                if skip == 0 {
                    self.model.pass(at);
                } else {
                    self.model.go_on(at);
                }
                self.bank().restart(Tick(at), GapCause::NOT_RECORDED).map_err(refused("restart"))
            }
            BankOp::Cut => self.store.cut().map_err(refused("cut")),
            BankOp::Reopen { skip, compact } => self.reopen(skip, compact),
            BankOp::Spill => self.spill(),
            BankOp::Quiet { chunks } => {
                for _ in 0..=chunks % 64 {
                    let to = self.model.known_to + 4;
                    self.model.pass(to);
                    self.model.seal(to);
                    self.bank().advance(Tick(to)).map_err(refused("advance"))?;
                    self.bank().seal().map_err(refused("seal"))?;
                }
                Ok(())
            }
            BankOp::Keep { back, len } => self.keep(i64::from(back), i64::from(len)),
            BankOp::Read => self.read(),
            BankOp::Kill => self.kill(),
        }
    }

    fn keep(&mut self, back: i64, len: i64) -> Result<(), BanksMismatch> {
        if self.rule.is_none() {
            return Ok(());
        }
        let from = (self.model.known_to - back).max(0);
        let to = from + len.max(1);
        let kept = KeptStretchOwned {
            run: self.run,
            spans: vec![KeptSpan {
                track: self.track,
                span: TickSpan::new(Tick(from), Tick(to)).expect("in order"),
            }],
            by: NamedByOwned::Hand,
            item: None,
            why: None,
            instead_of: None,
        };
        let gone = self.gone(&self.store);
        self.store.call(CallOwned::KeptStretch(kept)).map_err(refused("keep"))?;
        let is_gone = |t: &i64| gone.iter().any(|(a, b)| a <= t && t < b);
        self.kept.extend((from..to).filter(|t| !is_gone(t)));
        Ok(())
    }

    fn close(&mut self) -> Result<(), BanksMismatch> {
        self.bank = None;
        let mut writer = self.writer.take().expect("written until the check ends");
        writer.close(CloseAs::Closed).map_err(refused("close"))?;
        self.model.pass(self.model.end);
        self.model.seal(self.model.end);
        if let Some(end) = self.model.sealed_to {
            // a pause at whose end nothing came is behind the last chunk
            (self.model.known_to, self.model.end) = (end, end);
        }
        self.read()
    }

    fn reopen(&mut self, skip: u8, compact: bool) -> Result<(), BanksMismatch> {
        self.close()?;
        if compact && self.file.is_some() {
            self.store.compact().map_err(refused("compact"))?;
            self.read()?;
        }
        let writer = self.store.reopen(self.run, options()).map_err(refused("reopen"))?;
        let number = writer.track_number(self.track).ok_or_else(|| differs("reopen", "no such track".into()))?;
        let mut bank = writer.bank(number).ok_or_else(|| differs("reopen", "no handle".into()))?;
        // its chain stays what it is
        bank.set_options(written(BankChain::Shared));
        let early = bank.push_word(0, Tick(self.model.end), 0);
        if !matches!(early, Err(StoreError::Refused(Refused::Bank { .. }))) {
            return Err(differs("reopen", format!("a push before a restart: {early:?}")));
        }
        let at = self.model.end + 1 + i64::from(skip);
        bank.restart(Tick(at), GapCause::LOST).map_err(refused("restart"))?;
        self.model.go_on(at);
        self.bank = Some(bank);
        self.writer = Some(writer);
        self.read()
    }

    fn spill(&mut self) -> Result<(), BanksMismatch> {
        if self.backing == Backing::File {
            return Ok(());
        }
        self.copies += 1;
        let path = self.dir.path().join(format!("spill{}.wwt", self.copies));
        self.store.spill(&path).map_err(refused("spill"))?;
        self.file = Some(path);
        self.read()
    }

    fn read(&mut self) -> Result<(), BanksMismatch> {
        self.holes = self.holes.max(self.gone(&self.store).len());
        let run = self.store.read_run(self.run).map_err(refused("read"))?;
        let known_to = self.told("read", (&self.store, &run))?;
        if known_to != self.model.told_to() {
            return Err(differs("read", format!("known to {known_to}, not {}", self.model.told_to())));
        }
        Ok(())
    }

    /// What a kill right now leaves, opened.
    fn kill(&mut self) -> Result<(), BanksMismatch> {
        let Some(file) = self.file.clone() else { return Ok(()) };
        self.copies += 1;
        let to = self.dir.path().join(format!("copy{}", self.copies));
        self.store.project().flush().map_err(refused("flush"))?;
        let from = file.parent().expect("in a folder");
        copy(from, &to).map_err(BanksMismatch::Scratch)?;
        let store = Store::open(&to.join(file.file_name().expect("a file")), StoreOptions::deterministic());
        let store = store.map_err(refused("open a copy"))?;
        let run = store.read_run(self.run).map_err(refused("read a copy"))?;
        let known_to = self.told("copy", (&store, &run))?;
        // what was sealed and in memory only is gone, and told so
        let is_told = self.taken(&store).last().is_some_and(|(_, end)| *end >= known_to);
        if self.model.sealed_to.is_some_and(|sealed| known_to < sealed) && !is_told {
            return Err(differs("copy", format!("known to {known_to}, sealed to {:?}", self.model.sealed_to)));
        }
        drop(run);
        store.close().map_err(refused("close a copy"))
    }

    /// Hold what `run` tells of the bank against the model, up to the tick it is known to, which is given back.
    fn told(&self, at: &'static str, (store, run): (&Store, &RunReader)) -> Result<i64, BanksMismatch> {
        let bank = run.bank(self.track).map_err(refused(at))?;
        let gone = self.gone(store);
        if !gone.is_empty() && self.rule.is_none() {
            return Err(differs(at, format!("no rule lets go: {gone:?}")));
        }
        let taken = self.taken(store);
        if !taken.is_empty() && (at != "copy" || self.rule != Some(KeepOnDisk::KeptWhileRecording)) {
            return Err(differs(at, format!("no stop took anything: {taken:?}")));
        }
        let by_rule = self.holes(store, |why| !matches!(why, KeepHoleWhy::NotOnDisk(_)));
        if let Some((t, hole)) = by_rule.iter().find_map(|(a, b)| Some((self.kept.range(a..b).next()?, (a, b)))) {
            return Err(differs(at, format!("tick {t} is kept, and went with {hole:?}")));
        }
        let is_in_hole = |t: i64| gone.iter().any(|(a, b)| *a <= t && t < *b);
        if let Some(c) = bank.chunks().iter().find(|c| is_in_hole(c.first_tick)) {
            return Err(differs(at, format!("a chunk from tick {} on in a hole: {gone:?}", c.first_tick)));
        }
        for signal in 0..BANK_SIGNALS {
            let got = said(run, &bank, signal as u32).map_err(|why| differs(at, why))?;
            let want = self.model.before(signal, bank.known_to());
            let want = gone
                .iter()
                .filter(|(from, _)| *from < bank.known_to())
                .fold(want, |said, hole| without(&said, *hole));
            // where a signal is lost at the tick at which the chunk behind a hole starts, that chunk still says what it was
            let (got, want) = if gone.is_empty() {
                (got, want)
            } else {
                (one_each_tick(&got), one_each_tick(&want))
            };
            if got != want {
                return Err(BanksMismatch::Said { at, signal, got, want });
            }
        }
        Ok(bank.known_to())
    }

    /// The ticks that a keep rule let go of, each stretch from its first tick to behind its last, in order, as the entries of
    /// `store` say.
    fn gone(&self, store: &Store) -> Vec<(i64, i64)> {
        self.holes(store, |_| true)
    }

    /// Of [Self::gone] what a stop took, as it was in memory only.
    fn taken(&self, store: &Store) -> Vec<(i64, i64)> {
        self.holes(store, |why| matches!(why, KeepHoleWhy::NotOnDisk(_)))
    }

    fn holes(&self, store: &Store, of: impl Fn(&KeepHoleWhy) -> bool) -> Vec<(i64, i64)> {
        let mut gone: Vec<(i64, i64)> = Vec::new();
        for h in store.dropped_by_rules(self.run, self.track).into_iter().filter(|h| of(&h.why)) {
            let (from, to) = (h.span.start().0, h.span.end().0);
            match gone.last_mut() {
                Some((_, end)) if *end == from => *end = to,
                _ => gone.push((from, to)),
            }
        }
        gone
    }

    fn finish(mut self) -> Result<(), BanksMismatch> {
        self.close()?;
        let Self { store, file, dir, .. } = self;
        store.close().map_err(refused("close the store"))?;
        if let Some(file) = file {
            let check = eventfull_store::check::check(&file, &StoreOptions::deterministic()).map_err(refused("check"))?;
            if check.verdict() != eventfull_store::check::Verdict::Whole {
                return Err(BanksMismatch::State(Box::new(check)));
            }
        }
        drop(dir);
        Ok(())
    }
}

/// Copy the files of folder `from` to `to`, folders of copies left out. So is a file that a keep rule deletes meanwhile: an entry
/// written before names it.
pub(crate) fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if entry.file_type()?.is_dir() {
            if !name.to_string_lossy().starts_with("copy") {
                copy(&entry.path(), &to.join(name))?;
            }
        } else {
            match std::fs::copy(entry.path(), to.join(name)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                copied => drop(copied?),
            }
        }
    }
    Ok(())
}

/// Everything `bank` says of signal `signal` before the tick it is known to: each level it takes, and None where it is not
/// known any more.
fn said(run: &RunReader, bank: &eventfull_store::BankReader, signal: u32) -> Result<Vec<Said>, String> {
    let mut said: Vec<Said> = Vec::new();
    let (mut level, mut buf) = (LevelBuf::default(), StretchBuf::default());
    let mut end = None;
    // where a part begins it says each level: news where the signal was not known, or known to be another
    let begin = |said: &mut Vec<Said>, end: Option<i64>, start: i64, level: Option<u64>| {
        let now = |said: &Vec<Said>| said.last().and_then(|(_, v)| *v);
        if end.is_some_and(|end| end < start) && now(said).is_some() {
            said.extend(end.map(|end| (end, None)));
        }
        if now(said) != level {
            said.push((start, level));
        }
    };
    for (i, c) in bank.chunks().iter().enumerate() {
        let chunk = run.bank_chunk(bank, i).map_err(|e| e.to_string())?.ok_or(format!("chunk {i} is damaged"))?;
        let is_known = chunk.level_at_start(signal, &mut level);
        begin(&mut said, end, c.first_tick, is_known.then(|| level.planes().value.first().copied()).flatten());
        for stretch in chunk.stretches(signal) {
            if stretch.is_gap() {
                said.push((stretch.first, None));
                continue;
            }
            chunk.changes(stretch, &mut buf).map_err(|e| e.to_string())?;
            said.extend(buf.ticks().iter().copied().zip(buf.levels().value.iter().copied().map(Some)));
        }
        end = Some(c.latest_end);
    }
    if let Some(open) = bank.open() {
        begin(&mut said, end, open.start(), open.level(signal).and_then(|l| l.value.first().copied()));
        for r in (0..).map_while(|i| open.run(signal, i)) {
            said.extend(r.ticks().iter().copied().zip(r.levels().value.iter().copied().map(Some)));
            said.extend(r.gap().map(|(at, _)| (at, None)));
        }
    }
    said.retain(|(t, _)| *t < bank.known_to());
    Ok(said)
}

/// What is left of `said` without the ticks from `from` up to `to`: the signal is not known there, and the chunk behind them
/// begins with what it was by then.
fn without(said: &[Said], (from, to): (i64, i64)) -> Vec<Said> {
    let before = said.get(..said.partition_point(|(t, _)| *t < from)).unwrap_or_default();
    let (until, behind) = said.split_at(said.partition_point(|(t, _)| *t <= to));
    let known = |said: &[Said]| said.last().and_then(|(_, v)| *v);
    let lost = known(before).map(|_| (from, None));
    let again = known(until).map(|v| (to, Some(v)));
    before.iter().copied().chain(lost).chain(again).chain(behind.iter().copied()).collect()
}

/// `said` with the last word of each tick alone, where it is news.
fn one_each_tick(said: &[Said]) -> Vec<Said> {
    let mut out: Vec<Said> = Vec::new();
    for (i, (t, v)) in said.iter().enumerate() {
        let is_last = said.get(i + 1).is_none_or(|(next, _)| next != t);
        if is_last && out.last().and_then(|(_, v)| *v) != *v {
            out.push((*t, *v));
        }
    }
    out
}

fn differs(at: &'static str, why: String) -> BanksMismatch {
    BanksMismatch::Differs { at, why }
}
