//! A lane's status light (TL-243): states from the store's facts, a host's merged in, the most pressing on top, a
//! tooltip line naming each.

use std::num::NonZeroU64;

use eventfull_core::TrackId;
use eventfull_store::RunProgress;
use eventfull_time::{ClockKey, ClockSpan, Tick, TickSpan};
use eventfull_view::status::{LaneState, LaneStatus, Progress, StaleCause, StaleWhy, StateKind, StoreFacts};

fn run_progress(edge: Option<i64>) -> RunProgress {
    let span = TickSpan::new(Tick(100), Tick(200)).expect("ordered");
    RunProgress {
        input: TrackId(7),
        reads: ClockSpan { clock: ClockKey(1), span },
        edge: edge.map(Tick),
    }
}

fn cause(name: &str, why: StaleWhy) -> StaleCause {
    StaleCause { name: name.into(), why }
}

fn kinds(s: &LaneStatus) -> Vec<StateKind> {
    s.states.iter().map(LaneState::kind).collect()
}

#[test]
fn the_store_facts_make_one_state_each() {
    let live = StoreFacts { live: true, ..StoreFacts::default() };
    assert_eq!(live.states(), [LaneState::Live]);
    let computing = StoreFacts {
        live: true,
        derived: true,
        progress: Some(run_progress(Some(149))),
        ..StoreFacts::default()
    };
    let states = computing.states();
    assert_eq!(states.first().and_then(LaneState::progress).map(Progress::percent), Some(50), "{states:?}");
    let unsaid = StoreFacts { progress: Some(run_progress(None)), ..computing };
    assert_eq!(unsaid.states(), [LaneState::Computing { progress: None }], "no edge said is not 0 %");
    let done = StoreFacts { derived: true, ..StoreFacts::default() };
    assert_eq!(done.states(), [LaneState::Done]);
    let stale = StoreFacts {
        derived: true,
        stale: vec![cause("rx", StaleWhy::Replaced)],
        unsaved: true,
        ..StoreFacts::default()
    };
    assert_eq!(
        stale.states(),
        [
            LaneState::Stale { causes: vec![cause("rx", StaleWhy::Replaced)] },
            LaneState::Unsaved
        ],
        "not done while stale"
    );
    let unsaved = StoreFacts { derived: true, unsaved: true, ..StoreFacts::default() };
    assert_eq!(unsaved.states(), [LaneState::Unsaved, LaneState::Done], "most pressing first");
    assert_eq!(StoreFacts::default().states(), [], "a closed recording has no light");
}

#[test]
fn a_hosts_state_replaces_the_stores_of_its_kind_and_the_most_pressing_leads() {
    let store = StoreFacts { derived: true, unsaved: true, ..StoreFacts::default() }.states();
    let failed = LaneState::Failed { reason: "out of memory".into() };
    let s = LaneStatus::merge(store.clone(), Some(&failed));
    assert_eq!(kinds(&s), [StateKind::Failed, StateKind::Unsaved], "a failure is not done");
    assert_eq!(s.top(), Some(&failed));
    let steps = LaneState::Computing {
        progress: Some(Progress::Steps { done: 3, of: NonZeroU64::new(4).expect("4") }),
    };
    let computing = StoreFacts { live: true, derived: true, ..StoreFacts::default() }.states();
    let s = LaneStatus::merge(computing, Some(&steps));
    assert_eq!(s.states, [steps], "the host's count stands for the store's unknown progress");
    assert_eq!(
        LaneStatus::merge(store, None).states,
        [LaneState::Unsaved, LaneState::Done],
        "unsaved says more than done"
    );
    assert!(LaneStatus::merge(Vec::new(), None).is_empty());
}

#[test]
fn a_wait_for_a_device_stands_for_live_and_leads_what_is_less_pressing() {
    let wait = LaneState::Waiting { device: "mic0".into(), since: "14:03:12".into() };
    let live = StoreFacts { live: true, unsaved: true, ..StoreFacts::default() }.states();
    assert_eq!(kinds(&LaneStatus::merge(live, Some(&wait))), [StateKind::Waiting, StateKind::Unsaved]);
    assert_eq!(LaneStatus::merge(Vec::new(), Some(&wait)).states, [wait], "also where the last take ended");
}

#[test]
fn every_tooltip_line_names_its_state() {
    let states = [
        LaneState::Failed { reason: "decoder gone".into() },
        LaneState::Computing { progress: Some(Progress::Run(run_progress(Some(124)))) },
        LaneState::Computing { progress: None },
        LaneState::Waiting { device: "mic0".into(), since: "14:03:12".into() },
        LaneState::Live,
        LaneState::Stale {
            causes: vec![cause("rx", StaleWhy::Grew), cause("window", StaleWhy::Setting)],
        },
        LaneState::Unsaved,
        LaneState::Done,
    ];
    let lines: Vec<String> = states.iter().map(LaneState::line).collect();
    assert_eq!(
        lines,
        [
            "failed: decoder gone",
            "computing: 25 %",
            "computing: how far is not known",
            "waiting: for mic0 since 14:03:12",
            "live: being recorded",
            "stale: rx went on after it was computed; the setting window changed since it was computed",
            "unsaved: kept in RAM, lost on close",
            "done: computed, its inputs current",
        ]
    );
    for (s, l) in states.iter().zip(&lines) {
        assert!(l.starts_with(s.kind().word()), "{l}");
    }
    let tip = LaneStatus::merge(vec![LaneState::Unsaved, LaneState::Live], None).tip();
    assert_eq!(tip, "live: being recorded\nunsaved: kept in RAM, lost on close", "most pressing first");
}

#[test]
fn progress_is_exact_at_its_ends() {
    assert_eq!(Progress::Run(run_progress(None)).percent(), 0);
    assert_eq!(Progress::Run(run_progress(Some(198))).percent(), 99, "rounded down: 100 only once done");
    assert_eq!(Progress::Run(run_progress(Some(199))).percent(), 100);
    assert_eq!(Progress::Steps { done: 9, of: NonZeroU64::new(4).expect("4") }.fraction(), 1.0, "never past done");
}

#[test]
fn each_way_an_input_changed_has_its_words() {
    use eventfull_store::Stale;
    let clock = Stale::OtherClock { clock: ClockKey(2) };
    let said = [
        Stale::Replaced(Vec::new()),
        Stale::NoPointer,
        Stale::Grew,
        clock,
        Stale::RangeUnknown,
    ];
    assert_eq!(
        said.map(|why| cause("rx", StaleWhy::from(&why)).to_string()),
        [
            "rx was replaced in part since it was computed",
            "rx is no longer shown",
            "rx went on after it was computed",
            "rx is on another clock now",
            "rx may hold more than was read",
        ]
    );
}
