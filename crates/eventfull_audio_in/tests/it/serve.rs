use std::sync::Arc;

use eventfull_audio_in::{
    AudioInputServer, ChannelSetupOwned, FakeEndpoint, FakeInput, Format, Gain, InputKind, NoticeOwned, Period, SetupOwned, UMC202HD_ID,
};
use eventfull_audio_in::{Container, EventOwned, NOTICES_MAX};
use exact_units::Fixed;
use exact_units::{Count, Index};
use futures_lite::future::block_on;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathAnswer, PathOp};
use wire_weaver::slot::MountBackend;
use ww_api::mount::MountPresenceOwned;

/// Item ids of `AudioInputApi`, in its order.
const PROBE: u32 = 1;
const NOTICES: u32 = 3;
const FORMAT: u32 = 4;
const SETUP: u32 = 6;

fn server(endpoint: FakeEndpoint) -> AudioInputServer<FakeInput> {
    AudioInputServer::new(Arc::new(FakeInput::new(endpoint)), UMC202HD_ID)
}

fn ask(server: &AudioInputServer<FakeInput>, item: u32, op: PathOp) -> Vec<u8> {
    match block_on(server.request(&CallContext::local(), &[item], op)).expect("answers") {
        PathAnswer::Bytes(bytes) => bytes,
        _ => panic!("item {item} answers bytes"),
    }
}

#[test]
fn a_served_endpoint_is_up_with_its_model() {
    let server = server(FakeEndpoint::umc202hd());

    assert!(matches!(server.presence(), MountPresenceOwned::Up { .. }), "up while served");
    assert!(server.api().is_some(), "a generic view reads its model");
}

#[test]
fn the_settings_a_client_writes_are_the_ones_a_recording_takes() {
    let server = server(FakeEndpoint::umc202hd());
    let format = Some(Format::int(192_000, 2, Container::bounded(32), 24).with_mask(0x3));
    let setup = SetupOwned {
        channels: vec![ChannelSetupOwned {
            input: InputKind::Line,
            gain: Some(Gain::try_new(12.0).expect("finite")),
            phantom: Some(false),
            pad: None,
            note: "sensor A".to_owned(),
        }],
    };
    assert_eq!(server.format(), None, "no format until one is set");

    ask(&server, FORMAT, PathOp::Write(format.to_ww_bytes_owned().expect("encodes")));
    ask(&server, SETUP, PathOp::Write(setup.to_ww_bytes_owned().expect("encodes")));

    assert_eq!(server.format(), format);
    assert_eq!(server.setup(), setup);
    assert_eq!(server.period(), Period::Default);
    let read = ask(&server, FORMAT, PathOp::Read);
    assert_eq!(Option::<Format>::from_ww_bytes_owned(&read).expect("decodes"), format);
}

#[test]
fn notices_follow_the_format_set() {
    let server = server(FakeEndpoint::umc202hd().while_playing(Fixed::new(48_000), 4711));
    assert_eq!(server.notices().expect("checks"), [], "no rate asked, nothing to refuse");

    let at_96k = Some(Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3));
    ask(&server, FORMAT, PathOp::Write(at_96k.to_ww_bytes_owned().expect("encodes")));

    let found = server.notices().expect("checks");
    assert!(
        matches!(found.as_slice(), [NoticeOwned::NotTaken { .. }, NoticeOwned::SameDevice { .. }]),
        "{found:?}"
    );
    assert!(!ask(&server, NOTICES, PathOp::Call(Vec::new())).is_empty(), "a client reads them too");
}

#[test]
fn the_probe_is_asked_once_and_kept() {
    let server = server(FakeEndpoint::umc202hd());

    let first = server.probe().expect("probes");
    let over_the_path = ask(&server, PROBE, PathOp::Call(Vec::new()));

    assert_eq!(first.formats.len(), 6);
    assert!(!over_the_path.is_empty(), "a client reads it too");
}

#[test]
fn what_a_recording_told_follows_the_endpoints_notices_until_forgotten() {
    let mut muted = FakeEndpoint::umc202hd();
    muted.state.mute = Some(true);
    let server = server(muted);
    let before = server.notices().expect("checks");
    let gap = EventOwned::Discontinuity { at: Index::new(963), lost: Some(Count::new(3)), flagged: false };
    let told = NoticeOwned::of_event(&gap).expect("a gap is told");

    for _ in 0..NOTICES_MAX {
        server.tell(told.clone());
    }
    let after = server.notices().expect("checks");

    assert!(!before.is_empty(), "a muted device is a notice of the endpoint");
    assert_eq!(after.len(), NOTICES_MAX, "at most NOTICES_MAX, the endpoint's own first");
    assert_eq!(after.get(..before.len()), Some(before.as_slice()));
    assert_eq!(after.last(), Some(&told));
    server.forget_told();
    assert_eq!(server.notices().expect("checks"), before, "a new recording starts with none told");
}
