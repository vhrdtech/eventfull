//! What a host asks and what a module answers.

use eventfull_feed_api::{Position, RunId};
use eventfull_pipeline_api::{Breach, PlanOwned, RequestOwned, StatusOwned, What};
use ww_tape::{ClockNum, ItemNum, TrackNum};

use crate::sample::{info, plan, request, ty};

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
    };
    let status = StatusOwned { done: vec![done], ..StatusOwned::idle() };
    assert_eq!(status.check(&request()), Err(Breach::NoPlace(What::Position)));
}
