//! Lookups of an events track's paged directory answer from its groups' facts, the page rows', where those say enough
//! (TL-98): segments, counts and nodes are the same as those of the walk that opens each group it reaches
//! ([walk_groups]), over bursty, periodic and spans-with-gaps data, chunks of one count and of many, with a damaged
//! chunk and with a lost stretch of the file.

use eventfull_core::{Ends, EventsDef};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;

use super::tests::{def, from_bytes, project_file, record};
use crate::project::unit_projects::Alone;
use crate::read::paged_dir::walk_groups;
use crate::{ChainReader, ChunkChecks, PieceBytes};
use crate::{CloseAs, ReadMode, RunOptions, Segment, StoreError};

/// Items as (start, end, flags).
type Items = Vec<(i64, i64, u32)>;

/// The items of `w`, flags on about one in 13.
fn items_of(w: &eventfull_datagen::Workload) -> Items {
    let ends = w.ends.clone().unwrap_or_else(|| w.starts.clone());
    let flag = |i: usize| if i % 13 == 5 { 1 << (i % 7) } else { 0 };
    w.starts.iter().zip(ends).enumerate().map(|(i, (s, e))| (*s, e, flag(i))).collect()
}

/// The track's definition: instants, or spans.
fn def_of(spans: bool) -> ww_tape::TrackDefOwned {
    let mut d = def();
    if spans {
        d.kind = ww_tape::TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true });
    }
    d
}

/// The project file's bytes of a closed run of `items` on a track of `def`, in chunks of `chunk_items`, or cut by payload bytes too
/// where `varied` (payloads of 0 to 40 bytes), pieces cut every `per_piece` chunks.
fn written(items: &Items, def: &ww_tape::TrackDefOwned, chunk_items: u32, varied: bool, per_piece: u64) -> Vec<u8> {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk_items;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(per_piece);
    if varied {
        o.chunk_bytes = 600;
    }
    let mut w = Alone::begin(root.path(), &record(), o);
    let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(def).expect("track");
    let payload = [7u8; 40];
    for (i, (s, e, f)) in items.iter().enumerate() {
        let len = if varied { i * 7919 % 41 } else { 2 };
        ev.push(Tick(*s), Tick(*e), *f, payload.get(..len).expect("within")).expect("push");
    }
    drop(ev);
    w.close(CloseAs::Closed);
    std::fs::read(project_file(root.path())).expect("the project file")
}

/// What a look answers: each segment, count or node, or its error.
type Answers = Vec<Result<String, String>>;

/// The segments and counts of `reads`: zoomed out over the whole track and over parts of it, both checks.
fn look(r: &ChainReader<PieceBytes>, track: eventfull_core::TrackId) -> Answers {
    let mut out = Answers::new();
    let base = match r.event_reads(track) {
        Ok(reads) => reads,
        Err(e) => return vec![Err(format!("{e:?}"))],
    };
    let Some((first, last)) = base.extent() else { return out };
    let ticks = last - first + 1;
    let parts = [(0, 1), (1, 3), (3, 7), (5, 6)];
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        let reads = r.event_reads(track).expect("reads").with_checks(checks);
        for (a, b) in parts {
            let span = TickSpan::new(Tick(first + ticks * a / 8), Tick(first + ticks * b.max(a + 1) / 8)).expect("a span");
            for points in [1600, 97, 20_000] {
                let window = (ticks / points).max(1).cast_unsigned();
                let segs: Result<Vec<Segment>, StoreError> = match reads.segments(span, window) {
                    Ok(s) => s.take(3000).collect(),
                    Err(e) => Err(e),
                };
                out.push(segs.map(|s| format!("{checks:?} {span:?} {window}: {s:?}")).map_err(|e| format!("{e:?}")));
            }
            out.push(reads.count(span).map(|c| format!("{c:?}")).map_err(|e| format!("{e:?}")));
        }
        let end = reads.end_ordinal();
        for (a, b) in [(0, end), (end / 3, end / 2), (end / 2 + 1, end / 2 + 4100)] {
            out.push(reads.node(a..b.min(end)).map(|n| format!("{n:?}")).map_err(|e| format!("{e:?}")));
        }
    }
    out
}

/// The same reads, each from a reader of `bytes` of its own, answering from facts and walking the groups: looks
/// before any chunk is read, after a few items were read and after the whole track was verified.
fn compare(name: &str, bytes: &[u8], mode: ReadMode, track: eventfull_core::TrackId) {
    let steps = |r: &ChainReader<PieceBytes>| {
        let mut all = vec![look(r, track)];
        if let Ok(reads) = r.event_reads(track) {
            let end = reads.end_ordinal();
            for o in [end / 5, end / 2, end - end.min(3)] {
                let _found = reads.get(o);
            }
            all.push(look(r, track));
            let _found = reads.verify(0..end);
            all.push(look(r, track));
        }
        all
    };
    let facts = steps(&from_bytes(vec![bytes.to_vec()], mode).expect("open"));
    let walk = walk_groups(|| steps(&from_bytes(vec![bytes.to_vec()], mode).expect("open")));
    for (k, (f, w)) in facts.iter().zip(&walk).enumerate() {
        for (i, (a, b)) in f.iter().zip(w).enumerate() {
            assert_eq!(a, b, "{name} {mode:?}, step {k}, answer {i}");
        }
        assert_eq!(f.len(), w.len(), "{name}, step {k}");
    }
}

/// Each workload, chunks of one count and of many, intact, with a damaged chunk, and with a stretch of the file
/// zeroed read by a salvage: facts and the walk answer alike. Fails where a lookup answers from facts that don't say
/// it, a gap inside a group or a chunk count that differs.
#[test]
fn lookups_from_facts_answer_as_the_group_walk() {
    let n = 30_000;
    let loads = [
        (eventfull_datagen::bursty(n, 11), false),
        (eventfull_datagen::periodic_gaps(n, 12, eventfull_time::Ticks(1000), 700), false),
        (eventfull_datagen::spans_gaps(n, 13), true),
    ];
    for (load, spans) in loads {
        let items = items_of(&load);
        let track = crate::describe::track_def_id(&def_of(spans));
        for (chunk_items, varied) in [(37, false), (64, true)] {
            let name = format!("{} chunks of {chunk_items}, varied {varied}", load.name);
            let bytes = written(&items, &def_of(spans), chunk_items, varied, 150);
            compare(&name, &bytes, ReadMode::Prefix, track);
            // a chunk in the middle damaged: found by the reads that reach it
            let clean = from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
            let chunks = clean.chunks(track).expect("chunks");
            let c = chunks.get(chunks.len() / 2).copied().expect("chunks");
            let mut hurt = bytes.clone();
            let at = usize::try_from(c.offset + u64::from(c.len) - 20).expect("in memory");
            *hurt.get_mut(at).expect("within the file") ^= 0x10;
            compare(&format!("{name}, damaged"), &hurt, ReadMode::Prefix, track);
            // a stretch zeroed: its chunks lost, the ordinals they held a gap
            let mut lost = bytes.clone();
            let len = lost.len();
            lost.get_mut(len * 2 / 5..len / 2).expect("within the file").fill(0);
            compare(&format!("{name}, lost"), &lost, ReadMode::Salvage, track);
        }
    }
}
