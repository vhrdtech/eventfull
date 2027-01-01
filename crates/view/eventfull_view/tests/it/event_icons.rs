//! Icon lanes of events tracks of no states (TL-203): an icon at each item's start, items too close after one folded
//! into it, the room up to the next icon, the cursor's icon by its square or its item, other events tracks read as
//! inputs at each icon's tick.

use std::sync::OnceLock;

use eventfull_samples::{EventsRun, Item, events_run, ns_clock};
use eventfull_store::JoinedReads;
use eventfull_time::Tick;
use eventfull_view::Texts;
use eventfull_view::events::EventLayers;
use eventfull_view::icons::{DefaultIcon, ICON_GAP_PX, ICON_ROOM_MAX_PX, IconLane, IconLaneInput, IconSource, IconStates, IconTrack};

use crate::events::axis;

const S: i64 = 1_000_000_000;
/// The lane's thickness across: icons 32 points a side, 36 points apart at the least.
const ACROSS_PX: f64 = 40.0;
/// The window: 10 s over 500 points, 50 points a second.
const SPAN_S: f64 = 10.0;
const LEN_PX: f64 = 500.0;

fn item((start, end): (i64, i64), text: &str) -> Item {
    Item {
        start: Tick(start),
        end: Tick(end),
        flags: 0,
        payload: text.as_bytes().to_vec(),
    }
}

/// Alerts: a donation over 1 s to 3 s, a follow at 1.2 s, a sub over 4 s to 6 s, bits at 9 s.
fn alerts() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| {
        let items = [
            item((S, 3 * S), "coin"),
            item((6 * S / 5, 6 * S / 5), "follow"),
            item((4 * S, 6 * S), "sub"),
            item((9 * S, 9 * S), "bits"),
        ];
        events_run(ns_clock().expect("a clock"), "alert", items).expect("the alerts' run")
    })
}

/// Each item's label, its payload as text.
fn look<'a>(reads: &'a JoinedReads<'a>) -> impl Fn(u64, u32, &mut Texts) + 'a {
    move |o, _, out| {
        reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).expect("a payload");
    }
}

/// The icon lane of `run` over the window, the cursor at `cursor`.
fn lane_of(run: &EventsRun, track: &IconTrack, cursor: Option<i64>) -> IconLane {
    let reads = run.reads().expect("reads");
    let a = axis(run.clock(), 0.0, SPAN_S, LEN_PX);
    let input = IconLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        across_px: ACROSS_PX,
        cursor: cursor.map(Tick),
        end: None,
        smooth: false,
        track,
    };
    let mut lane = IconLane::default();
    let look = look(&reads);
    let states = IconStates {
        look: &look,
        category: &|_| None,
        numbers: &|_, _, _| {},
        unknown: &[],
    };
    lane.layout_events(EventLayers::One(&reads), &input, states).expect("an icon lane of events");
    lane
}

/// An icon sits at each item's start; the follow 0.2 s after the donation, closer than an icon's side and gap, takes
/// none and the donation's icon counts it; each icon has the room to the next, the last the most.
#[test]
fn an_event_icon_sits_at_each_items_start() {
    let lane = lane_of(alerts(), &IconTrack::events("alert"), None);
    let shown: Vec<(i64, Option<&str>, u64)> =
        lane.icons.iter().map(|i| (i.tick.0, lane.value(i).and_then(|v| v.label), i.folded)).collect();
    assert_eq!(shown, [(S, Some("coin"), 1), (4 * S, Some("sub"), 0), (9 * S, Some("bits"), 0)]);
    assert_eq!(lane.track.source, IconSource::Events);
    let pitch = lane.side_px + ICON_GAP_PX;
    let rooms: Vec<f64> = lane.icons.iter().map(|i| i.room_px).collect();
    assert_eq!(rooms, [200.0 - 50.0 - pitch, 450.0 - 200.0 - pitch, ICON_ROOM_MAX_PX]);
    let coin = lane.icons.first().and_then(|i| lane.value(i)).expect("the donation");
    assert_eq!((coin.tick.0, coin.held.0, coin.payload), (S, S, &b"coin"[..]));
}

/// The icon at the cursor is the one whose square holds it, else the one whose item does; it shows its own item.
#[test]
fn the_cursors_event_icon_is_its_square_or_its_item() {
    let at = |cursor: i64| {
        let lane = lane_of(alerts(), &IconTrack::events("alert"), Some(cursor));
        lane.at_cursor().map(|i| (i.tick.0, lane.value(i).map(|v| v.tick.0)))
    };
    assert_eq!(at(5 * S / 2), Some((S, Some(S))), "inside the donation's span");
    assert_eq!(at(21 * S / 5), Some((4 * S, Some(4 * S))), "on the sub's square");
    assert_eq!(at(91 * S / 10), Some((9 * S, Some(9 * S))), "on the bits' square past their instant");
    assert_eq!(at(7 * S), None, "between items");
}

/// However many items the window holds, the lane reads one per icon, at most a window's width of them, and the
/// icons count every item they stand for.
#[test]
fn dense_events_fold_into_few_icons() {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    let run = RUN.get_or_init(|| {
        let items = (0..2000).map(|i| item((i * S / 200, i * S / 200), "tick"));
        events_run(ns_clock().expect("a clock"), "dense", items).expect("a dense run")
    });
    let lane = lane_of(run, &IconTrack::events("dense"), None);
    let icons = lane.icons.len();
    assert!(icons <= (LEN_PX / (lane.side_px + ICON_GAP_PX)) as usize + 2, "{icons} icons");
    let stood_for: u64 = lane.icons.iter().map(|i| 1 + i.folded).sum();
    assert_eq!(stood_for, 2000, "every item in the window");
    for w in lane.icons.windows(2) {
        let [a, b] = w else { unreachable!("windows of two") };
        assert!(b.along - a.along >= lane.side_px + ICON_GAP_PX - 1e-6, "{} then {}", a.along, b.along);
    }
}

/// An events track of no states takes the state's swatch by default.
#[test]
fn an_event_takes_the_swatch_by_default() {
    assert_eq!(DefaultIcon::of(&IconTrack::events("alert")), DefaultIcon::State);
}

/// An events lane reads another events track at each icon's tick: the item that holds there, a span to its end.
#[test]
fn an_event_icon_reads_another_events_track_at_its_tick() {
    static TEXTS: OnceLock<EventsRun> = OnceLock::new();
    let texts = TEXTS.get_or_init(|| {
        let items = [item((S, 3 * S), "500 RUB"), item((4 * S, 5 * S), "tier 1")];
        events_run(ns_clock().expect("a clock"), "alert_text", items).expect("the texts' run")
    });
    let mut track = IconTrack::events("alert");
    track.inputs = vec![IconTrack::events("alert_text")];
    let mut lane = lane_of(alerts(), &track, Some(5 * S / 2));
    let reads = texts.reads().expect("reads");
    let look = look(&reads);
    let states = IconStates {
        look: &look,
        category: &|_| None,
        numbers: &|_, _, _| {},
        unknown: &[],
    };
    lane.read_input_events(0, EventLayers::One(&reads), (Some(Tick(5 * S / 2)), None, None), states)
        .expect("the texts");
    let read: Vec<(i64, Option<String>)> = lane
        .icons
        .iter()
        .map(|i| {
            let v = lane.value(i).expect("an alert");
            (i.tick.0, v.inputs.get(0).and_then(|t| t.label.map(str::to_owned)))
        })
        .collect();
    assert_eq!(
        read,
        [(S, Some("500 RUB".to_owned())), (4 * S, Some("tier 1".to_owned())), (9 * S, None)],
        "the cursor's icon reads at its own tick, the bits past the last text's end"
    );
}
