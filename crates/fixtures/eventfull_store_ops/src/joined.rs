//! The joined reads of a track ([JoinedReads]) compared with the timeline's read of its run.

use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChunkChecks, JoinedReads, LateRead, Segment, Store, StoreError};
use eventfull_time::{Tick, TickSpan};

/// An item as both reads give it: its run, its ordinal there, start, end, flags and payload.
type Named = (RunId, u64, i64, i64, u32, Vec<u8>);

/// Ticks a pixel the segments are asked at.
const WINDOWS: [u64; 6] = [0, 1, 5, 32, 200, 5000];

macro_rules! same {
    ($what:expr, $got:expr, $want:expr) => {
        match ($got, $want) {
            (got, want) if got != want => return Ok(Some(format!("{}: {got:?} instead of {want:?}", $what))),
            _ => {}
        }
    };
}

/// Compare every joined read of `track` of run `run` with `want`, the timeline's items of the run in its order; what differs.
///
/// A run being written is read from its snapshot, a closed one from its files.
pub(crate) fn differs(store: &Store, run: RunId, track: TrackId, want: &[Named]) -> Result<Option<String>, StoreError> {
    let snapshot = store.snapshot()?;
    if let Some(t) = snapshot.runs.get(&run).and_then(|r| r.tracks.get(&track)) {
        let late = store.late(run, track, LateRead::Whole)?;
        let reads = |checks| Ok(JoinedReads::new(run, t.reads(Arc::clone(store.cache()))?.with_checks(checks), late.clone()));
        return compare(&reads, want);
    }
    let joined = store.read_joined(run)?;
    let late = store.late(run, track, LateRead::Whole)?;
    let chain = joined.run().chain_of(track);
    if chain.event_reads(track)?.is_empty() && want.is_empty() {
        return Ok(None);
    }
    same!("the length of the run's own read", joined.events(track)?.len(), want.len() as u64);
    let reads = |checks| Ok(JoinedReads::new(run, chain.event_reads(track)?.with_checks(checks), late.clone()));
    compare(&reads, want)
}

/// The joined reads of one track, made with some checks.
type Make<'m, 'r> = &'m dyn Fn(ChunkChecks) -> Result<JoinedReads<'r>, StoreError>;

/// An item's times by its place.
type Placed = (u64, i64, i64, u32);

fn compare(make: Make<'_, '_>, want: &[Named]) -> Result<Option<String>, StoreError> {
    let reads = make(ChunkChecks::Strict)?;
    let times: Vec<Placed> = (0..).zip(want).map(|(p, w)| (p, w.2, w.3, w.4)).collect();
    if let Some(why) = compare_walks(&reads, want)? {
        return Ok(Some(why));
    }
    if let Some(why) = compare_items(&reads, want)? {
        return Ok(Some(why));
    }
    if let Some(why) = compare_bounds(&reads, &times)? {
        return Ok(Some(why));
    }
    for r in ranges(reads.end()) {
        if let Some(why) = compare_places(&reads, r, &times)? {
            return Ok(Some(why));
        }
    }
    compare_ticks(make, &times)
}

/// The number of items, and all of them walked either way.
fn compare_walks(reads: &JoinedReads<'_>, want: &[Named]) -> Result<Option<String>, StoreError> {
    let end = reads.end();
    same!("the end", end, want.len() as u64);
    same!("the length", reads.len(), want.len() as u64);
    let named = |i: Result<eventfull_store::EventItem, StoreError>| -> Result<Named, StoreError> {
        let i = i?;
        let (run, ordinal) = reads.item(i.ordinal)?.unwrap_or((reads.run(), u64::MAX));
        Ok((run, ordinal, i.start, i.end, i.flags, i.payload))
    };
    let forward: Vec<Named> = reads.iter_items(0..end)?.map(named).collect::<Result<_, _>>()?;
    same!("items", &forward[..], want);
    let mut back: Vec<Named> = reads.iter_items(0..end)?.rev().map(named).collect::<Result<_, _>>()?;
    back.reverse();
    same!("items from the back", &back[..], want);
    Ok(None)
}

/// Every item by its place.
fn compare_items(reads: &JoinedReads<'_>, want: &[Named]) -> Result<Option<String>, StoreError> {
    let end = reads.end();
    for (p, w) in (0u64..).zip(want) {
        same!("a name", reads.item(p)?, Some((w.0, w.1)));
        same!("a place", reads.place_of(w.0, w.1)?, Some(p));
        same!("times", reads.times(p)?.map(|t| (t.ordinal, t.start, t.end, t.flags)), Some((p, w.2, w.3, w.4)));
        same!("a start", reads.start(p)?, Some(w.2));
        same!("a payload", reads.with_payload(p, <[u8]>::to_vec)?.as_ref(), Some(&w.5));
        same!("an item", reads.get(p)?.map(|i| (i.ordinal, i.payload)), Some((p, w.5.clone())));
        let own = reads.own();
        if w.0 == reads.run() {
            same!("a place of the run's own", reads.own_place(w.1)?, p);
            same!("the run's ordinals", reads.own_ordinals(p..p + 1)?, w.1..w.1 + 1);
        }
        same!("an edge within", reads.leaf_edge(p)? <= end && own.end_ordinal() <= end, true);
    }
    same!("no item past the end", reads.times(end)?, None);
    same!("no name past the end", reads.item(end)?, None);
    Ok(None)
}

/// What starts before each item's tick, at it, and just after.
fn compare_bounds(reads: &JoinedReads<'_>, times: &[Placed]) -> Result<Option<String>, StoreError> {
    for w in times {
        for t in [w.1.saturating_sub(1), w.1, w.1 + 1] {
            same!("a lower bound", reads.lower_bound(t)?, times.partition_point(|x| x.1 < t) as u64);
            let last = times.partition_point(|x| x.1 <= t).checked_sub(1).map(|x| x as u64);
            same!("the last at", reads.last_at_or_before(t)?, last);
        }
    }
    Ok(None)
}

/// Counts and segments of stretches of time.
fn compare_ticks(make: Make<'_, '_>, times: &[Placed]) -> Result<Option<String>, StoreError> {
    let reads = make(ChunkChecks::Strict)?;
    let (first, last) = (times.first().map_or(0, |t| t.1), times.iter().map(|t| t.2).max().unwrap_or(0));
    let step = (last - first) / 5 + 1;
    let ticks: Vec<TickSpan> = (0..6)
        .flat_map(|a| (a..7).map(move |b| (first - 1 + a * step, first - 1 + b * step)))
        .chain(times.iter().take(4).map(|t| (t.1, t.1)))
        .filter_map(|(a, b)| TickSpan::new(Tick(a), Tick(b)))
        .collect();
    for span in &ticks {
        let inside = |t: i64| {
            if span.is_instant() {
                t == span.start().0
            } else {
                span.start().0 <= t && t < span.end().0
            }
        };
        let n = times.iter().filter(|t| inside(t.1)).count() as u64;
        same!(format!("a count in {span:?}"), reads.count(*span)?.items, n);
        same!(
            format!("places of {span:?}"),
            {
                let r = reads.places(*span)?;
                r.end - r.start
            },
            n
        );
    }
    for checks in [ChunkChecks::Strict, ChunkChecks::Overview] {
        let reads = make(checks)?;
        for (span, window) in ticks.iter().flat_map(|s| WINDOWS.iter().map(move |w| (*s, *w))) {
            if let Some(why) = compare_segments(&reads, span, window, times)? {
                return Ok(Some(format!("{checks:?} segments of {span:?} at {window}: {why}")));
            }
        }
    }
    Ok(None)
}

/// A few ranges of places below `end`, the ends of a run's chunks among them.
fn ranges(end: u64) -> impl Iterator<Item = Range<u64>> {
    let step = (end / 6).max(1);
    let edges = move || (0..=end).step_by(usize::try_from(step).unwrap_or(1)).chain([end]);
    edges().flat_map(move |a| edges().filter(move |b| *b >= a).map(move |b| a..b))
}

fn compare_places(reads: &JoinedReads<'_>, r: Range<u64>, times: &[Placed]) -> Result<Option<String>, StoreError> {
    let slice = |r: &Range<u64>| times.iter().filter(|t| r.contains(&t.0)).copied().collect::<Vec<_>>();
    let want = slice(&r);
    let flat = |t: eventfull_store::ItemTimes| (t.ordinal, t.start, t.end, t.flags);
    let got: Vec<_> = reads.iter_times(r.clone())?.map(|t| t.map(flat)).collect::<Result<_, _>>()?;
    same!(format!("times of {r:?}"), &got, &want);
    // a walk from both ends that meets in the middle
    let (mut walk, mut front, mut back) = (reads.iter_times(r.clone())?, Vec::new(), Vec::new());
    while let Some(t) = walk.next() {
        front.push(flat(t?));
        let Some(t) = walk.next_back() else { break };
        back.push(flat(t?));
    }
    front.extend(back.into_iter().rev());
    same!(format!("times of {r:?} from both ends"), &front, &want);
    for from_back in [false, true] {
        let mut got = Vec::new();
        reads.scan(r.clone(), from_back, |b| {
            let batch = (b.first..).zip(b.starts.iter().zip(b.ends).zip(b.flags)).map(|(o, ((s, e), f))| (o, *s, *e, *f));
            if from_back {
                got.splice(0..0, batch);
            } else {
                got.extend(batch);
            }
            ControlFlow::Continue(())
        })?;
        same!(format!("a scan of {r:?}, from the back {from_back}"), &got, &want);
    }
    let node = want
        .first()
        .zip(want.last())
        .map(|(a, b)| (a.1, b.1, want.iter().fold(0, |f, t| f | t.3), want.iter().map(|t| t.2).max().unwrap_or(i64::MIN)));
    let read = reads.node(r.clone())?;
    same!(
        format!("the summary of {r:?}"),
        read.map(|s| (s.first_start, s.last_start, s.flags, s.latest_end)),
        node
    );
    let read = reads.node_extent(r.clone())?;
    same!(
        format!("the extent of {r:?}"),
        read.map(|s| (s.first_start, s.last_start, s.latest_end)),
        node.map(|n| (n.0, n.1, n.3))
    );
    same!(format!("items held in {r:?}"), reads.held_between(r.start, r.end)?, want.len() as u64);
    Ok(None)
}

/// Every item that starts in `span` or reaches into it lies in one segment, and each segment says what its items are.
fn compare_segments(reads: &JoinedReads<'_>, span: TickSpan, window: u64, times: &[Placed]) -> Result<Option<String>, StoreError> {
    let segments: Vec<Segment> = reads.segments(span, window)?.collect::<Result<_, _>>()?;
    let (from, to) = (span.start().0, span.end().0);
    let starts_in = |t: i64| if span.is_instant() { t == from } else { from <= t && t < to };
    let reaches = |t: &Placed| t.1 < from && t.2 > from;
    let mut given = vec![0u32; times.len()];
    for s in &segments {
        let r = s.ordinals();
        // an item too long for the group it starts in is given alone beside it: the group's count leaves it out
        let alone = |p: u64| segments.iter().any(|x| matches!(x, Segment::Single { ordinal, .. } if *ordinal == p) && x != s);
        let items: Vec<_> = times.iter().filter(|t| r.contains(&t.0) && (r.end - r.start == 1 || !alone(t.0))).collect();
        same!(format!("the count of {s:?}"), items.len() as u64, s.count());
        same!(format!("the start of {s:?}"), items.first().map(|t| t.1), Some(s.start()));
        same!(format!("the end of {s:?}"), items.iter().map(|t| t.2).max(), Some(s.end()));
        same!(
            format!("the flags of {s:?}"),
            Some(items.iter().fold(0, |f, t| f | t.3)),
            s.flags().or_else(|| Some(items.iter().fold(0, |f, t| f | t.3)))
        );
        // a chunk known by its entry alone that holds nothing of the range is given whole
        if s.count() > 1 && !matches!(s, Segment::Entries { .. }) {
            let wide = i128::from(s.end()) - i128::from(s.start());
            same!(format!("a segment of several under a window: {s:?}"), wide < i128::from(window.max(1)), true);
        }
        for t in items {
            if let Some(n) = usize::try_from(t.0).ok().and_then(|p| given.get_mut(p)) {
                *n += 1;
            }
        }
    }
    for (t, n) in times.iter().zip(&given) {
        let shown = starts_in(t.1) || reaches(t);
        // zoomed out, a segment at an end of the range is a whole block
        let may_show = reads.own().checks() == ChunkChecks::Overview;
        let fits = if shown { *n == 1 } else { *n == 0 || (may_show && *n == 1) };
        same!(format!("times {t:?} is given: {n} in {segments:?}"), fits, true);
    }
    let starts: Vec<i64> = segments.iter().map(Segment::start).filter(|s| *s >= from).collect();
    same!(format!("segments in order: {segments:?}"), starts.is_sorted(), true);
    Ok(None)
}
