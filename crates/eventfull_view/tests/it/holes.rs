//! A lane's holes (TL-230): each kind marked where its ticks fall on the axis, neighbours of one kind joined below a
//! point, kinds never joined, an open end reaching past the axis, and a card per kind saying why and since when.

use eventfull_core::{Eviction, RunId};
use eventfull_store::{Damage, Hole, HoleWhy, Missing};
use eventfull_time::{Clock, Tick, TickSpan};
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::holes::{self, HoleKind, HoleMark};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::axis;

const LEN_PX: f64 = 1000.0;
/// Ticks of the samples' nanosecond clock per second.
const S: i64 = 1_000_000_000;

fn run(n: u64) -> RunId {
    RunId { record: [1; 16], nonce: n }
}

fn hole(from: i64, to: i64, why: HoleWhy) -> Hole {
    let span = TickSpan::new(Tick(from), Tick(to)).expect("ordered");
    Hole { layer: run(1), run: run(1), span, why }
}

fn eviction(from: i64, to: i64) -> Eviction {
    Eviction {
        span: TickSpan::new(Tick(from), Tick(to)).expect("ordered"),
        bytes_max: exact_units::Bytes::new(2_000_000),
        // 4 Dec 2026 14:03 UTC and 14:05
        first: Tick(1_796_392_980 * S),
        last: Tick(1_796_393_100 * S),
    }
}

/// One hole of each kind, in order of start.
fn every_kind() -> Vec<Hole> {
    vec![
        hole(S, 2 * S, HoleWhy::Missing(Missing::Gone)),
        hole(3 * S, 4 * S, HoleWhy::Backfill(Missing::Unreadable)),
        hole(5 * S, 6 * S, HoleWhy::Damaged(Damage::new(0, 64, 512))),
        hole(7 * S, 8 * S, HoleWhy::Pruned),
        hole(9 * S, 10 * S, HoleWhy::Gap),
        hole(11 * S, 12 * S, HoleWhy::Evicted(eviction(11 * S, 12 * S))),
    ]
}

/// The marks of `holes` on an event lane over `axis`.
fn marks(holes: &[Hole], clock: &Clock, axis: &TimeAxis) -> Vec<HoleMark> {
    let width = |s: &str| s.len() as f64 * 7.0;
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let flags = FlagTable::default();
    let input = EventLaneInput {
        axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: 14.0,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let mut lane = EventLane::default();
    lane.mark_holes(holes, &input).expect("placed");
    lane.holes
}

/// Each kind is marked where its ticks fall, in order, with its own kind; a hole off the axis is left out.
#[test]
fn every_kind_is_marked_where_it_falls() {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let a = axis(&clock, 0.0, 20.0, LEN_PX);
    let mut all = every_kind();
    all.push(hole(30 * S, 31 * S, HoleWhy::Gap));
    let got = marks(&all, &clock, &a);
    let kinds: Vec<_> = got.iter().map(HoleMark::kind).collect();
    assert_eq!(kinds, HoleKind::ALL, "one mark per kind, in order; none past the axis");
    for (m, h) in got.iter().zip(&all) {
        #[expect(clippy::cast_precision_loss, reason = "ticks of seconds")]
        let at = (h.span.start().0 as f64 / 1e9 * 50.0, h.span.end().0 as f64 / 1e9 * 50.0);
        assert!((m.along.0 - at.0).abs() < 1e-6, "{:?} starts at {at:?}: {:?}", m.kind(), m.along);
        assert!((m.along.1 - at.1).abs() < 1e-6, "{:?} ends at {at:?}: {:?}", m.kind(), m.along);
        assert_eq!((m.span, m.joined), (h.span, 0), "{:?} alone", m.kind());
    }
}

/// Neighbours of one kind within a point are one mark spanning them; another kind between them is never joined.
#[test]
fn neighbours_of_one_kind_join_below_a_point() {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    // 1000 s on 1000 points: a point a second
    let a = axis(&clock, 0.0, 1000.0, LEN_PX);
    let ms = S / 1000;
    let gaps = [
        hole(10 * S, 10 * S + ms, HoleWhy::Gap),
        hole(10 * S + 2 * ms, 10 * S + 3 * ms, HoleWhy::Gap),
    ];
    let got = marks(&gaps, &clock, &a);
    let [m] = got[..] else { panic!("one mark: {got:?}") };
    assert_eq!((m.joined, m.span.start(), m.span.end()), (1, Tick(10 * S), Tick(10 * S + 3 * ms)));
    let far = [hole(10 * S, 11 * S, HoleWhy::Gap), hole(20 * S, 21 * S, HoleWhy::Gap)];
    assert_eq!(marks(&far, &clock, &a).len(), 2, "holes apart stay apart");
    let mixed = [gaps[0], hole(10 * S + ms, 10 * S + 2 * ms, HoleWhy::Pruned), gaps[1]];
    let got = marks(&mixed, &clock, &a);
    let kinds: Vec<_> = got.iter().map(|m| (m.kind(), m.joined)).collect();
    assert_eq!(kinds, [(HoleKind::Gap, 1), (HoleKind::Pruned, 0)], "a kind joins only its own");
}

/// A missing run's hole over the whole tick line covers the whole axis.
#[test]
fn a_hole_over_every_tick_covers_the_axis() {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let a = axis(&clock, 5.0, 10.0, LEN_PX);
    let got = marks(&[hole(i64::MIN, i64::MAX, HoleWhy::Missing(Missing::NoTrack))], &clock, &a);
    let [m] = got[..] else { panic!("one mark: {got:?}") };
    assert_eq!(m.along, (0.0, LEN_PX), "the whole axis");
    let card = holes::card(&m, &clock, false);
    assert_eq!(card.lines, ["The run holds no such track.", "Over the whole track"]);
}

/// Each kind's card has its own title and says why; an eviction's says the bound and when it dropped; every card
/// says where the hole starts.
#[test]
fn each_kind_has_its_card() {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let a = axis(&clock, 0.0, 20.0, LEN_PX);
    let got = marks(&every_kind(), &clock, &a);
    let cards: Vec<_> = got.iter().map(|m| holes::card(m, &clock, false)).collect();
    let mut titles: Vec<_> = cards.iter().map(|c| c.title).collect();
    titles.dedup();
    assert_eq!(titles.len(), HoleKind::ALL.len(), "a title per kind: {titles:?}");
    for c in &cards {
        assert!(c.lines.last().is_some_and(|l| l.starts_with("Since ")), "since when: {c:?}");
    }
    let evicted = cards.last().expect("the evicted hole's");
    assert_eq!(evicted.title, "Dropped by the memory bound");
    let first: Vec<_> = evicted.lines.iter().take(3).map(String::as_str).collect();
    assert_eq!(
        first,
        [
            "The oldest data was dropped to stay within the memory bound.",
            "Bound: 2.0 MB",
            "Dropped from 4 Dec 2026 14:03 to 4 Dec 2026 14:05 UTC",
        ],
        "{evicted:?}"
    );
}

/// A mark drawing several holes says how many, and how to tell them apart.
#[test]
fn a_joined_mark_says_how_to_see_each() {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let a = axis(&clock, 0.0, 1000.0, LEN_PX);
    let gaps = [hole(10 * S, 10 * S + 1, HoleWhy::Gap), hole(10 * S + 2, 10 * S + 3, HoleWhy::Gap)];
    let got = marks(&gaps, &clock, &a);
    let card = holes::card(got.first().expect("a mark"), &clock, false);
    assert_eq!(
        card.lines.last().map(String::as_str),
        Some("2 holes of this kind drawn as one: zoom in to tell them apart")
    );
}
