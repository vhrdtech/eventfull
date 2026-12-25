use eventfull_audio_in::Container;
use eventfull_audio_in::{
    AudioInput, Consent, EventOwned, FakeEndpoint, FakeInput, Format, Gain, Mode, NoticeOwned, Presence, SessionOwned, SessionState,
    StopCauseOwned, UMC202HD_ID, notices,
};
use exact_units::{Count, Fixed, Index, Nanos};

fn checked(endpoint: FakeEndpoint, format: Option<Format>) -> Vec<NoticeOwned> {
    let input = FakeInput::new(endpoint);
    let probe = input.probe(UMC202HD_ID).expect("probes");
    let state = input.state(UMC202HD_ID).expect("state");
    notices(&probe, &state, Mode::Exclusive, format.as_ref())
}

fn at_96k() -> Format {
    Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3)
}

#[test]
fn a_card_as_it_should_be_gives_no_notice() {
    assert_eq!(checked(FakeEndpoint::umc202hd(), Some(at_96k())), []);
}

#[test]
fn a_gain_below_0_db_and_a_mute_are_named() {
    let mut endpoint = FakeEndpoint::umc202hd();
    let volume = endpoint.state.volume.as_mut().expect("the fake has a gain stage");
    volume.master = Gain::try_new(-6.0).expect("finite");
    endpoint.state.mute = Some(true);

    let found = checked(endpoint, Some(at_96k()));

    assert_eq!(
        found,
        [
            NoticeOwned::Gain { master: Gain::try_new(-6.0).expect("finite"), hardware: true },
            NoticeOwned::Muted
        ]
    );
    assert_eq!(found[0].to_string(), "the device's gain is -6 dB, not 0 dB: the device scales the samples");
    assert!(!found[0].blocks(), "a gain only scales the samples");
}

#[test]
fn another_program_holding_the_endpoint_blocks_a_recording() {
    let mut endpoint = FakeEndpoint::umc202hd();
    let session = |process, state| SessionOwned {
        process,
        name: if process == 0 { String::new() } else { "daw".to_owned() },
        state,
    };
    endpoint.state.sessions = vec![session(0, SessionState::Inactive), session(4711, SessionState::Active)];

    let found = checked(endpoint, Some(at_96k()));

    assert_eq!(found, [NoticeOwned::Held { sessions: vec![session(4711, SessionState::Active)] }]);
    assert!(found[0].blocks(), "an exclusive stream is refused while another program holds the endpoint");
    assert_eq!(
        found[0].to_string(),
        "other programs hold the endpoint, so it cannot be opened exclusively: daw (process 4711)"
    );
}

/// While this program records, its stream holds the endpoint and its reservation: neither is another program's.
#[test]
fn this_programs_own_stream_gives_no_notice() {
    let own = std::process::id();
    let mut endpoint = FakeEndpoint::umc202hd();
    let session = |process, name: &str| SessionOwned { process, name: name.to_owned(), state: SessionState::Active };
    endpoint.state.sessions = vec![session(own, "recorder")];

    assert_eq!(checked(endpoint.clone(), Some(at_96k())), []);

    endpoint.state.sessions.push(session(own ^ 1, "daw"));
    assert_eq!(
        checked(endpoint, Some(at_96k())),
        [NoticeOwned::Held { sessions: vec![session(own ^ 1, "daw")] }],
        "another program beside it is named alone"
    );
}

#[test]
fn privacy_denied_and_unreadable_are_named() {
    let mut denied = FakeEndpoint::umc202hd();
    denied.state.consent = Consent::Denied;
    let mut unreadable = FakeEndpoint::umc202hd();
    unreadable.state.consent = Consent::Unreadable;

    let denied = checked(denied, None);
    let unreadable = checked(unreadable, None);

    assert_eq!(denied, [NoticeOwned::ConsentDenied]);
    assert!(denied[0].blocks(), "a denied capture fails or records silence");
    assert_eq!(unreadable, [NoticeOwned::ConsentUnreadable]);
}

#[test]
fn the_same_devices_output_at_another_rate_is_named_with_the_rate_asked() {
    let found = checked(FakeEndpoint::umc202hd().while_playing(Fixed::new(48_000), 4711), Some(at_96k()));

    let [NoticeOwned::NotTaken { format }, NoticeOwned::SameDevice { other, rate }] = found.as_slice() else {
        panic!("not taken and the same device: {found:?}");
    };
    assert_eq!(*format, at_96k());
    assert_eq!(rate.get(), 96_000);
    assert_eq!(
        found[1].to_string(),
        "the same device's render endpoint Speakers (UMC202HD 192k) is in use at 48000 Hz by process 4711, so the device may refuse 96000 Hz until it stops"
    );
    assert_eq!(other.name, "Speakers (UMC202HD 192k)");
}

#[test]
fn the_rate_it_plays_at_is_no_notice() {
    let at_48k = Some(Format::int(48_000, 2, Container::bounded(32), 24).with_mask(0x3));
    assert_eq!(checked(FakeEndpoint::umc202hd().while_playing(Fixed::new(48_000), 4711), at_48k), []);
}

#[test]
fn an_absent_endpoint_is_named() {
    let mut endpoint = FakeEndpoint::umc202hd();
    endpoint.state.presence = Presence::Unplugged;

    let found = checked(endpoint, None);

    assert_eq!(found, [NoticeOwned::Absent { presence: Presence::Unplugged }]);
    assert_eq!(found[0].to_string(), "nothing is plugged into the endpoint's jack");
}

#[test]
fn stream_events_give_notices_except_the_start_and_a_stop_asked_for() {
    let gap = EventOwned::Discontinuity { at: Index::new(963), lost: Some(Count::new(3)), flagged: false };
    let gone = EventOwned::Stopped { cause: StopCauseOwned::DeviceGone };

    assert_eq!(NoticeOwned::of_event(&gap), Some(NoticeOwned::Stream { event: gap.clone() }));
    assert_eq!(NoticeOwned::of_event(&gap).expect("a gap tells").to_string(), "3 frames lost before frame 963");
    assert!(NoticeOwned::of_event(&gone).is_some(), "a device gone tells");
    assert_eq!(NoticeOwned::of_event(&EventOwned::Started { at: Nanos::new(1) }), None);
    assert_eq!(NoticeOwned::of_event(&EventOwned::StartOffset { frames: Count::new(960) }), None);
    assert_eq!(NoticeOwned::of_event(&EventOwned::Stopped { cause: StopCauseOwned::Caller }), None);
}
