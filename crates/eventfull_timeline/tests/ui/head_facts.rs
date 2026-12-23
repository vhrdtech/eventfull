//! A host's words on a head's facts line (TL-319): in place of the track's own, their names and values on hover, and on
//! the name's card where the lane is one line.

use egui_kittest::kittest::Queryable;
use eventfull_timeline::theme::Motion;
use eventfull_timeline::widget::{HeadFact, HeadFacts};

use crate::widget::{harness, settle};

const TEXT: &str = "FFT 1024 · Hann";
const TITLE: &str = "Spectrogram";
const NOTE: &str = "Computed again when a setting changes.";
/// A lane with room for its facts.
const HIGH_PX: u16 = 76;

#[test]
fn a_hosts_facts_show_on_the_head_and_answer_the_pointer() {
    let mut h = harness(3);
    settle(&mut h, 8);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let track = h.state().sample.tracks[2];
    h.state_mut().layout.lane_mut(track).across_px = Some(HIGH_PX);
    let row = |name: &str, value: &str, unit: &str| HeadFact {
        name: name.to_owned(),
        value: value.to_owned(),
        unit: unit.to_owned(),
    };
    let facts = HeadFacts {
        text: TEXT.to_owned(),
        title: TITLE.to_owned(),
        rows: vec![row("window", "Hann", ""), row("overlap", "50", "%")],
        note: NOTE.to_owned(),
    };
    h.state_mut().timeline.as_mut().expect("timeline").set_head_facts(track, Some(facts));
    settle(&mut h, 8);
    let on = h.get_by_label(TEXT).rect();
    let head = h.state().timeline.as_ref().and_then(|t| t.head_rect(track)).expect("a head");
    assert!(head.contains_rect(on), "{on:?} in {head:?}");
    h.hover_at(on.center());
    h.run_steps(6);
    for part in [TITLE, "window", "Hann", "overlap", "50", "%", NOTE] {
        h.get_by_label(part);
    }

    // folded to one line, its name says them
    h.state_mut().layout.lane_mut(track).folded = true;
    h.run_steps(crate::widget::lane_frames());
    settle(&mut h, 8);
    assert!(h.query_by_label(TEXT).is_none(), "no line for them");
    let name = h.state().timeline.as_ref().and_then(|t| t.name_rect(track)).expect("a name");
    h.hover_at(name.center());
    h.run_steps(6);
    h.get_by_label(TEXT);
    h.get_by_label("overlap");

    // taken back, the track's own show again, on the card under the resting pointer at its next update
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_head_facts(track, None);
    assert!(t.head_facts(track).is_none());
    h.run_steps((Motion::DEFAULT.card_update.as_secs_f64() * 60.0).ceil() as usize + 2);
    let card = h.state().timeline.as_ref().and_then(|t| t.thing_popup());
    assert!(card.is_some(), "the pointer still rests on the name");
    assert!(h.query_by_label(TEXT).is_none(), "the host's words are gone");
}
