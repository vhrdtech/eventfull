#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use eventfull_audio_check::{Watch, watch};
use eventfull_audio_in::{Container, FakeEndpoint, FakeInput, Format, Gain, LiveOwned, Mode, Period, SILENCE_DBFS, UMC202HD_ID};
use exact_units::Count;

fn asked(try_gain: Option<f32>, try_mute: bool) -> Watch<'static> {
    Watch {
        id: UMC202HD_ID,
        format: Format::int(48_000, 2, Container::bounded(32), 24).with_mask(0x3),
        mode: Mode::Exclusive,
        period: Period::Default,
        frames: Count::new(4 * 48_000),
        every: Count::new(48_000),
        try_gain: try_gain.map(|db| Gain::try_new(db).expect("finite")),
        try_mute,
    }
}

fn rms(live: &LiveOwned) -> f32 {
    live.levels.as_ref().expect("levels").channels[0].rms.get()
}

#[test]
fn a_watch_prints_each_second_tries_gain_and_mute_and_puts_them_back() {
    let input = FakeInput::new(FakeEndpoint::umc202hd());
    let mut lines = Vec::new();

    let watched = watch(&input, &asked(Some(-6.0), true), |live| lines.push(live.clone())).expect("watches");

    assert_eq!(lines.len(), 4, "a line a second");
    assert!(rms(&lines[0]) > -6.0, "full-scale noise before the change: {}", rms(&lines[0]));
    assert!((rms(&lines[3]) - SILENCE_DBFS).abs() < 0.01, "muted after halfway: {}", rms(&lines[3]));
    assert!(lines.iter().all(|live| live.clock.is_some()), "the clock fit from the first second");
    let whats: Vec<&str> = watched.changes.iter().map(|change| change.what.as_str()).collect();
    assert_eq!(
        whats,
        [
            "master gain to -6 dB",
            "mute on",
            "master gain back to 0 dB",
            "ch1 gain back to 0 dB",
            "ch2 gain back to 0 dB",
            "mute back to off"
        ]
    );
    assert!(watched.changes.iter().all(|change| change.refused.is_none()));
    assert!(watched.restored(), "{:?} then {:?}", watched.before, watched.after);
    let live = watched.live.expect("live");
    assert_eq!(live.counters.state_changes.get(), 2, "the stream heard both changes");
    assert_eq!(live.counters.frames.get(), 4 * 48_000);
    assert!(watched.clock.is_some_and(|clock| !clock.history.is_empty()));
}

#[test]
fn a_device_fixed_while_open_refuses_midway_and_is_left_as_it_was() {
    let input = FakeInput::new(FakeEndpoint::umc202hd().fixed_while_open());

    let watched = watch(&input, &asked(Some(-6.0), false), |_| {}).expect("watches");

    assert!(watched.changes[0].refused.is_some(), "{:?}", watched.changes[0]);
    assert!(
        watched.changes[1..].iter().all(|change| change.refused.is_none()),
        "put back once the stream is gone"
    );
    assert!(watched.restored());
}

#[test]
fn a_watch_without_changes_sets_nothing() {
    let input = FakeInput::new(FakeEndpoint::umc202hd());
    let watched = watch(&input, &asked(None, false), |_| {}).expect("watches");
    assert_eq!(watched.changes, []);
    assert!(watched.restored());
}

#[test]
fn a_shared_watch_takes_the_card_from_nobody() {
    let input = FakeInput::new(FakeEndpoint::umc202hd().used_by(7, "a call"));
    let asked = Watch { mode: Mode::Shared, ..asked(None, false) };
    let watched = watch(&input, &asked, |_| ()).expect("watches");
    assert_eq!(watched.live.expect("levels").counters.info.mode, Mode::Shared);
    assert_eq!(watched.after.sessions.len(), 1, "the call goes on");
}
