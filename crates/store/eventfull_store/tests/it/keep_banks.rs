//! A window of time over a bank of digital signals (CORE-277, CORE-284): its chunks go and stay as those of any track, also the
//! ones in which no level changed.

use std::collections::BTreeMap;

use eventfull_core::{CallOwned, EntryRef, FactRef, HoldKept, KeptSpan, KeptStretchOwned, NamedByOwned, RunId, SetKeepRule, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    BankChain, BankOptions, BankWriter, CloseAs, KeepHole, KeptBy, MemoryBound, NoKeepRule, Refused, RunOptions, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::levels::GapCause;

use crate::banks::def;
use crate::common;
use crate::keep_window::window;

/// Ticks of a chunk, and the age of the window, in ticks of a nanosecond.
const CHUNK: i64 = 10;
const AGE: u64 = 1000;

fn id() -> TrackId {
    track_def_id(&def(2))
}

struct Written {
    store: Store,
    /// Goes before its run
    bank: Option<BankWriter>,
    writer: StoreWriter,
    to: i64,
}

impl Written {
    fn begin(chain: BankChain) -> Self {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let mut writer = store.begin_run(&common::run_record(7), RunOptions::deterministic()).expect("begin");
        writer.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        let options = BankOptions { chain, ..BankOptions::default() };
        let bank = writer.add_bank_track(&def(2), Tick(0), options).expect("a bank");
        store.set_current(writer.id()).expect("current");
        Self { store, bank: Some(bank), writer, to: 0 }
    }

    fn ruled() -> Self {
        let w = Self::begin(BankChain::Pieces);
        assert_eq!(w.rule(), None, "it takes effect");
        w
    }

    fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Set the rule: what keeps it from taking effect.
    fn rule(&self) -> Option<KeptBy> {
        self.store.set_keep_rule(None, (self.run(), id()), window(Some(AGE), None)).expect("a rule").kept_by
    }

    /// Write `chunks` chunks, each with a change of signal 0 where `changes`.
    fn write(&mut self, chunks: i64, changes: bool) {
        let bank = self.bank.as_mut().expect("written");
        for _ in 0..chunks {
            if changes {
                let value = u64::try_from(self.to / CHUNK).expect("from 0") & 1;
                bank.push_word(0, Tick(self.to + 3), value).expect("in order");
            }
            self.to += CHUNK;
            bank.advance(Tick(self.to)).expect("in order");
            bank.seal().expect("a chunk");
        }
    }

    /// The holes of the bank, and that every tick is in one of them or in one of the chunks a reader gets.
    fn holes(&self) -> Vec<KeepHole> {
        holes_of(&self.store, self.run(), self.to)
    }
}

/// Each chunk `store` has of the bank: its ticks and its changes.
fn chunks(store: &Store, run: RunId) -> Vec<(i64, i64, u64)> {
    let run = store.read_run(run).expect("the run");
    let bank = run.bank(id()).expect("a bank");
    for i in 0..bank.chunks().len() {
        assert!(run.bank_chunk(&bank, i).expect("held").is_some(), "chunk {i} reads");
    }
    bank.chunks().iter().map(|c| (c.first_tick, c.latest_end, c.count)).collect()
}

fn holes_of(store: &Store, run: RunId, to: i64) -> Vec<KeepHole> {
    let holes = store.dropped_by_rules(run, id());
    let mut parts: Vec<(i64, i64)> = holes.iter().map(|h| (h.span.start().0, h.span.end().0)).collect();
    parts.extend(chunks(store, run).iter().map(|c| (c.0, c.1)));
    parts.sort_unstable();
    let mut at = 0;
    for (first, end) in parts {
        assert_eq!(first, at, "no tick is missing and none twice");
        at = end;
    }
    assert_eq!(at, to);
    holes
}

/// Chunks without a change go as others do, in one hole that grows, across the first change too; what an entry of them costs
/// stays small.
#[test]
fn a_quiet_bank_keeps_its_window_and_one_hole() {
    let mut w = Written::ruled();
    // the model holds the newest of these calls alone, so each is looked at while it is
    let mut dropped = BTreeMap::new();
    for _ in 0..100 {
        w.write(100, false);
        assert!(w.holes().len() <= 1, "{:?}", w.holes());
        for ordinal in 0..200 {
            let at = EntryRef::Fact(FactRef { run: w.run(), ordinal });
            if let Some(call @ CallOwned::Dropped(_)) = w.store.project().call_of(at) {
                dropped.insert(ordinal, call.to_ww_bytes_owned().expect("encodes").len());
            }
        }
    }
    let (entries, bytes) = (dropped.len(), dropped.values().sum::<usize>());
    let [quiet] = w.holes()[..] else {
        panic!("one hole: {:?}", w.holes())
    };
    assert_eq!((quiet.items, quiet.span.start()), ((0, 0), Tick(0)));
    let held = w.to - quiet.span.end().0;
    assert!((1000..12_000).contains(&held), "the window, a batch and the piece being written: {held}");
    assert!((5..=100).contains(&entries), "{entries} entries of 10000 chunks");
    assert!(bytes < 32 << 10, "{bytes} bytes of {entries} entries");
    w.write(1500, true);
    w.write(1500, false);
    let [all] = w.holes()[..] else {
        panic!("one hole: {:?}", w.holes())
    };
    assert_eq!((all.items.0, all.span.start()), (0, Tick(0)));
    assert!(all.items.1 >= 1000 && all.span.end() > quiet.span.end(), "{all:?}");
    w.bank = None;
    w.writer.close(CloseAs::Closed).expect("close");
    assert_eq!(w.holes().len(), 1);
}

/// A chunk without a change from before the rule has the number the rule starts at, and stays, while those after it go.
#[test]
fn quiet_chunks_from_before_a_rule_stay() {
    let mut w = Written::begin(BankChain::Pieces);
    w.write(5, false);
    assert_eq!(w.rule(), Some(KeptBy::NoRule));
    w.write(3000, false);
    let [h] = w.holes()[..] else { panic!("one hole: {:?}", w.holes()) };
    assert!(h.span.start().0 >= 5 * CHUNK && h.span.end().0 > 10_000, "{h:?}");
    let [held] = w.store.held_past_rule()[..] else { panic!("told") };
    assert_eq!((held.track, held.by), (id(), KeptBy::NoRule));
    // ticks known in no chunk yet are from before it too
    let mut w = Written::begin(BankChain::Pieces);
    w.bank.as_mut().expect("written").advance(Tick(4)).expect("in order");
    assert_eq!(w.rule(), Some(KeptBy::NoRule));
    w.write(3000, false);
    let [h] = w.holes()[..] else { panic!("one hole: {:?}", w.holes()) };
    assert!(h.span.start().0 >= 4, "{h:?}");
}

/// A kept stretch holds chunks without a change by their ticks.
#[test]
fn a_kept_stretch_holds_quiet_chunks() {
    let mut w = Written::ruled();
    w.write(1500, false);
    let before = w.holes();
    let end = before.last().expect("some went").span.end().0;
    let kept = KeptStretchOwned {
        run: w.run(),
        spans: vec![KeptSpan {
            track: id(),
            span: TickSpan::new(Tick(w.to - 15), Tick(w.to - 5)).expect("a span"),
        }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    };
    let (from, to) = (w.to - 15, w.to - 5);
    let EntryRef::Fact(kept) = w.store.call(CallOwned::KeptStretch(kept)).expect("kept") else {
        panic!("a fact")
    };
    w.write(3000, false);
    let [front, behind] = w.holes()[..] else {
        panic!("two holes: {:?}", w.holes())
    };
    assert!(
        (end..=from).contains(&front.span.end().0),
        "up to the stretch at most: {front:?}, not {from} to {to}"
    );
    assert!(
        behind.span.start().0 >= to && behind.span.end().0 > to + 10_000,
        "what came after it went: {behind:?}"
    );
    assert_eq!(front.items, behind.items, "only their ticks tell them apart");
    assert!(w.store.held_past_rule().iter().any(|h| h.by == KeptBy::Stretch(Some(kept))));
    w.store.call(CallOwned::HoldKept(HoldKept { of: kept, held: false })).expect("let go");
    w.write(1500, false);
    let [h] = w.holes()[..] else { panic!("one hole") };
    assert!(h.span.end().0 > to, "{h:?}");
}

/// Bytes written out and a move to a file take every chunk along, those without a change too, and the hole; the bank goes on, in
/// memory after a close too.
#[test]
fn a_bank_moves_to_a_file_with_its_quiet_chunks() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut w = Written::ruled();
    w.write(700, false);
    w.write(700, true);
    w.bank = None;
    w.writer.close(CloseAs::Closed).expect("close");
    w.writer = w.store.reopen(w.run(), RunOptions::deterministic()).expect("taken up again");
    let mut bank = w.writer.bank(w.writer.track_number(id()).expect("a number")).expect("its bank");
    bank.restart(Tick(w.to + 1), GapCause::LOST).expect("behind it");
    bank.advance(Tick(w.to + 2)).expect("in order");
    let resumed = w.to;
    w.bank = Some(bank);
    // on the grid of the chunks again
    w.to += 2;
    let of = w.run();
    let whole = |store: &Store| {
        let chunks = chunks(store, of);
        let holes = store.dropped_by_rules(of, id());
        assert_eq!(holes.len(), 1, "{holes:?}");
        assert_eq!(chunks.first().map(|c| c.0), holes.first().map(|h| h.span.end().0));
        let breaks: Vec<(i64, i64)> = chunks.windows(2).filter(|p| p[0].1 != p[1].0).map(|p| (p[0].1, p[1].0)).collect();
        (chunks, breaks, holes)
    };
    w.bank.as_mut().expect("written").seal().expect("a chunk");
    let held = whole(&w.store);
    assert_eq!(held.1, [(resumed, resumed + 1)], "the tick nobody knows");
    let mut bytes = Vec::new();
    w.store.write_file_bytes(&mut bytes).expect("written");
    let copied = dir.path().join("copy.wwt");
    std::fs::write(&copied, &bytes).expect("a file");
    let copy = Store::open(&copied, StoreOptions::deterministic()).expect("open");
    assert_eq!(whole(&copy), held, "the bytes");
    let path = dir.path().join("p.wwt");
    w.store.spill(&path).expect("moved");
    assert_eq!(whole(&w.store), held, "the file");
    w.write(2000, false);
    assert_eq!(w.store.dropped_by_rules(w.run(), id()), held.2, "in a file nothing goes");
    w.bank = None;
    w.writer.close(CloseAs::Closed).expect("close");
    let run = w.run();
    let written = chunks(&w.store, run);
    assert_eq!(written.len(), held.0.len() + 2000);
    drop(w.writer);
    w.store.close().expect("closed");
    let again = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert_eq!(chunks(&again, run), written);
    assert_eq!(again.dropped_by_rules(run, id()), held.2);
}

/// A reader from before a drop reads on what it holds; one taken anew starts behind the hole.
#[test]
fn a_reader_from_before_a_drop_reads_on() {
    let mut w = Written::ruled();
    w.write(50, true);
    let run = w.store.read_run(w.run()).expect("the run");
    let bank = run.bank(id()).expect("a bank");
    w.write(3000, true);
    for i in 0..bank.chunks().len() {
        assert!(run.bank_chunk(&bank, i).expect("held").is_some(), "chunk {i} reads");
    }
    let end = w.holes().last().expect("some went").span.end().0;
    assert!(end > 50 * CHUNK, "all it held went: {end}");
}

/// A bank in the chain shared with other tracks takes no rule.
#[test]
fn a_bank_in_the_shared_chain_takes_no_rule() {
    let w = Written::begin(BankChain::Shared);
    let rule = Some(window(Some(AGE), None));
    let refused = w.store.call(CallOwned::SetKeepRule(SetKeepRule { run: w.run(), track: id(), rule }));
    let why = matches!(refused, Err(StoreError::Refused(Refused::NoKeepRule { why: NoKeepRule::SharedChain, .. })));
    assert!(why, "{refused:?}");
}
