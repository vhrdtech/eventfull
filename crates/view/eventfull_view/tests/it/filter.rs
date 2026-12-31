//! The results of a lane's filter (TL-387): judged in pieces in any order, asked over ranges, for lanes of several runs.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, EventLayers, FlagMasks, FlagTable, Glyph, GroupGlyph};
use eventfull_view::filter::{
    FilterRefused, FilterState, FilteredItems, ItemMatches, ItemMatchesBuilder, ItemPart, JudgeError, LaneFilter, LaneFilterError,
    LaneParts, LateVerdicts, MatchCount, Matches, NoMatch, Numbering, Shading, SpanMatches, SpanMatchesBuilder, Tally, TimePart, Unjudged,
    Verdict,
};
use exact_units::Ratio64;

use crate::events::axis;

fn run(n: u64) -> RunId {
    RunId { record: [7; 16], nonce: n }
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("in order")
}

/// A lane of items of runs `run(1)` and `run(2)`: 100 items of the first, a newer layer covering its last 20, then 50.
fn two_runs(is_live: bool) -> LaneParts {
    let part = |n, own: Range<u64>, lane, is_live| ItemPart {
        run: run(n),
        own,
        late: None,
        lane,
        numbering: Numbering::Kept,
        is_live,
    };
    LaneParts::Items(vec![part(1, 10..80, 10, false), part(2, 1000..1050, 80, is_live)])
}

fn items(judged: Range<u64>, matches: impl IntoIterator<Item = u64>) -> Matches {
    let mut b = ItemMatchesBuilder::new();
    b.judge(judged, matches).expect("a piece");
    b.snapshot().into()
}

/// `filter` over the items of `parts`, none of which came late.
fn on<'a>(parts: &'a LaneParts, filter: &'a LaneFilter, late: &'a LateVerdicts) -> FilteredItems<'a, 'a> {
    FilteredItems { layers: EventLayers::Many(&[]), parts, filter, late }
}

fn verdict(parts: &LaneParts, filter: &LaneFilter, items: &Range<u64>) -> Verdict {
    on(parts, filter, &LateVerdicts::default()).verdict(items)
}

fn match_from(parts: &LaneParts, filter: &LaneFilter, from: u64) -> Option<u64> {
    on(parts, filter, &LateVerdicts::default()).match_from(from).expect("no read")
}

fn match_before(parts: &LaneParts, filter: &LaneFilter, to: u64) -> Option<u64> {
    on(parts, filter, &LateVerdicts::default()).match_before(to).expect("no read")
}

/// A lane counts and stops at what it shows alone: not at a match a newer layer covers.
#[test]
fn covered_items_are_not_counted_and_never_a_stop() {
    let parts = two_runs(false);
    let f = LaneFilter::new([(run(1), items(0..100, [5, 20, 90])), (run(2), items(1000..1100, [1003, 1070]))]).expect("two runs");
    let tally = Tally { matches: 2, judged: 120, unread: 0 };
    assert_eq!(
        parts.state(&f, &LateVerdicts::default()),
        FilterState::Shown(MatchCount::Items { tally, shown: 120, is_renumbered: false, is_final: true })
    );
    assert_eq!([0, 20, 21, 84].map(|o| match_from(&parts, &f, o)), [Some(20), Some(20), Some(83), None]);
    assert_eq!([200, 83, 20].map(|o| match_before(&parts, &f, o)), [Some(83), Some(20), None]);
    assert_eq!(verdict(&parts, &f, &(21..83)), Verdict::NoMatch);
    assert_eq!(verdict(&parts, &f, &(70..90)), Verdict::Match);
}

/// A run without a result is not judged; a run still written keeps the count from being final, all judged or not.
#[test]
fn a_count_is_final_only_when_all_is_judged_and_closed() {
    let first = LaneFilter::of(run(1), items(0..100, [20]).clone());
    let is_final = |parts: &LaneParts, f: &LaneFilter| match parts.state(f, &LateVerdicts::default()) {
        FilterState::Shown(c) => c.is_final(),
        FilterState::Refused(why) => panic!("{why}"),
    };
    assert!(!is_final(&two_runs(false), &first));
    assert_eq!(verdict(&two_runs(false), &first, &(21..81)), Verdict::NotJudged);
    let both = LaneFilter::new([(run(1), items(0..100, [20])), (run(2), items(1000..1050, []))]).expect("two runs");
    assert!(is_final(&two_runs(false), &both));
    assert!(!is_final(&two_runs(true), &both), "a live track is never final");
}

/// A result of the other form, or on a lane that takes none, is refused by name.
#[test]
fn a_wrong_form_is_refused() {
    let spans = LaneFilter::of(run(1), SpanMatches::default());
    let named = LaneFilter::of(run(1), ItemMatches::default());
    assert_eq!(
        two_runs(false).state(&spans, &LateVerdicts::default()),
        FilterState::Refused(FilterRefused::NeedsItems)
    );
    assert_eq!(
        LaneParts::Time(Vec::new()).state(&named, &LateVerdicts::default()),
        FilterState::Refused(FilterRefused::NeedsSpans)
    );
    assert_eq!(
        LaneParts::None.state(&named, &LateVerdicts::default()),
        FilterState::Refused(FilterRefused::NotFilterable)
    );
    let twice = LaneFilter::new([(run(1), items(0..1, [])), (run(1), items(0..1, []))]);
    assert_eq!(twice, Err(LaneFilterError::Twice(run(1))));
}

fn time_part(shown: TickSpan) -> TimePart {
    TimePart {
        run: run(1),
        shown,
        place: None,
        rate: Some(Ratio64::new(1000, 1).expect("a rate")),
        is_live: false,
    }
}

/// A stretch judged in two adjoining pieces counts once and is one stop; the time judged counts in full.
#[test]
fn adjoining_pieces_make_one_stretch() {
    let mut b = SpanMatchesBuilder::new();
    b.judge(span(500, 1000), [span(500, 600), span(800, 810)]).expect("a piece");
    b.judge(span(0, 500), [span(400, 500)]).expect("a piece");
    let f = LaneFilter::of(run(1), b.snapshot());
    let parts = LaneParts::Time(vec![time_part(span(0, 1000))]);
    let judged = std::time::Duration::from_secs(1);
    assert_eq!(
        parts.state(&f, &LateVerdicts::default()),
        FilterState::Shown(MatchCount::Stretches { matches: 2, judged, is_final: true })
    );
    let after = [0, 399, 400, 550, 800].map(|t| parts.stretch_after(&f, Tick(t)).map(|t| t.0));
    assert_eq!(after, [Some(400), Some(400), Some(800), Some(800), None]);
    let before = [1000, 800, 450, 400].map(|t| parts.stretch_before(&f, Tick(t)).map(|t| t.0));
    assert_eq!(before, [Some(800), Some(400), Some(400), None]);
}

/// Along the axis: a match keeps its points, one of a single tick at least three; the rest is dimmed, or not judged.
#[test]
fn shades_leave_the_matches_as_they_are() {
    let clock = crate::events_through::ns(eventfull_time::ClockKey(1), "t");
    let ticks = clock.ticks_per_second().expect("a clock of time").parts();
    let per_s = i64::try_from(ticks.0 / ticks.1).expect("whole");
    let ax = axis(&clock, 0.0, 1.0, 1000.0);
    let at = |ms: i64| ms * (per_s / 1000);
    let mut b = SpanMatchesBuilder::new();
    b.judge(span(at(0), at(600)), [span(at(100), at(200)), span(at(400), at(400) + 1)])
        .expect("a piece");
    let f = LaneFilter::of(run(1), b.snapshot());
    let parts = LaneParts::Time(vec![time_part(span(at(0), at(800)))]);
    let shades = parts.shades(&f, &ax, (&clock, None));
    let seen: Vec<_> = shades.iter().map(|s| (s.along0.round(), s.along1.round(), s.verdict)).collect();
    use Verdict::{NoMatch, NotJudged};
    assert_eq!(
        seen,
        [
            (0.0, 100.0, NoMatch),
            (200.0, 399.0, NoMatch),
            (402.0, 600.0, NoMatch),
            (600.0, 800.0, NotJudged)
        ]
    );
}

/// States numbered by tick: a put at an earlier tick or a trim is told, by the builder and by the snapshot; a put after
/// the newest moves nothing.
#[test]
fn states_numbered_anew_are_told() {
    let start = |ticks: &[i64], o: u64| ticks.get(usize::try_from(o).expect("few")).copied().map(Tick);
    let was = [10, 20, 30, 40, 50];
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(2..4, ([3], []), |o| start(&was, o)).expect("a piece");
    b.judge_states(0..2, ([], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();
    let is_kept = |ticks: &[i64]| m.is_numbered_as(|o| start(ticks, o)).expect("starts");
    assert!(is_kept(&was));
    assert!(is_kept(&[10, 20, 30, 40, 50, 60]), "a put after the newest");
    assert!(!is_kept(&[10, 20, 25, 30, 40, 50]), "a put in between");
    assert!(!is_kept(&[20, 30, 40, 50]), "a trim");
    assert!(!is_kept(&[20, 25, 30, 40, 50]), "a trim and a put that cancel out in number");
    let late = [10, 15, 20, 30, 40, 50];
    assert_eq!(b.judge_states(4..6, ([], []), |o| start(&late, o)), Err(JudgeError::Renumbered));
}

/// Two states at the newest tick: a put between the older ones moves the second into the place of the first and leaves
/// the last judged at the same start, and is told all the same.
#[test]
fn a_put_before_two_states_of_one_tick_is_told() {
    let start = |ticks: &[i64], o: u64| ticks.get(usize::try_from(o).expect("few")).copied().map(Tick);
    let was = [10, 30, 30];
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(0..3, ([1], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();
    assert_eq!(m.is_numbered_as(|o| start(&was, o)), Some(true));
    assert_eq!(m.is_numbered_as(|o| start(&[10, 20, 30, 30], o)), Some(false));
    assert_eq!(m.is_numbered_as(|o| start(&[10, 30, 30, 30], o)), Some(true), "a third there comes after them");
}

/// The store itself: a put at the tick of an item judged keeps that item and comes after it, so its number and its
/// value hold; the items after that tick move, which the result tells.
#[test]
fn a_put_at_the_tick_of_a_judged_state_replaces_nothing() {
    let s = SampleStore::short(1).expect("a store");
    let (mut w, d) = s.begin_states("mode", 0).expect("a run");
    let run = w.id();
    let mut e = w.add_events_track(&d).expect("a track");
    for (t, p) in [(10, b"a"), (20, b"b"), (30, b"c")] {
        e.push(Tick(t), Tick(t), 0, p).expect("a state");
    }
    let now = || {
        let snap = s.store.snapshot().expect("a snapshot");
        let track = eventfull_store::describe::track_def_id(&d);
        let live = snap.runs.get(&run).and_then(|r| r.tracks.get(&track)).expect("the live track");
        let reads = live.reads(Arc::clone(s.store.cache())).expect("reads");
        (0..reads.end_ordinal())
            .map(|o| {
                let value = reads.with_payload(o, <[u8]>::to_vec).expect("read").expect("a payload");
                (reads.start(o).expect("read").expect("a start"), value)
            })
            .collect::<Vec<_>>()
    };
    let start = |items: &[(i64, Vec<u8>)], o: u64| items.get(usize::try_from(o).expect("few")).map(|(t, _)| Tick(*t));
    let was = now();
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(0..3, ([2], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();

    e.push(Tick(30), Tick(30), 0, b"d").expect("a put at the newest tick");
    let newest = now();
    assert_eq!(newest.get(..3), Some(&was[..]), "the items judged are as they were");
    assert_eq!(newest.get(3), Some(&(30, b"d".to_vec())));
    assert_eq!(m.is_numbered_as(|o| start(&newest, o)), Some(true));
    assert_eq!(m.verdict(&(3..4)), Verdict::NotJudged, "the put is an item of its own");

    e.push(Tick(20), Tick(20), 0, b"e").expect("a put at an earlier tick");
    let earlier = now();
    assert_eq!(earlier.get(2), Some(&(20, b"e".to_vec())));
    assert_eq!(m.is_numbered_as(|o| start(&earlier, o)), Some(false), "the later items moved");
}

/// A run of states numbered anew counts as not judged and the count says so; a result without starts is refused.
#[test]
fn a_lane_of_moved_states_is_not_judged() {
    let lane = |numbering| {
        LaneParts::Items(vec![ItemPart {
            run: run(1),
            own: 0..10,
            late: None,
            lane: 0,
            numbering,
            is_live: false,
        }])
    };
    let f = LaneFilter::of(run(1), items(0..10, [4]));
    let tally = Tally::default();
    let count = MatchCount::Items { tally, shown: 10, is_renumbered: true, is_final: false };
    assert_eq!(lane(Numbering::Moved).state(&f, &LateVerdicts::default()), FilterState::Shown(count));
    assert_eq!(verdict(&lane(Numbering::Moved), &f, &(4..5)), Verdict::NotJudged);
    assert_eq!(match_from(&lane(Numbering::Moved), &f, 0), None);
    assert_eq!(
        lane(Numbering::Unknown).state(&f, &LateVerdicts::default()),
        FilterState::Refused(FilterRefused::NeedsStarts)
    );
}

/// Open items numbered anew are not judged; what was final before them stands.
#[test]
fn open_items_that_moved_leave_the_final_ones_judged() {
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..6, [4]).expect("final items");
    let start_of = |o: u64| i64::try_from(o).ok().map(Tick);
    b.judge_open(6..10, ([8], []), start_of).expect("open items");
    let f = LaneFilter::of(run(1), b.snapshot());
    let lane = |numbering| {
        LaneParts::Items(vec![ItemPart {
            run: run(1),
            own: 0..10,
            late: None,
            lane: 0,
            numbering,
            is_live: true,
        }])
    };
    assert_eq!(
        [4..5, 6..8, 8..9].map(|o| verdict(&lane(Numbering::Kept), &f, &o)),
        [Verdict::Match, Verdict::NoMatch, Verdict::Match]
    );
    let moved = lane(Numbering::Moved);
    assert_eq!(
        [4..5, 6..8, 8..9].map(|o| verdict(&moved, &f, &o)),
        [Verdict::Match, Verdict::NotJudged, Verdict::NotJudged]
    );
    let tally = Tally { matches: 1, judged: 6, unread: 0 };
    let count = MatchCount::Items { tally, shown: 10, is_renumbered: false, is_final: false };
    assert_eq!(
        moved.state(&f, &LateVerdicts::default()),
        FilterState::Shown(count),
        "the run need not be judged again"
    );
}

/// The reason of a step that goes nowhere says how much is not judged yet: what a disabled button and a host are told.
#[test]
fn a_reason_says_what_is_not_judged() {
    use eventfull_view::Direction::{Backward, Forward};
    let said = |dir, left| NoMatch::NoneFound(dir, left).to_string();
    assert_eq!(said(Forward, Unjudged::None), "No next match on this lane");
    assert_eq!(said(Backward, Unjudged::Items(1)), "No previous match on this lane so far: 1 item not judged yet");
    assert_eq!(said(Forward, Unjudged::Time), "No next match on this lane so far: some of the time not judged yet");
    assert_eq!(NoMatch::Refused(FilterRefused::DrawnOver).to_string(), FilterRefused::DrawnOver.to_string());
}

/// Items of the long track, 1 us apart, and the one that matches.
const MANY: u64 = 10_000_000;
const RARE: u64 = 7_654_321;

/// One match among ten million items shows zoomed out: its group and one bar of it (two where bars share their items)
/// are bright, every other dimmed; and it is the only stop.
#[test]
fn one_match_among_ten_million_items_shows_zoomed_out() {
    let mut live = eventfull_samples::LiveEvents::new(eventfull_samples::ns_clock().expect("clock"), "many").expect("a track");
    for i in 0..MANY.cast_signed() {
        let at = Tick(i * 1000);
        live.push(&eventfull_samples::Item { start: at, end: at, flags: 0, payload: Vec::new() })
            .expect("pushed");
    }
    let reads = live.reads().expect("reads");
    let axis = axis(live.clock(), 0.0, 10.0, 2000.0);
    let flags = FlagTable::named(&[], FlagMasks { error: 0, warning: 0 }).expect("no flags");
    let input = EventLaneInput {
        axis: &axis,
        clock: live.clock(),
        map: None,
        orientation: eventfull_view::Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|_: &str| 0.0,
        line_px: 12.0,
        look: &|_: u64, _: u32, _: &mut eventfull_view::Texts| {},
        shown_at: None,
        explain: false,
        rows: None,
    };
    let lane: EventLane = eventfull_view::events::layout(&reads, &input).expect("a lane");
    let mut b = ItemMatchesBuilder::new();
    for at in (0..MANY).step_by(1 << 16) {
        let piece = at..MANY.min(at + (1 << 16));
        let hit = Some(RARE).filter(|o| piece.contains(o));
        b.judge(piece, hit).expect("a piece");
    }
    let parts = LaneParts::Items(vec![ItemPart {
        run: run(1),
        own: 0..MANY,
        late: None,
        lane: 0,
        numbering: Numbering::Kept,
        is_live: false,
    }]);
    let filter = LaneFilter::of(run(1), b.snapshot());
    let mut shading = Shading::default();
    shading.events(on(&parts, &filter, &LateVerdicts::default()), &lane, None);
    let held: u64 = lane.marks.iter().map(|m| m.ordinals.end - m.ordinals.start).sum();
    assert_eq!(held, MANY, "every item is in a mark");
    for (i, m) in lane.marks.iter().enumerate() {
        let want = if m.ordinals.contains(&RARE) {
            Verdict::Match
        } else {
            Verdict::NoMatch
        };
        assert_eq!(shading.mark(i), want, "{:?}", m.ordinals);
    }
    let ends = lane.marks.iter().filter_map(|m| match &m.glyph {
        Glyph::Group(g) => Some(g.bins.end),
        _ => None,
    });
    let bars = shading.bars(&(0..ends.max().expect("groups")));
    let bright = bars.iter().filter(|v| **v == Verdict::Match).count();
    assert!((1..=2).contains(&bright) && bars.len() > 100, "{bright} of {} bars", bars.len());
    assert_eq!(match_from(&parts, &filter, 0), Some(RARE));
    assert_eq!(match_from(&parts, &filter, RARE + 1), None);
}
