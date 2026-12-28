//! What a store in memory that drops its oldest pieces holds, of every kind of track: its bound and a fixed allowance,
//! however many values were written, and what its readers go on with over a drop.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{EventsDef, TrackId};
use eventfull_store::{
    ChainReader, ChunkCache, EventItem, MEMORY_BYTES_MIN, MemoryBound, OPEN_FILES_MAX, OpenFiles, ReadMode, SealedChunk, SeriesChain,
    Store, StoreError, StoreOptions, StoreWriter, TrackSnapshot, default_codec,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{Element, Ends, KeyedItem, SyncPolicy};

use crate::common::{self, W};

type Written = W<StoreWriter>;

/// The bound of these tests' stores, the smallest one taken.
const BOUND: u64 = MEMORY_BYTES_MIN;

/// What a store holds beside the bytes its bound counts, at most: ww_tape takes memory for a piece in blocks of 2 MiB,
/// so each of the six pieces of this bound holds one however small it is; the rest is the open chunks, what the writer
/// keeps of the values held to show them live, and the lists that find them.
const ALLOWANCE: u64 = 13 << 20;

/// What a store may grow by between [SHORT] and [LONG] times its bound of values, at most: the block of one piece more, and
/// an entry for each piece ever cut (CORE-99).
const GROWTH: u64 = 3 << 20;

/// How many times its bound is written into a store before it is measured first.
const SHORT: u64 = 8;

/// How many times its bound is written into a store until it is measured last.
const LONG: u64 = 40;

/// A run in a store in memory bounded at [BOUND].
fn begin() -> (Store, Written) {
    begin_at(BOUND)
}

/// A run in a store in memory bounded at `bound`.
fn begin_at(bound: u64) -> (Store, Written) {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(bound)).expect("a memory store");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    let mut w = W::new(store.begin_run(&common::run_record(61), o).expect("begin"));
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    (store, w)
}

/// Bytes the process holds, past `before`.
fn held_since(before: i64) -> u64 {
    u64::try_from(crate::alloc::live_bytes() - before).unwrap_or(0)
}

/// A store whose run `add` gives a track holds its bound and [ALLOWANCE] at most while `write` writes value after value into
/// it, [LONG] times its bound and more, and no more at the end than early on but for [GROWTH].
fn assert_bounded(kind: &str, add: impl FnOnce(&mut Written), write: impl Fn(&mut Written, i64)) {
    let (store, mut w) = begin();
    add(&mut w);
    write(&mut w, 0);
    let before = crate::alloc::live_bytes();
    let (mut i, mut most, mut early) = (1i64, 0u64, None);
    let last = loop {
        for _ in 0..256 {
            write(&mut w, i);
            i += 1;
        }
        // what waits for the thread that writes is no part of the store
        store.project().flush().expect("flush");
        let held = held_since(before);
        most = most.max(held);
        let pieces = w.memory_held().expect("in memory").expect("held");
        let written = pieces.bytes + pieces.dropped_bytes;
        if early.is_none() && written >= SHORT * BOUND {
            early = Some(most);
        }
        if written >= LONG * BOUND {
            assert!(pieces.bytes <= BOUND + BOUND / 4, "{kind}: {pieces:?}");
            break most;
        }
    };
    let early = early.expect("measured early on");
    let counted = format!("{kind}: {i} values, {early} bytes held after {SHORT} times the bound, {last} after {LONG} times");
    assert!(last <= BOUND + ALLOWANCE, "{counted}");
    assert!(last <= early + GROWTH, "{counted}");
}

/// A small struct: a time of the device's own and two readings.
fn reading(i: i64) -> [u8; 16] {
    let mut p = [0; 16];
    p[..8].copy_from_slice(&i.to_le_bytes());
    p[8..].copy_from_slice(&i.wrapping_mul(0x9e37_79b9_7f4a_7c15_u64.cast_signed()).to_le_bytes());
    p
}

fn tick(i: i64) -> Tick {
    Tick(i * 1000)
}

#[test]
fn a_state_track_stays_within_the_bound() {
    let add = |w: &mut Written| w.add_events_track(&common::state_track()).expect("track");
    assert_bounded("state", add, |w, i| w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put"));
}

/// Every eighth value comes late, one of them from the run's start on each time.
#[test]
fn a_state_track_with_late_values_stays_within_the_bound() {
    let add = |w: &mut Written| w.add_events_track(&common::state_track()).expect("track");
    assert_bounded("state, some late", add, |w, i| {
        let at = match i % 16 {
            7 => tick(i - 5),
            15 => Tick(i % 1000),
            _ => tick(i),
        };
        w.push(2, at, at, 0, &reading(i)).expect("put");
    });
}

/// Keys come and go: each lives for a hundred values, then is deleted. An events track is beside them, before whose
/// chunks the pieces are cut: ww_tape cuts none before a keyed put.
#[test]
fn a_keyed_state_track_stays_within_the_bound() {
    let add = |w: &mut Written| {
        w.add_events_track(&common::keyed_track()).expect("track");
        w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("events");
    };
    assert_bounded("keyed state", add, |w, i| {
        w.push(1, tick(i), tick(i), 0, &reading(i)).expect("push");
        let writer = w.events.get_mut(&3).expect("the track");
        let key = |k: i64| k.to_le_bytes();
        if i % 100 == 99 {
            writer.delete_key(tick(i), &key(i / 100)).expect("deleted");
        } else {
            writer.put_key(tick(i), &key(i / 100), &reading(i)).expect("put");
        }
    });
}

#[test]
fn an_events_track_stays_within_the_bound() {
    let add = |w: &mut Written| w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("track");
    assert_bounded("events", add, |w, i| w.push(1, tick(i), tick(i), 0, &reading(i)).expect("push"));
}

/// Spans, every fourth one late: those go to the backfill run.
#[test]
fn an_events_track_with_late_spans_stays_within_the_bound() {
    let add = |w: &mut Written| {
        w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef { ends: Ends::Spans, flags: false }))
            .expect("track");
    };
    assert_bounded("spans, some late", add, |w, i| {
        let at = if i % 4 == 3 { tick(i - 300) } else { tick(i) };
        w.push(1, at, Tick(at.0 + 2500), 0, &reading(i)).expect("push");
    });
}

fn add_series(w: &mut Written) {
    let codec = default_codec(ww_tape::ElementDesc::of(Element::I32));
    w.add_series_track(&crate::refresh::ms_series(0), Tick(0), codec).expect("track");
}

/// 64 samples of a series, as a device sends them.
fn samples(i: i64) -> [i32; 64] {
    core::array::from_fn(|k| {
        i32::from_le_bytes(reading(i * 64 + i64::try_from(k).expect("under 64"))[12..].try_into().expect("four bytes"))
    })
}

#[test]
fn a_series_track_stays_within_the_bound() {
    assert_bounded("series", add_series, |w, i| w.push_samples(20, &samples(i)).expect("samples"));
}

/// The series starts again every 100 pushes, a grid of its own each time.
#[test]
fn a_series_track_with_gaps_stays_within_the_bound() {
    assert_bounded("series with gaps", add_series, |w, i| {
        if i % 100 == 99 {
            w.series_gap(20, Tick((i + 1) * 100 * 1_000_000)).expect("a gap");
        }
        w.push_samples(20, &samples(i)).expect("samples");
    });
}

/// Puts written into a run whose readers are looked at: some eight times what [BOUND] holds.
const PUTS: i64 = 30_000;

/// Track `id` of the run of `w`, as a reader in the process sees it now.
fn seen(w: &Written, id: TrackId) -> TrackSnapshot {
    w.live().snapshot().tracks[&id].clone()
}

fn dropped_pieces(w: &Written) -> u64 {
    w.memory_held().expect("in memory").expect("held").dropped_pieces
}

fn cache() -> Arc<ChunkCache> {
    ChunkCache::new(1 << 20, OpenFiles::new(OPEN_FILES_MAX))
}

/// A reader looks at the state every 50 puts while the pieces drop: the values held are the newest ones with none
/// missing, each under the number it always had, from the value in force where the pieces begin on.
#[test]
fn a_reader_of_a_state_goes_on_over_a_drop_without_a_gap() {
    let (store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("track");
    let (id, cache) = (common::state_id(), cache());
    w.push(2, tick(0), tick(0), 0, &reading(0)).expect("put");
    let chain = w.memory_chain().expect("listed").expect("a run in memory");
    let mut pieces = ChainReader::open_as(chain, ReadMode::Prefix, w.owner()).expect("open");
    let (mut read_to, mut drops) = (0u64, 0);
    for i in 1..PUTS {
        w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put");
        if i % 50 != 0 {
            continue;
        }
        let t = seen(&w, id);
        assert_eq!(t.len(), i as u64 + 1, "every value is counted, held or dropped");
        let first = t.dropped().map_or(0, |d| d.items.end);
        assert!(first <= read_to, "put {i}: a value went before its first look: {first} after {read_to}");
        let items = t.items(None, &cache).expect("items").items;
        assert!(
            items.iter().map(|i| i.ordinal).eq(first..t.len()),
            "put {i}: the numbers go on from {first} to {}",
            t.len()
        );
        for item in &items {
            let n = i64::try_from(item.ordinal).expect("small");
            assert_eq!((item.start, item.payload.as_slice()), (tick(n).0, reading(n).as_slice()), "put {i}");
        }
        let new = t.reads(Arc::clone(&cache)).expect("reads");
        assert_eq!((new.end_ordinal(), new.len()), (t.len(), t.len() - first), "put {i}: the lane's reads");
        read_to = t.len();
        if dropped_pieces(&w) > drops {
            drops = dropped_pieces(&w);
            store.project().flush().expect("flush");
            assert!(!pieces.refresh().expect("refresh").reopened, "put {i}: a follower reads on in place");
            // the pieces begin with the value in force there, at the tick it was put
            let kept = pieces.items(id, None).expect("the pieces read").items;
            let begin = kept.first().expect("a value").start;
            assert!(
                items[0].start <= begin,
                "put {i}: the values held begin at {}, the pieces at {begin}",
                items[0].start
            );
            let same = items.iter().filter(|v| v.start >= begin).map(|v| (v.start, &v.payload));
            assert!(
                same.eq(kept.iter().map(|v| (v.start, &v.payload))),
                "put {i}: the pieces and the live values differ"
            );
            let state = pieces.state_at(id, tick(i)).expect("the state reads").expect("a state track");
            assert_eq!(common::whole(state).expect("a value").payload, reading(i), "put {i}: the newest value");
        }
    }
    assert!(drops > 20, "{drops} pieces dropped");
}

/// A snapshot taken before a drop reads what it held, all of it.
#[test]
fn a_snapshot_keeps_the_values_a_drop_takes() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("track");
    let (id, cache) = (common::state_id(), cache());
    for i in 0..1000 {
        w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put");
    }
    let held = seen(&w, id);
    for i in 1000..PUTS {
        w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put");
    }
    assert!(seen(&w, id).dropped().is_some_and(|d| d.items.end > 1000), "all it held went since");
    let items = held.items(None, &cache).expect("items").items;
    assert_eq!(items.len(), 1000);
    assert!(items.iter().zip(0..).all(|(item, i)| item.payload == reading(i)));
}

/// The value of a state set once and never again stays known, however many pieces go: at the tick it was set.
#[test]
fn a_state_set_once_stays_known_over_every_drop() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("state");
    w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("events");
    w.push(2, tick(3), tick(3), 0, b"once").expect("put");
    let mut i = 0;
    while dropped_pieces(&w) < 10 {
        w.push(1, tick(i), tick(i), 0, &reading(i)).expect("push");
        i += 1;
    }
    let t = seen(&w, common::state_id());
    assert_eq!((t.len(), t.dropped()), (1, None), "nothing of the state went");
    let items = t.items(None, &cache()).expect("items").items;
    assert_eq!(common::starts_payloads(&items), [(tick(3).0, b"once".to_vec())]);
}

/// The value in force at `at` among `items`, in order of start.
fn in_force_at(items: &[EventItem], at: i64) -> Option<&[u8]> {
    items.iter().rfind(|i| i.start <= at).map(|i| i.payload.as_slice())
}

/// Every seventh value comes 500 ticks to 40 values late. From the last value dropped on, the values held say what all of
/// them say.
#[test]
fn late_values_of_a_state_are_right_where_the_held_ones_begin() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("track");
    let (id, cache) = (common::state_id(), cache());
    let mut all: BTreeMap<i64, Vec<u8>> = BTreeMap::new();
    let mut looked = 0;
    for i in 0..PUTS {
        let at = if i % 7 == 6 { tick(i - i % 40).0 - 500 } else { tick(i).0 };
        w.push(2, Tick(at), Tick(at), 0, &reading(i)).expect("put");
        all.insert(at, reading(i).to_vec());
        if i % 997 != 0 {
            continue;
        }
        let t = seen(&w, id);
        let Some(dropped) = t.dropped() else { continue };
        let items = t.items(None, &cache).expect("items").items;
        assert_eq!(items.len() as u64, t.len() - dropped.items.end);
        for (at, _) in all.range(dropped.last_tick_dropped + 1..) {
            let said = all.range(..=at).next_back().map(|(_, v)| v.as_slice());
            assert_eq!(in_force_at(&items, *at), said, "put {i}: at {at}, dropped to {}", dropped.last_tick_dropped);
        }
        looked += 1;
    }
    assert!(looked > 10, "{looked} looks after a drop");
}

/// Each key's value holds over the drops: one set at the start and never again, one deleted, and those that come and go.
#[test]
fn the_keys_of_a_state_are_known_over_every_drop() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::keyed_track()).expect("track");
    w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("events");
    let (id, cache) = (common::keyed_id(), cache());
    let mut live: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut put = |w: &mut Written, i: i64, key: &[u8], value: Option<&[u8]>| {
        let keys = w.events.get_mut(&3).expect("the track");
        if let Some(v) = value {
            keys.put_key(tick(i), key, v).expect("put");
            live.insert(key.to_vec(), v.to_vec());
        } else {
            keys.delete_key(tick(i), key).expect("deleted");
            live.remove(key);
        }
        live.clone()
    };
    put(&mut w, 0, b"stays", Some(b"set once"));
    put(&mut w, 0, b"goes", Some(b"set"));
    put(&mut w, 1, b"goes", None);
    let mut looked = 0;
    for i in 2..PUTS {
        w.push(1, tick(i), tick(i), 0, &reading(i)).expect("push");
        let key = (i / 50).to_le_bytes();
        let value = reading(i);
        let live = put(&mut w, i, &key, (i % 50 != 49).then_some(&value));
        if i % 997 != 0 {
            continue;
        }
        let t = seen(&w, id);
        let mut said = BTreeMap::new();
        let items = t.items(None, &cache).expect("items").items;
        for item in &items {
            let item = KeyedItem::read(&item.payload).expect("a keyed item");
            match item.value {
                Some(v) => said.insert(item.key.to_vec(), v.to_vec()),
                None => said.remove(item.key),
            };
        }
        assert_eq!(said, live, "put {i}: the live keys");
        looked += usize::from(t.dropped().is_some());
    }
    assert!(looked > 10, "{looked} looks after a drop");
}

/// A look at the state between two drops copies the values put since the last one, not all of them: what it allocates
/// is far less than what is held.
#[test]
fn a_look_at_a_state_costs_the_values_put_since() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("track");
    let id = common::state_id();
    let (mut whole, mut looks, mut drops) = (0, 0, 0);
    for i in 0..PUTS {
        w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put");
        if i % 10 != 0 {
            continue;
        }
        let before = crate::alloc::counts().1;
        let t = seen(&w, id);
        let cost = crate::alloc::counts().1 - before;
        let held = (t.len() - t.dropped().map_or(0, |d| d.items.end)) * 40;
        whole += u64::from(cost > held / 2 && held > 20_000);
        looks += 1;
        drops = dropped_pieces(&w);
    }
    // two copies, each made again after a drop and grown as its values come
    assert!(whole <= 4 * drops + 8, "{whole} of {looks} looks copied all, {drops} pieces dropped");
}

/// A stretch read alone starts with the values that hold in it.
#[test]
fn a_stretch_of_a_state_reads_after_a_drop() {
    let (_store, mut w) = begin();
    w.add_events_track(&common::state_track()).expect("track");
    for i in 0..PUTS {
        w.push(2, tick(i), tick(i), 0, &reading(i)).expect("put");
    }
    let t = seen(&w, common::state_id());
    let span = TickSpan::new(tick(PUTS - 100), tick(PUTS)).expect("a span");
    let items = t.items(Some(span), &cache()).expect("items").items;
    assert_eq!(items.len(), 100);
    assert!(items.iter().zip(PUTS - 100..).all(|(item, i)| item.payload == reading(i)));
}

/// Values of 64 state tracks put faster than they are placed: the bound drops while they come, and after a flush what the
/// project says it holds and dropped is every value put.
#[test]
fn many_state_tracks_are_counted_and_dropped_from_the_bound_on() {
    const TRACKS: u32 = 64;
    let bound = 8 * BOUND;
    let mut o = eventfull_store::RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    let mut w = W::new(common::in_memory(&common::run_record(62), o, MemoryBound::dropping(bound)).expect("a memory project"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    for n in 0..TRACKS {
        let def = ww_tape::TrackDefOwned {
            repeat: ww_tape::TrackRepeat::STATE,
            ..common::track(100 + n, 1, "value", &format!("v{n}"), EventsDef::INSTANTS)
        };
        w.add_events_track(&def).expect("track");
    }
    let mut dropped = 0;
    for i in 0..3000i64 {
        for n in 0..TRACKS {
            w.push(100 + n, tick(i), tick(i), 0, &reading(i * 64 + i64::from(n))).expect("put");
        }
        if i % 500 != 499 {
            continue;
        }
        w.w.project.flush().expect("flush");
        let held = w.memory_held().expect("in memory").expect("held");
        let put = u64::try_from(i + 1).expect("small") * u64::from(TRACKS) * 16;
        assert!(held.bytes + held.dropped_bytes >= put, "step {i}: {put} bytes put, {held:?}");
        assert!(held.bytes <= bound + bound / 4, "step {i}: {held:?}");
        assert!(
            held.dropped_pieces == 0 || held.bytes >= bound / 2,
            "step {i}: more went than the bound asks: {held:?}"
        );
        dropped = held.dropped_pieces;
    }
    assert!(dropped > 10, "{dropped} pieces dropped");
}

/// 512 bytes that no codec makes smaller, their own for each `i`.
fn noise(i: i64) -> Vec<u8> {
    let mut x = i.cast_unsigned().wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let words = std::iter::repeat_with(move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()
    });
    words.take(64).flatten().collect()
}

/// What is before a tick goes in whole pieces, the numbers of the rest stay, and nothing goes twice or past an item of the
/// run at the tick or after it.
#[test]
fn what_is_before_a_tick_goes_on_request() {
    let (store, mut w) = begin_at(64 * BOUND);
    w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("track");
    let id = eventfull_store::describe::track_def_id(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS));
    for i in 0..8000 {
        w.push(1, tick(i), tick(i), 0, &noise(i)).expect("push");
    }
    let whole = seen(&w, id);
    assert_eq!(whole.dropped(), None, "the bound has room");
    store.drop_before(w.id(), tick(5000)).expect("dropped");
    let t = seen(&w, id);
    let first = t.dropped().expect("some went").items.end;
    let piece = whole.sealed.iter().next().expect("a chunk").count;
    assert!((1..=5000).contains(&first), "{first} went, none from the tick on; a chunk holds {piece}");
    assert_eq!(t.len(), 8000, "every item is counted, held or dropped");
    store.drop_before(w.id(), tick(5000)).expect("nothing more");
    assert_eq!(seen(&w, id).dropped().map(|d| d.items.end), Some(first));
    let other = eventfull_core::RunId { nonce: w.id().nonce + 1, ..w.id() };
    store.drop_before(other, tick(8000)).expect("another run");
    assert_eq!(
        seen(&w, id).dropped().map(|d| d.items.end),
        Some(first),
        "another run's drop takes nothing of this one"
    );
}

/// A chunk read before its piece went is read on; one read after says that it is not held.
#[test]
fn a_chunk_taken_outlives_its_piece() {
    let (store, mut w) = begin_at(64 * BOUND);
    w.add_events_track(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)).expect("track");
    let (id, cache) = (
        eventfull_store::describe::track_def_id(&common::track(1, 1, "ev", "a", EventsDef::INSTANTS)),
        cache(),
    );
    for i in 0..8000 {
        w.push(1, tick(i), tick(i), 0, &noise(i)).expect("push");
    }
    let sealed = seen(&w, id).sealed;
    let place = sealed.iter().next().expect("a chunk").clone();
    let chunk = SealedChunk::read(&cache, id, &place).expect("held");
    let bytes = chunk.item(3).expect("its fourth item");
    assert_eq!((chunk.starts()[3], &bytes[..]), (tick(3).0, &noise(3)[..]));
    assert!(chunk.item(place.count as usize).is_none(), "past its last");
    store.drop_before(w.id(), tick(7000)).expect("dropped");
    assert_eq!(&bytes[..], &noise(3)[..], "held apart");
    let gone = SealedChunk::read(&cache, id, &place);
    assert!(matches!(gone, Err(StoreError::NoLongerHeld { .. })), "{gone:?}");
}
