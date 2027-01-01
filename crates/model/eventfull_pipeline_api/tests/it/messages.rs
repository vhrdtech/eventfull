//! What a host asks and what a module answers.

use eventfull_feed_api::{Position, RunId};
use eventfull_pipeline_api::{
    Breach, OPEN_OPTIONS_MAX, OPENED_BYTES_MAX, OpenedOwned, OpenedPartOwned, PlanOwned, RequestOwned, StatusOwned, What,
};
use ww_tape::{ClockNum, ItemNum, TrackNum};

use crate::sample::{clock, info, plan, request, source, source_plan, source_request, ty};

fn asked(change: impl FnOnce(&mut RequestOwned)) -> Result<(), Breach> {
    let mut request = request();
    change(&mut request);
    request.check(&info())
}

fn planned(change: impl FnOnce(&mut PlanOwned)) -> Result<(), Breach> {
    let mut plan = plan();
    change(&mut plan);
    plan.check(&info(), &request())
}

#[test]
fn right_messages_pass() {
    assert_eq!(asked(|_| ()), Ok(()));
    assert_eq!(planned(|_| ()), Ok(()));
    assert_eq!(StatusOwned::idle().check(&request()), Ok(()));
}

#[test]
fn a_request_names_what_the_pipeline_takes() {
    let other = asked(|r| r.tracks[0].def.items = ww_tape::ItemsOwned::ShrinkWrap(ty("Frame")));
    assert_eq!(other, Err(Breach::Unfit(What::Track)), "items of another type");
    let signals = ww_tape::bank::LevelsDefOwned {
        signals: vec![],
        scopes: vec![],
        names: vec![],
        value_names: vec![],
        early: 0,
    };
    let bank = asked(|r| r.tracks[0].def.kind = ww_tape::TrackKindOwned::Levels(signals));
    let refused = bank.expect_err("a module that does not know of banks does not name them, and gets none");
    assert_eq!(refused, Breach::Unfit(What::Track), "before anything starts");
    assert!(refused.to_string().contains("not of the kind they must be"), "{refused}");
    assert_eq!(asked(|r| r.tracks.clear()), Err(Breach::TooFew(What::Track)));
    assert_eq!(asked(|r| r.tracks[0].input = 1), Err(Breach::NoPlace(What::Track)));
    assert_eq!(asked(|r| r.on = vec![false]), Err(Breach::Unfit(What::Switch)), "an output that cannot be off");
    assert_eq!(asked(|r| r.on.clear()), Err(Breach::Unfit(What::Switch)));
    let clock = asked(|r| r.tracks[0].clock.number = ClockNum::new(2));
    assert_eq!(clock, Err(Breach::Unfit(What::Track)), "the clock of another track");
}

#[test]
fn a_plan_keeps_to_the_outputs() {
    let other = planned(|p| p.tracks[0].def.items = ww_tape::ItemsOwned::ShrinkWrap(ty("Pulse")));
    assert_eq!(other, Err(Breach::Unfit(What::Track)), "items of another type than the output says");
    assert_eq!(
        planned(|p| p.tracks[0].def.clock = ClockNum::new(5)),
        Err(Breach::Unfit(What::Track)),
        "a clock of no input"
    );
    assert_eq!(planned(|p| p.tracks[0].output = 1), Err(Breach::NoPlace(What::Track)));
    let twice = planned(|p| {
        let again = p.tracks[0].clone();
        p.tracks.push(again);
    });
    assert_eq!(twice, Err(Breach::Twice(What::Track)));
    assert_eq!(planned(|p| p.notes = vec![String::new()]), Err(Breach::Text(What::Note)));
}

#[test]
fn a_status_speaks_of_the_tracks_that_went_in() {
    let done = Position {
        track: TrackNum::new(8),
        run: RunId { record: [1; 16], nonce: 1 },
        next_item: ItemNum::new(1),
        known_to: None,
    };
    let status = StatusOwned { done: vec![done], ..StatusOwned::idle() };
    assert_eq!(status.check(&request()), Err(Breach::NoPlace(What::Position)));
}

#[test]
fn a_source_names_its_clocks_and_options() {
    let planned = |change: fn(&mut PlanOwned)| {
        let mut plan = source_plan();
        change(&mut plan);
        plan.check(&source(), &source_request())
    };
    assert_eq!(planned(|_| ()), Ok(()));
    assert_eq!(planned(|p| p.clocks.clear()), Err(Breach::NoPlace(What::Clock)), "a track on a clock nobody named");
    assert_eq!(planned(|p| p.clocks.push(clock(1))), Err(Breach::Twice(What::Clock)));
    let same_key = planned(|p| p.clocks.push(ww_tape::ClockDefOwned { number: ClockNum::new(2), ..clock(1) }));
    assert_eq!(same_key, Err(Breach::Twice(What::Clock)), "one clock under two numbers");
    assert_eq!(
        planned(|p| p.clocks[0].owner = [1; 32]),
        Err(Breach::Unfit(What::Clock)),
        "the clock of another run"
    );
    assert_eq!(planned(|p| p.clocks[0].label.clear()), Err(Breach::Text(What::Clock)));
    assert_eq!(planned(|p| p.options[0].opens = 1), Err(Breach::NoPlace(What::Opens)));
    assert_eq!(planned(|p| p.options.push(p.options[0].clone())), Err(Breach::Twice(What::Opens)));
    let long = planned(|p| p.options[0].options = vec![0; OPEN_OPTIONS_MAX + 1]);
    assert_eq!(long, Err(Breach::Unfit(What::Opens)));
    let mut other = plan();
    other.clocks.push(clock(1));
    assert_eq!(
        other.check(&info(), &request()),
        Err(Breach::Unfit(What::Clock)),
        "clocks of a pipeline with inputs"
    );
}

#[test]
fn what_was_opened_is_told_of_something_the_source_named() {
    let told = |opens, news| OpenedPartOwned { opens, news }.check(&source());
    assert_eq!(told(0, OpenedOwned::Open), Ok(()));
    assert_eq!(told(1, OpenedOwned::Open), Err(Breach::NoPlace(What::Opens)));
    assert_eq!(told(0, OpenedOwned::Bytes(vec![0; OPENED_BYTES_MAX])), Ok(()));
    for len in [0, OPENED_BYTES_MAX + 1] {
        assert_eq!(told(0, OpenedOwned::Bytes(vec![0; len])), Err(Breach::Unfit(What::Opens)), "{len} bytes");
    }
}
