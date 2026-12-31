//! An event lane over a track's layers: a track written a run per chunk draws the items of every run, numbered on from
//! one layer to the next, and a layer cut to part of its run draws only the items starting in its ticks.

use eventfull_core::RunId;
use eventfull_samples::store::{CHUNK, SampleStore};
use eventfull_store::{HeldRun, JoinedReads, TimelineTrack};
use eventfull_time::{Clock, Tick, TickSpan};
use eventfull_view::Texts;
use eventfull_view::events::{self, BinCache, CountScale, EventLane, EventLaneInput, EventLayer, EventLayers, GroupGlyph};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::{LINE_PX, axis, plain, width};

/// Chunks of the track, and items in each.
const CHUNKS: u32 = 4;
const PER_CHUNK: u32 = 1000;

/// The runs owning the track's ticks, in order, each with its owned span.
pub(crate) fn owners(t: &TimelineTrack) -> Vec<(RunId, TickSpan)> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered");
    t.coverage(every).into_iter().filter_map(|c| Some((c.owner?.run, c.span))).collect()
}

/// Each run of `owned` opened.
pub(crate) fn held(s: &SampleStore, owned: &[(RunId, TickSpan)]) -> Vec<HeldRun> {
    owned.iter().map(|(run, _)| s.store.read_run(*run).expect("the run reads")).collect()
}

/// The reads of track `t` in `run`.
pub(crate) fn reads_of<'r>(run: &'r HeldRun, t: &TimelineTrack) -> JoinedReads<'r> {
    eventfull_store::JoinedReads::alone(&run, t.id).expect("event reads")
}

/// The lane of `layers` over `a`, its glyphs' items counted; and what a warm frame allocates.
fn lane(layers: &[EventLayer<'_>], a: &TimeAxis, clock: &Clock, bins: &mut [BinCache]) -> (EventLane, u64) {
    let flags = plain();
    let look = |o: u64, _: u32, out: &mut Texts| {
        out.list_fmt(format_args!("item {o}"));
    };
    let input = EventLaneInput {
        axis: a,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let mut out = EventLane::default();
    events::layout_layers_into(layers, &input, bins, &mut out).expect("a lane");
    let first = out.clone();
    let before = crate::alloc::count();
    events::layout_layers_into(layers, &input, bins, &mut out).expect("a lane");
    let warm = crate::alloc::count() - before;
    assert_eq!(out, first, "the same lane again");
    (out, warm)
}

/// The items `lane`'s glyphs stand for.
fn drawn(lane: &EventLane) -> u64 {
    lane.marks.iter().take(lane.errors_from).map(|m| m.count).sum()
}

fn chunked() -> (SampleStore, std::sync::Arc<TimelineTrack>) {
    let s = SampleStore::new(5).expect("a store");
    let id = s.chunk_events("pass.items", CHUNKS, PER_CHUNK).expect("chunk runs");
    let t = s.store.timeline().expect("timeline").track(id).expect("the track");
    (s, t)
}

#[test]
fn a_track_of_chunk_runs_draws_every_runs_items() {
    let (s, t) = chunked();
    let owned = owners(&t);
    assert_eq!(owned.len(), CHUNKS as usize, "a layer per chunk");
    let runs = held(&s, &owned);
    let layers: Vec<EventLayer<'_>> = owned
        .iter()
        .zip(&runs)
        .map(|((_, span), run)| EventLayer::new(reads_of(run, &t), span.start().0, Some(span.end().0)).expect("a layer"))
        .collect();
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let all = u64::from(CHUNKS * PER_CHUNK);
    // zoomed out, through the bins; then the store's segments; then items alone across a chunk's edge
    let mut bins: Vec<BinCache> = (0..layers.len()).map(|_| BinCache::default()).collect();
    for (bins, name) in [(&mut bins[..], "bins"), (&mut [][..], "segments")] {
        let (whole, warm) = lane(&layers, &axis(&clock, 0.0, f64::from(CHUNKS), 1320.0), &clock, bins);
        assert_eq!(drawn(&whole), all, "every run's items drawn from {name}");
        assert_eq!(warm, 0, "a warm frame allocates nothing, {name}");
    }
    let (edge, _) = lane(&layers, &axis(&clock, 0.99, 0.02, 1320.0), &clock, &mut []);
    let ordinals: Vec<u64> = edge.marks.iter().take(edge.errors_from).flat_map(|m| m.ordinals.clone()).collect();
    assert!(
        ordinals.iter().zip(ordinals.iter().skip(1)).all(|(a, b)| *b == a + 1),
        "ordinals go on across the edge: {ordinals:?}"
    );
    let per = u64::from(PER_CHUNK);
    assert!(
        ordinals.contains(&(per - 1)) && ordinals.contains(&per),
        "the last of chunk 0, the first of chunk 1"
    );
    let reads = EventLayers::from(&layers);
    let t1 = reads.times(per).expect("reads").expect("an item");
    assert_eq!((t1.ordinal, t1.start), (per, CHUNK.0), "the lane's ordinal of chunk 1's first item");
    assert_eq!(reads.end_ordinal(), all);
    assert_eq!(reads.lower_bound(CHUNK.0).expect("reads"), per);
}

#[test]
fn a_layer_cut_short_draws_the_items_starting_in_its_ticks() {
    let (s, t) = chunked();
    let owned = owners(&t);
    let first = owned.get(..1).expect("chunk 0");
    let span = first.first().expect("chunk 0").1;
    let runs = held(&s, first);
    let run = runs.first().expect("chunk 0's run");
    let half = span.start().0 + CHUNK.0 / 2;
    let layers = [EventLayer::new(reads_of(run, &t), span.start().0, Some(half)).expect("a layer")];
    assert!(layers.iter().all(|l| !l.whole()), "half its run's items");
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let (whole, _) = lane(&layers, &axis(&clock, 0.0, 1.0, 1320.0), &clock, &mut []);
    assert_eq!(drawn(&whole), u64::from(PER_CHUNK / 2), "the items before the cut");
}

#[test]
fn a_layer_cut_inside_leaf_blocks_draws_only_its_items_zoomed_out() {
    // zoomed out, the store's segments are whole leaf blocks of 2048 items, reaching over both cuts
    const ITEMS: u32 = 16_384;
    const FROM: u64 = 1_000;
    const TO: u64 = 5_000;
    let s = SampleStore::new(5).expect("a store");
    let id = s.chunk_events("dense.items", 1, ITEMS).expect("a chunk run");
    let t = s.store.timeline().expect("timeline").track(id).expect("the track");
    let runs = held(&s, &owners(&t));
    let run = runs.first().expect("the run");
    let step = CHUNK.0 / i64::from(ITEMS);
    let tick = |o: u64| i64::try_from(o).expect("an ordinal") * step;
    let layers = [EventLayer::new(reads_of(run, &t), tick(FROM), Some(tick(TO))).expect("a layer")];
    let clock = eventfull_samples::ns_clock().expect("a clock");
    for span in [10_000.0, 1.0] {
        let (lane, _) = lane(&layers, &axis(&clock, 0.0, span, 1320.0), &clock, &mut []);
        assert_eq!(drawn(&lane), TO - FROM, "the items between the cuts, {span} s shown");
        let marks = || lane.marks.iter().take(lane.errors_from);
        let shown = (marks().map(|m| m.ordinals.start).min(), marks().map(|m| m.ordinals.end).max());
        assert_eq!(shown, (Some(FROM), Some(TO)), "the layer's ordinals alone, {span} s shown");
    }
}
