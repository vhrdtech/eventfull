use core::num::NonZeroU64;

use eventfull_core::{Eviction, RunId};
use eventfull_store::{Hole, Missing};
use eventfull_time::{ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;

use super::*;
use crate::status::StaleWhy;

/// Ticks in a millisecond of [clock].
const MS: i64 = 1000;

/// A free clock of 1 µs ticks.
fn clock() -> Clock {
    let rate = Rate::new(Magnitude::ratio(1_000_000, 1));
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock")
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn status(states: impl Into<Vec<LaneState>>) -> LaneStatus {
    LaneStatus { states: states.into() }
}

fn tape(live: bool) -> Tape {
    Tape { from: Tick(0), to: Tick(3500 * MS), live }
}

/// The card of the point's reason, its times to the millisecond.
fn card<'a>(p: &Pointed<'a>) -> NoDataCard<'a> {
    p.why().expect("a reason").card(&clock(), Some(FloatSecs::of(1e-3)))
}

fn hole(why: HoleWhy, span: TickSpan, joined: u32) -> HoleMark {
    let run = RunId { record: [1; 16], nonce: 0 };
    HoleMark {
        along: (0.0, 1.0),
        span,
        hole: Hole { layer: run, run, span, why },
        joined,
        has_overview: false,
    }
}

/// The card's rows, name, value and unit.
fn rows<'c>(c: &'c NoDataCard<'_>) -> Vec<(&'c str, &'c str, &'c str)> {
    c.rows.iter().map(|r| (r.name, r.value.as_str(), r.unit.as_str())).collect()
}

/// TL-325: outside the project a card gives the distance to its start or end; past a live edge it says when data comes,
/// and promises it only for a track being recorded.
#[test]
fn outside_the_project_a_card_names_its_ends_and_now() {
    let (none, live) = (status([]), status([LaneState::Live]));
    let at = |at: i64, is_live: bool, edge: Option<i64>, status| Pointed {
        tape: Some((tape(is_live), edge.map(|e| Tick(e * MS)))),
        ..Pointed::new(Tick(at * MS), status)
    };
    let before = card(&at(-412, false, None, &none));
    assert_eq!((before.title, before.lead), ("Before the project", Lead::Clock));
    assert_eq!(before.time, Some(TickSpan::instant(Tick(-412 * MS))));
    assert_eq!(before.around, (None, Some(Near { name: "the start", at: Tick(0) })));
    assert_eq!(before.text, "It starts at 0:00:00.000.");

    let after = card(&at(3500, false, None, &none));
    assert_eq!((after.title, after.text.as_str()), ("After the project", "It ended at 0:00:03.500."));
    assert_eq!(after.around, (Some(Near { name: "the end", at: Tick(3500 * MS) }), None));

    let next = card(&at(4000, true, Some(3600), &live));
    assert_eq!((next.title, next.lead), ("Not yet", Lead::State(StateKind::Live)));
    assert_eq!(next.text, "Now is 0:00:03.600. Data will come here in 400 ms.");
    let idle = card(&at(4000, true, Some(3600), &none));
    assert_eq!(
        (idle.lead, idle.text.as_str()),
        (Lead::Clock, "Now is 0:00:03.600."),
        "no promise for a track at rest"
    );

    let nothing = |p: Pointed<'_>| matches!(p.why(), Some(NoData::Nothing { .. }));
    assert!(nothing(at(3550, true, Some(3600), &live)), "before the live edge the track recorded");
    assert!(nothing(at(4000, true, None, &live)), "no edge known: where now is, is not known");
}

/// TL-325: a card over a stretch the track was off says since when, until when and why, and names the value before.
#[test]
fn a_stretch_not_recorded_says_why_and_the_value_before() {
    let st = status([]);
    let off = Unrecorded {
        span: span(2100 * MS, 3980 * MS),
        why: Some("Recording was stopped by hand."),
        before: Some("1.302 A"),
    };
    let p = Pointed { unrecorded: Some(off), ..Pointed::new(Tick(3000 * MS), &st) };
    let c = card(&p);
    assert_eq!((c.title, c.lead, c.time), ("Not recording", Lead::NoData, Some(off.span)));
    assert_eq!(c.text, "Recording was stopped by hand. The value before was 1.302 A.");
    let unknown = Unrecorded { why: None, before: None, ..off };
    let c = card(&Pointed { unrecorded: Some(unknown), ..p });
    assert_eq!(c.text, "No run recorded this track here.");
}

/// TL-325: where nothing happened the card says so and measures to both neighbours.
#[test]
fn nothing_happened_is_an_answer_with_both_neighbours() {
    let (live, done) = (status([LaneState::Live]), status([LaneState::Done]));
    let around = (Some(Near { name: "READY", at: Tick(10) }), Some(Near { name: "T=21.4", at: Tick(30) }));
    let p = Pointed { around, ..Pointed::new(Tick(20), &live) };
    let c = card(&p);
    assert_eq!((c.title, c.lead, c.around), ("Nothing here", Lead::Lane, around));
    assert_eq!(c.text, "The track was recording.");
    let c = card(&Pointed { status: &done, ..p });
    assert_eq!(c.text, "The results hold nothing here.", "a computed track records nothing");
}

/// TL-325: a track without a single event says so in its head's words, not that nothing happened at the point.
#[test]
fn a_track_without_events_says_no_events() {
    let st = status([]);
    let p = Pointed { no_events: true, ..Pointed::new(Tick(20), &st) };
    let c = card(&p);
    let word = crate::absence::Absence::NoEvents.word();
    assert_eq!((c.title.to_lowercase().as_str(), c.lead), (word, Lead::Lane));
    assert_eq!((c.time, c.around), (Some(TickSpan::instant(Tick(20))), (None, None)));
    assert_eq!(c.text, "The track was recording.");
}

/// TL-325: a computation says how far it is and when it comes here, or that this is not known and where its results end.
#[test]
fn a_computation_says_how_far_it_is() {
    let steps = Progress::Steps { done: 1240, of: NonZeroU64::new(2000).expect("some") };
    let known = status([LaneState::Computing { progress: Some(steps) }]);
    let p = Pointed {
        reached: Some(Tick(3398 * MS)),
        reaches_in: Some(Duration::from_secs(8)),
        ..Pointed::new(Tick(3400 * MS), &known)
    };
    let c = card(&p);
    assert_eq!((c.title, c.lead), ("Computing", Lead::Computing { percent: Some(62) }));
    assert_eq!(c.key, Some(NoDataKey { value: "62".to_owned(), unit: "%".to_owned() }));
    assert_eq!(c.text, "Reaches this point in about 8 s.");
    assert_eq!(rows(&c), [("done", "1240 of 2000", "")]);

    let open = status([LaneState::Computing { progress: None }]);
    let c = card(&Pointed { status: &open, reaches_in: None, ..p });
    assert_eq!(
        (c.lead, c.key, c.text.as_str()),
        (Lead::Computing { percent: None }, None, "How far is not known. Results so far end at 0:00:03.398.")
    );
    let c = card(&Pointed { status: &open, reaches_in: None, reached: None, ..p });
    assert_eq!(c.text, "How far is not known. There are no results yet.");
    let c = card(&Pointed { at: Tick(3398 * MS), ..p });
    assert_eq!(c.title, "Nothing here", "the results reach the point");
}

/// TL-325: a failure gives its reason past its results; a stale value stays, and the card says which input moved on.
#[test]
fn a_failure_gives_its_reason_and_a_stale_value_its_input() {
    let failed = status([LaneState::Failed { reason: "The disk was full after 0:02.900.".to_owned() }]);
    let c = card(&Pointed::new(Tick(5), &failed));
    assert_eq!((c.title, c.lead), ("Failed", Lead::State(StateKind::Failed)));
    assert_eq!(c.text, "The disk was full after 0:02.900.");

    let key = NoDataKey { value: "408".to_owned(), unit: "rpm".to_owned() };
    let c = NoDataCard::stale("speed.lp", key.clone(), Tick(5), &[StaleCause { name: "speed".to_owned(), why: StaleWhy::Grew }]);
    assert_eq!((c.title, c.key, c.lead), ("speed.lp", Some(key), Lead::State(StateKind::Stale)));
    assert_eq!(c.text, "Stale: speed went on after it was computed.");
}

/// TL-325: a missing source is named with where it was; a track that never had data says what it waits for.
#[test]
fn a_missing_source_and_an_expected_track_say_what_brings_data() {
    let st = status([]);
    let source = MissingSource {
        project: "bench-2026-12-20",
        was_on: Some("drive LAB-3, not connected"),
        returns: Some("Its items show again when the drive is back."),
    };
    let c = card(&Pointed { source: Some(source), ..Pointed::new(Tick(5), &st) });
    assert_eq!((c.title, c.lead), ("Source missing", Lead::Missing));
    assert_eq!(rows(&c), [("project", "bench-2026-12-20", ""), ("was on", "drive LAB-3, not connected", "")]);
    assert_eq!(c.text, "Its items show again when the drive is back.");

    let expected = Expected {
        waits_for: "Starts when the device sends its first sample.",
        from: Some("power meter, port 2"),
    };
    let c = card(&Pointed { expected: Some(expected), ..Pointed::new(Tick(5), &st) });
    assert_eq!((c.title, c.lead), ("No data yet", Lead::NoData));
    assert_eq!((c.text.as_str(), rows(&c)), (expected.waits_for, vec![("from", "power meter, port 2", "")]));
}

/// TL-325: dropped, pruned and damaged data differ in the first word; a drop names the limit that caused it.
#[test]
fn lost_data_says_which_way_it_was_lost() {
    let st = status([]);
    let until = span(i64::MIN, 3399 * MS);
    let dropped = HoleWhy::Evicted(Eviction {
        span: until,
        bytes_max: exact_units::Bytes::new(512_000_000),
        first: Tick(0),
        last: Tick(0),
    });
    let of = |why: HoleWhy, states: bool, joined: u32| {
        let mark = hole(why, until, joined);
        let p = Pointed { hole: Some(&mark), states, ..Pointed::new(Tick(5), &st) };
        let c = card(&p);
        assert_eq!(c.time, Some(until), "until when, the start open");
        (c.title.to_owned(), c.lead, rows(&c).iter().map(|r| [r.0, r.1, r.2].join(" ")).collect::<Vec<_>>())
    };
    let titled = |t: &str, lead| (t.to_owned(), lead, Vec::<String>::new());
    assert_eq!(of(dropped, false, 0), ("Dropped".to_owned(), Lead::Lost, vec!["limit 512 MB".to_owned()]));
    assert_eq!(of(HoleWhy::Pruned, false, 0), titled("Pruned", Lead::Lost));
    assert_eq!(of(HoleWhy::Gap, false, 0), titled("Gap", Lead::NoData));
    assert_eq!(of(HoleWhy::Gap, true, 0), titled("Value unknown", Lead::NoData));
    assert_eq!(of(HoleWhy::Missing(Missing::Gone), false, 0), titled("Run missing", Lead::Missing));
    assert_eq!(of(HoleWhy::Pruned, false, 2).2, ["holes 3, drawn as one "]);
}

/// TL-325: a read shows only once it is slow.
#[test]
fn a_read_shows_after_a_moment() {
    let st = status([]);
    let p = |ms: u64| Pointed {
        reading: Some(Duration::from_millis(ms)),
        ..Pointed::new(Tick(5), &st)
    };
    assert_eq!(p(299).why(), None);
    assert_eq!(card(&p(300)).title, "Reading");
}

/// TL-325: of several reasons the one that explains the others is said: outside the project, then the missing source,
/// the hole, the computation, the track without data, the stretch not recorded, the read.
#[test]
fn the_reason_behind_the_others_is_said() {
    let failed = status([LaneState::Failed { reason: "No.".to_owned() }]);
    let mark = hole(HoleWhy::Pruned, span(0, 10), 0);
    let mut p = Pointed {
        tape: Some((tape(false), None)),
        source: Some(MissingSource { project: "p", was_on: None, returns: None }),
        hole: Some(&mark),
        expected: Some(Expected { waits_for: "Waits.", from: None }),
        unrecorded: Some(Unrecorded { span: span(0, 10), why: None, before: None }),
        reading: Some(READING_SHOWN_AFTER),
        ..Pointed::new(Tick(-1), &failed)
    };
    let mut titles = vec![card(&p).title];
    p.at = Tick(5);
    titles.push(card(&p).title);
    p.source = None;
    titles.push(card(&p).title);
    p.hole = None;
    titles.push(card(&p).title);
    p.reached = Some(Tick(5));
    titles.push(card(&p).title);
    p.expected = None;
    titles.push(card(&p).title);
    p.unrecorded = None;
    titles.push(card(&p).title);
    p.reading = None;
    titles.push(card(&p).title);
    let want = [
        "Before the project",
        "Source missing",
        "Pruned",
        "Failed",
        "No data yet",
        "Not recording",
        "Reading",
        "Nothing here",
    ];
    assert_eq!(titles, want);
}

/// TL-325: whatever a card holds, its text leaves it at eight lines.
#[test]
fn a_card_keeps_to_eight_lines() {
    let mut c = NoDataCard::new(Lead::NoData, "t", String::new());
    assert_eq!(c.text_lines_max(), CARD_TEXT_LINES_MAX);
    c.rows = vec![NoDataRow::text("a", "b"); CARD_FIELDS_MAX];
    assert_eq!(c.text_lines_max(), 4, "title, text and rows");
    c = NoDataCard { around: (Some(Near { name: "n", at: Tick(0) }), None), ..c }.at(Tick(1));
    assert_eq!(c.text_lines_max(), 2, "time and distance too");
}
