//! A lane's holes (TL-230): each kind marked where its ticks fall on the axis, neighbours of one kind joined below a
//! point, kinds never joined, an open end reaching past the axis.

use eventfull_core::{Eviction, FactRef, KeepWindow, NotOnDisk, RunId};
use eventfull_store::{Damage, Hole, HoleWhy, KeepHole, KeepHoleWhy, Missing};
use eventfull_time::{Clock, Tick, TickSpan};
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::holes::{HoleKind, HoleMark};
use eventfull_view::no_data::NoDataCard;
use eventfull_view::{Orientation, TimeAxis};
use exact_units::{Bytes, Nanos};

use crate::events::axis;

const LEN_PX: f64 = 1000.0;
/// Ticks of the samples' nanosecond clock per second.
const S: i64 = 1_000_000_000;
const MB_64: Bytes<u64> = Bytes::new(64_000_000);
const MB_200: Bytes<u64> = Bytes::new(200_000_000);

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

/// A hole over the ticks `from..to` that a keep rule left for `why`.
fn dropped(from: i64, to: i64, why: KeepHoleWhy) -> Hole {
    let span = TickSpan::new(Tick(from), Tick(to)).expect("ordered");
    let hole_of_rule = KeepHole {
        span,
        items: (0, 10),
        bytes: Bytes::new(1_000),
        rule: FactRef { run: run(1), ordinal: 3 },
        why,
        from: Tick(0),
        to: Tick(0),
    };
    hole(from, to, HoleWhy::Dropped(hole_of_rule))
}

/// One minute of a track.
fn minute() -> KeepWindow {
    KeepWindow { age: Some(Nanos::new(60 * S.unsigned_abs())), bytes: None }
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
        dropped(13 * S, 14 * S, KeepHoleWhy::PastWindow(minute())),
        dropped(15 * S, 16 * S, KeepHoleWhy::Unjudged(MB_64)),
        dropped(17 * S, 18 * S, KeepHoleWhy::KeptFull(MB_200)),
        dropped(19 * S, 20 * S, KeepHoleWhy::LetGo(MB_200)),
        dropped(21 * S, 22 * S, KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped)),
    ]
}

/// The card of a hole that a keep rule left for `why`, `joined` more joined to it.
fn card_of(why: KeepHoleWhy, joined: u32) -> (HoleMark, NoDataCard<'static>) {
    let hole = dropped(S, 2 * S, why);
    let mark = HoleMark {
        along: (0.0, 1.0),
        span: hole.span,
        hole,
        joined,
        has_overview: false,
    };
    (mark, NoDataCard::hole(&mark, false))
}

/// Each reason a keep rule had is a kind of its own, and its card says the reason with the rule's limit (TL-395).
#[test]
fn a_hole_of_a_keep_rule_says_why_it_went() {
    let both = KeepWindow {
        age: Some(Nanos::new(600 * S.unsigned_abs())),
        bytes: Some(Bytes::new(300_000_000)),
    };
    let reasons = [
        (
            KeepHoleWhy::PastWindow(minute()),
            HoleKind::PastWindow,
            "Past the window",
            "Older than 1 min, not kept. No kept stretch held it.",
        ),
        (
            KeepHoleWhy::PastWindow(both),
            HoleKind::PastWindow,
            "Past the window",
            "Not among the newest 10 min or 300 MB, not kept. No kept stretch held it.",
        ),
        (
            KeepHoleWhy::Unjudged(MB_64),
            HoleKind::Unjudged,
            "Not judged",
            "Dropped before every judge had looked at it: more than 64 MB waited.",
        ),
        (
            KeepHoleWhy::KeptFull(MB_200),
            HoleKind::KeptFull,
            "No room to keep",
            "Not kept: 200 MB of kept data is the limit.",
        ),
        (
            KeepHoleWhy::LetGo(MB_200),
            HoleKind::LetGo,
            "Kept, then let go",
            "It was kept, and went for a newer stretch: 200 MB of kept data is the limit.",
        ),
        (
            KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped),
            HoleKind::NotOnDisk,
            "Never on disk",
            "It was in memory only when the recording stopped without a close, as in a crash.",
        ),
        (
            KeepHoleWhy::NotOnDisk(NotOnDisk::DiskRefused),
            HoleKind::NotOnDisk,
            "Never on disk",
            "It was in memory when the recording was closed, and the disk took no more.",
        ),
    ];
    for (why, kind, title, text) in reasons {
        let (mark, card) = card_of(why, 0);
        assert_eq!((mark.kind(), card.title, card.text.as_str()), (kind, title, text));
        let rows: Vec<String> = card.rows.iter().map(|r| format!("{} {} {}", r.name, r.value, r.unit)).collect();
        assert_eq!(rows, ["held 1 kB"], "{card:?}");
        let (_, joined) = card_of(why, 2);
        assert!(
            joined.rows.iter().all(|r| r.name != "held"),
            "the size of one hole is not that of three: {joined:?}"
        );
    }
    assert_eq!(HoleKind::of(&dropped(0, 1, KeepHoleWhy::Newer).why), HoleKind::Evicted, "a reason of a newer build");
}

/// A hole that no judge saw names those that were behind, their names cleaned; a card of another reason keeps its words.
#[test]
fn a_hole_no_judge_saw_names_who_was_behind() {
    let said = |names: &[&str]| {
        let (mark, card) = card_of(KeepHoleWhy::Unjudged(MB_64), 0);
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        card.with_judges(&mark, &names).text
    };
    assert_eq!(said(&["I2C decode"]), "Dropped before I2C decode had looked at it: more than 64 MB waited.");
    assert_eq!(
        said(&["a\nb", "c", "d"]),
        "Dropped before a b, c and d had all looked at it: more than 64 MB waited."
    );
    let (mark, card) = card_of(KeepHoleWhy::KeptFull(MB_200), 0);
    let before = card.text.clone();
    assert_eq!(card.with_judges(&mark, &["x".to_owned()]).text, before);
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
    let a = axis(&clock, 0.0, 22.0, 22.0 * 50.0);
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
}
