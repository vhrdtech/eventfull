//! The judge over a store (TL-387): the items that match, those that do not read apart, of a closed run, a live one, a
//! damaged one and one of states; what it said stays right over undo, resume and drops.

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::bundled::{HASH, Id, Msg, bundle, type_ref};
use eventfull_filter::{Error, FieldError, FilterError, FilterOwned, InputError, Judge, STEP_ITEMS_MAX, SettingsError};
use eventfull_matches::{ItemMatches, Tally, Verdict};
use eventfull_samples::frames::{FRAMES, Frame, begin, closed, frames_def, push};
use eventfull_store::{CloseAs, MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{EventsDef, TrackDefOwned, TrackKindOwned, TrackRepeat};

/// Standard IDs 0x100 to 0x10f.
fn filter() -> FilterOwned {
    super::settings().filter
}

fn judge(store: &Store, input: (RunId, TrackId)) -> Judge {
    Judge::new(store, input, filter(), &no_resolve).expect("a judge")
}

/// Steps until nothing is left; whether it is done for good.
fn drain(judge: &mut Judge, store: &Store) -> bool {
    loop {
        let step = judge.step(store).expect("a step");
        if step.left == 0 {
            return step.is_done();
        }
        assert!(step.judged > 0 && step.judged <= STEP_ITEMS_MAX, "{step:?}");
    }
}

/// Whether frame `f` matches; None for one that does not decode.
fn passes(f: &Frame) -> Option<bool> {
    let id = Msg::from_ww_bytes_owned(&f.3).ok()?.id;
    Some(matches!(id, Id::Standard(0x100..=0x10f)))
}

/// The result over `frames` says of each item what decoding it says.
fn assert_judged(m: &ItemMatches, frames: &[Frame]) {
    let of = |k: Option<bool>| frames.iter().filter(|f| passes(f) == k).count() as u64;
    let tally = Tally {
        matches: of(Some(true)),
        judged: frames.len() as u64,
        unread: of(None),
    };
    assert_eq!(m.count(&(0..u64::MAX)), tally);
    for (o, f) in (0u64..).zip(frames) {
        let want = if passes(f) == Some(true) {
            Verdict::Match
        } else {
            Verdict::NoMatch
        };
        assert_eq!(m.verdict(&(o..o + 1)), want, "item {o}");
    }
}

#[test]
fn a_closed_run_is_judged_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, input) = closed(&root.path().join("p.wwt")).expect("the input");
    let mut j = judge(&store, (input.id, input.track));
    assert_eq!(j.snapshot().verdict(&(0..1)), Verdict::NotJudged, "nothing before the first step");
    assert!(drain(&mut j, &store), "a closed run is done");
    let m = j.snapshot();
    assert_judged(&m, &input.frames);
    assert_eq!(m.tally().unread, (FRAMES / 50) as u64);
    assert_eq!(store.snapshot().expect("a snapshot").closed.len(), 1, "no run was written");
}

/// Open items are judged once their numbers are final, each push adds to it, and a snapshot taken before stays as it was.
#[test]
fn a_live_run_is_followed_to_its_close_and_past_a_resume() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = begin(&store).expect("the input");
    let (first, rest) = input.frames.split_at(FRAMES / 3);
    let mut j = judge(&store, (input.id, input.track));
    assert!(!drain(&mut j, &store), "nothing there yet, and it may grow");
    push(&mut e, first).expect("pushed");
    assert!(!drain(&mut j, &store));
    let early = j.snapshot();
    assert_judged(&early, first);
    let (second, last) = rest.split_at(FRAMES / 3);
    push(&mut e, second).expect("pushed");
    e.seal().expect("sealed");
    assert!(!drain(&mut j, &store));
    assert_judged(&early, first);
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    assert!(drain(&mut j, &store));

    // resumed: the numbers go on, and what was judged stands
    let mut w = store.reopen(input.id, RunOptions::deterministic()).expect("reopened");
    let mut e = w.track_number(input.track).and_then(|n| w.events(n)).expect("the track again");
    push(&mut e, last).expect("pushed");
    drop(e);
    assert!(!drain(&mut j, &store));
    w.close(CloseAs::Closed).expect("closed");
    assert!(drain(&mut j, &store));
    assert_judged(&j.snapshot(), &input.frames);
}

/// An item that comes late moves the open ones after it: the result tells by where they start, and the next step judges
/// them again.
#[test]
fn an_item_that_comes_late_moves_the_open_ones() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = begin(&store).expect("the input");
    let (last, rest) = input.frames.split_last().expect("frames");
    let (late, rest) = (rest[rest.len() - 5].clone(), [&rest[..rest.len() - 5], &rest[rest.len() - 4..]].concat());
    push(&mut e, &rest).expect("pushed");
    let mut j = judge(&store, (input.id, input.track));
    drain(&mut j, &store);
    let before = j.snapshot();
    assert_judged(&before, &rest);
    assert_eq!(j.step(&store).expect("a step").judged, 0, "nothing new");
    push(&mut e, &[late]).expect("pushed late");
    let snap = store.snapshot().expect("a snapshot");
    let reads = snap.runs[&input.id].tracks[&input.track]
        .reads(std::sync::Arc::clone(store.cache()))
        .expect("reads");
    let start_of = |o| reads.start(o).expect("reads").map(Tick);
    assert_eq!(before.is_numbered_as(start_of), Some(false));
    let settled = before.settled().expect("open items apart").tally().judged;
    assert!(0 < settled && settled < rest.len() as u64 - 4, "what is final stands: {settled}");
    drain(&mut j, &store);
    assert_judged(&j.snapshot(), &input.frames[..FRAMES - 1]);
    push(&mut e, core::slice::from_ref(last)).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    assert!(drain(&mut j, &store));
    assert_judged(&j.snapshot(), &input.frames);
}

/// Items later than the reorder window are the backfill run's: the run's judge leaves them out, one of the backfill run
/// judges them, while it is written and once closed.
#[test]
fn a_backfill_run_has_a_judge_of_its_own() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = begin(&store).expect("the input");
    let (late, on_time) = input.frames.split_at(20);
    push(&mut e, on_time).expect("pushed");
    let mut j = judge(&store, (input.id, input.track));
    drain(&mut j, &store);
    push(&mut e, late).expect("pushed late");
    let backfill = store.snapshot().expect("a snapshot").runs[&input.id].backfill.as_ref().expect("a backfill run").run;
    let mut b = judge(&store, (backfill, input.track));
    assert!(!drain(&mut b, &store), "it may grow");
    assert_judged(&b.snapshot(), late);
    drain(&mut j, &store);
    assert_judged(&j.snapshot(), on_time);
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let related = store.read_relations(input.id).expect("relations");
    assert_eq!(related.backfill().and_then(|r| r.events.described().id), Some(backfill));
    for (j, frames) in [(&mut b, late), (&mut j, on_time)] {
        assert!(drain(j, &store));
        assert_judged(&j.snapshot(), frames);
    }
}

/// The window in sight first, the rest after it.
#[test]
fn a_span_looked_at_first_is_judged_first() {
    const ITEMS: usize = 3 * STEP_ITEMS_MAX as usize;
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = begin(&store).expect("the input");
    let payload = Msg { id: Id::Standard(0x100), level: 0.0 }.to_ww_bytes_owned().expect("bytes");
    for i in 0..i64::try_from(ITEMS).expect("few") {
        e.push(Tick(i * 10), Tick(i * 10), 0, &payload).expect("pushed");
    }
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let mut j = judge(&store, (input.id, input.track));
    let window = 100_000..100_500u64;
    j.look_first(TickSpan::new(Tick(window.start.cast_signed() * 10), Tick(window.end.cast_signed() * 10)).expect("a span"));
    let step = j.step(&store).expect("a step");
    assert_eq!((step.judged, step.left), (500, ITEMS as u64 - 500));
    let m = j.snapshot();
    assert_eq!(m.count(&window), Tally { matches: 500, judged: 500, unread: 0 });
    assert_eq!(m.tally().judged, 500, "only the window so far");
    assert!(drain(&mut j, &store));
    assert_eq!(j.snapshot().tally(), Tally { matches: ITEMS as u64, judged: ITEMS as u64, unread: 0 });
}

/// A state track of [Msg] items, its run carrying their bundle.
fn states(store: &Store) -> (StoreWriter, TrackDefOwned) {
    let mut options = RunOptions::deterministic();
    options.bundles.push((HASH.to_vec(), bundle()));
    let mut w = store.begin_run(&eventfull_samples::record(), options).expect("a run");
    let clock = w.add_clock(&eventfull_samples::ns_clock().expect("a clock")).expect("added");
    let def = TrackDefOwned {
        items: ww_tape::ItemsOwned::ShrinkWrap(type_ref()),
        repeat: TrackRepeat::STATE,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        ..frames_def(clock)
    };
    (w, def)
}

/// A put at an earlier tick moves the numbers of the states after it: the judge tells and begins anew.
#[test]
fn states_moved_by_a_put_are_judged_again() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (mut w, def) = states(&store);
    let mut e = w.add_events_track(&def).expect("a track");
    let put = |e: &mut eventfull_store::EventsWriter, at: i64, id: u16| {
        let payload = Msg { id: Id::Standard(id), level: 0.0 }.to_ww_bytes_owned().expect("bytes");
        e.push(Tick(at), Tick(at), 0, &payload).expect("pushed");
    };
    put(&mut e, 100, 1);
    put(&mut e, 300, 0x105);
    put(&mut e, 400, 2);
    let mut j = judge(&store, (w.id(), eventfull_store::describe::track_def_id(&def)));
    drain(&mut j, &store);
    let was = j.snapshot();
    assert_eq!((was.match_from(0), was.tally().judged), (Some(1), 3));
    put(&mut e, 200, 3);
    drain(&mut j, &store);
    let now = j.snapshot();
    assert_eq!((now.match_from(0), now.tally().judged), (Some(2), 4), "the match is the third state now");
    // at the tick of one judged: an item after it
    put(&mut e, 400, 0x106);
    drain(&mut j, &store);
    assert_eq!(j.snapshot().tally(), Tally { matches: 2, judged: 5, unread: 0 });
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    assert!(drain(&mut j, &store));
    assert_eq!(j.snapshot().tally(), Tally { matches: 2, judged: 5, unread: 0 });
}

/// Where each item of the run starts, by number, and what its payload says.
fn numbered(store: &Store, (run, track): (RunId, TrackId)) -> Vec<(u64, i64)> {
    let held = store.read_run(run).expect("the run reads");
    let reads = held.chain_of(track).event_reads(track).expect("reads");
    reads
        .iter_items(0..reads.end_ordinal())
        .map(|i| i.map(|i| (i.ordinal, i.start)).expect("an item"))
        .collect()
}

/// An undone and redone put, and items a memory bound dropped, leave the numbers of the others.
#[test]
fn numbers_stay_over_undo_and_drops() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, input) = closed(&root.path().join("p.wwt")).expect("the input");
    let of = (input.id, input.track);
    let before = numbered(&store, of);
    store.put(input.id, &[input.track], None, eventfull_store::Aborted::Refuse).expect("put");
    let mut j = judge(&store, of);
    drain(&mut j, &store);
    store.undo().expect("undone");
    store.redo().expect("redone");
    assert_eq!(numbered(&store, of), before);
    assert_eq!(j.step(&store).expect("a step").judged, 0, "nothing to judge again");
    assert_judged(&j.snapshot(), &input.frames);

    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(eventfull_store::MEMORY_BYTES_MIN)).expect("memory");
    let (_w, mut e, input) = begin(&store).expect("the input");
    let mut j = judge(&store, (input.id, input.track));
    let mut noise = 1u32;
    let mut first = 0;
    let mut n = 0i64;
    while first == 0 {
        for _ in 0..2000 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let id = if n % 1000 == 7 { Id::Standard(0x100) } else { Id::Extended(noise) };
            let payload = Msg { id, level: f32::from_bits(noise >> 2) }.to_ww_bytes_owned().expect("bytes");
            e.push(Tick(n * 10), Tick(n * 10), 0, &payload).expect("pushed");
            n += 1;
        }
        drain(&mut j, &store);
        let snap = store.snapshot().expect("a snapshot");
        let track = snap.runs.get(&input.id).and_then(|r| r.tracks.get(&input.track)).expect("the track");
        first = track.dropped().map_or(0, |d| d.items.end);
        assert!(n < 10_000_000, "the bound drops items");
    }
    let m = j.snapshot();
    let matching: Vec<u64> = core::iter::successors(m.match_from(first), |o| m.match_from(o + 1)).collect();
    assert!(!matching.is_empty() && matching.iter().all(|o| o % 1000 == 7), "the held items keep their numbers");
}

/// Flips a byte in the chunk of the track in the file of a closed run.
fn damage(path: &Path, (run, track): (RunId, TrackId)) {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let held = store.read_run(run).expect("the run reads");
    let chain = held.chain_of(track);
    let chunk = *chain.chunks(track).expect("chunks").first().expect("a chunk");
    let source = chain.pieces().get(chunk.piece).expect("its piece").source;
    let file = chain.sources().paths().get(source).expect("its file").clone();
    drop(held);
    store.close().expect("closed");
    let mut bytes = std::fs::read(&file).expect("read");
    let at = usize::try_from(chunk.offset + u64::from(chunk.len)).expect("an offset") - 8;
    bytes[at] ^= 0x20;
    std::fs::write(&file, bytes).expect("written");
}

/// Items of a damaged chunk are counted as not read: the judge goes on and never says they match.
#[test]
fn a_damaged_chunk_is_counted_as_not_read() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    store.close().expect("closed");
    damage(&path, (input.id, input.track));
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut j = judge(&store, (input.id, input.track));
    assert!(drain(&mut j, &store));
    let all = FRAMES as u64;
    assert_eq!(j.snapshot().tally(), Tally { matches: 0, judged: all, unread: all });
}

#[test]
fn a_filter_or_a_track_it_cannot_judge_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, input) = closed(&root.path().join("p.wwt")).expect("the input");
    let new = |track, f| Judge::new(&store, (input.id, track), f, &no_resolve).err();
    let unbounded = FilterOwned { above: None, below: None, ..filter() };
    assert!(matches!(
        new(input.track, unbounded),
        Some(Error::Settings(SettingsError::Filter(FilterError::Bounds)))
    ));
    let nowhere = FilterOwned { field: "nope".into(), ..filter() };
    assert!(matches!(new(input.track, nowhere), Some(Error::Field(FieldError::NoField))));
    assert!(matches!(new(TrackId(0xdead), filter()), Some(Error::Input(InputError::NoTrack))));
}
