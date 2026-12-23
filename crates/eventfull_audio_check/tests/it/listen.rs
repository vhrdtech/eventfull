use std::sync::Arc;

use eventfull_audio_check::{Listen, ListenEnd, Listened, Part, listen, show};
use eventfull_audio_in::{Container, FakeEndpoint, FakeInput, FakePace, Format, Period, RefusalOwned, UMC202HD_ID};
use exact_units::Count;

fn asked(end: ListenEnd) -> Listen<'static> {
    Listen {
        id: UMC202HD_ID,
        format: Format::int(48_000, 2, Container::bounded(32), 24).with_mask(0x3),
        period: Period::Default,
        frames: Count::new(9_600),
        take_over: false,
        end,
    }
}

/// A card whose blocks come at the pace of a real one: the check's own clock is the stream's.
fn card() -> FakeEndpoint {
    FakeEndpoint::umc202hd().paced(FakePace::Real)
}

#[test]
fn every_check_passes_on_a_card_that_is_unplugged_at_the_end() {
    let input = Arc::new(FakeInput::new(card()));
    let mut text = String::new();
    let passed = listen(&input, &asked(ListenEnd::Unplug), |step| {
        text += &show::listened(step, &show::plain);
        if *step == Listened::Part(Part::Unplug) {
            input.unplug(UMC202HD_ID).expect("unplugs");
        }
    })
    .expect("listens");
    assert!(passed, "{text}");
    assert_eq!(text.matches("pass  ").count(), 6, "{text}");
    assert_eq!(input.opens(), 1, "the card opened once");
}

#[test]
fn a_card_in_use_is_refused_by_name() {
    let input = Arc::new(FakeInput::new(card().used_by(4_711, "audacity")));
    let mut text = String::new();
    let refused = listen(&input, &asked(ListenEnd::Leave), |step| text += &show::listened(step, &show::plain));
    assert!(matches!(refused, Err(RefusalOwned::Held { .. })), "{refused:?}");
    assert_eq!(text, "in use     audacity (process 4711)\n");
}
