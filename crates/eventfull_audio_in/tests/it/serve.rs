use std::sync::Arc;
use std::time::Duration;

use eventfull_audio_in::{
    AudioInputServer, ChannelSetupOwned, FakeEndpoint, FakeInput, Format, Gain, InputKind, NoticeOwned, Period, SetupOwned, TAKE_MARKS_MAX,
    TakeOwned, UMC202HD_ID,
};
use eventfull_audio_in::{CaptureStream, Captured, Container, EventOwned, LevelsOwned, LiveOwned, NOTICES_MAX, RefusalOwned};
use exact_units::Fixed;
use exact_units::{Count, Index};
use futures_lite::StreamExt;
use futures_lite::future::block_on;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathAnswer, PathOp};
use wire_weaver::derive_shrink_wrap;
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

const SET_MUTE: u32 = 8;
const LEVELS: u32 = 10;
const LIVE: u32 = 13;
const TAKE: u32 = 15;

/// The arguments of `set_mute`, as a client encodes them.
#[derive_shrink_wrap(owned)]
struct SetMuteArgs {
    mute: bool,
}

fn at_48k(server: &AudioInputServer<FakeInput>) {
    let format = Some(Format::int(48_000, 2, Container::bounded(32), 24).with_mask(0x3));
    ask(server, FORMAT, PathOp::Write(format.to_ww_bytes_owned().expect("encodes")));
}

/// Reads `blocks` blocks of a started stream.
fn read(stream: &mut impl CaptureStream, blocks: usize) {
    let mut got = 0;
    while got < blocks {
        if let Some(Captured::Block(_)) = stream.next(Duration::ZERO).expect("reads") {
            got += 1;
        }
    }
}

fn rms(server: &AudioInputServer<FakeInput>) -> f32 {
    server.metering().levels().expect("a window ended").channels[0].rms.get()
}

#[test]
fn a_stream_opened_by_the_server_is_measured_as_it_is_read() {
    let server = server(FakeEndpoint::umc202hd());
    assert!(matches!(server.open(), Err(RefusalOwned::WrongState { .. })), "no format set");
    at_48k(&server);
    assert_eq!(server.metering().counters(), None, "nothing opened yet");

    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    read(&mut stream, 20);
    let full = rms(&server);
    assert!((-6.0..-3.0).contains(&full), "noise over the full scale: {full}");
    let counters = server.metering().counters().expect("counters");
    assert_eq!(counters.blocks.get(), 20);
    assert!(counters.started.is_some());
    let read_back = ask(&server, LEVELS, PathOp::Call(Vec::new()));
    let read_back = Result::<Option<LevelsOwned>, RefusalOwned>::from_ww_bytes_owned(&read_back).expect("decodes");
    assert_eq!(read_back, Ok(server.metering().levels()));
    let clock = server.metering().clock().expect("a reading");
    assert!(clock.estimate.is_some_and(|fit| fit.ppm.get().abs() < 1.0), "{clock:?}");
    drop(stream);

    server.set_gain(Gain::try_new(-6.0).expect("finite"), None).expect("sets");
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    read(&mut stream, 20);
    let lower = rms(&server);
    assert!((full - lower - 6.0).abs() < 0.1, "-6 dB of gain: {full} then {lower}");
}

#[test]
fn gain_out_of_range_or_on_a_missing_channel_is_refused() {
    let server = server(FakeEndpoint::umc202hd());
    assert!(matches!(
        server.set_gain(Gain::try_new(3.0).expect("finite"), None),
        Err(RefusalOwned::GainOutOfRange { .. })
    ));
    assert!(matches!(
        server.set_gain(Gain::try_new(-3.0).expect("finite"), Some(Index::new(2))),
        Err(RefusalOwned::NoSuchChannel { .. })
    ));
    server.set_gain(Gain::try_new(-3.0).expect("finite"), Some(Index::new(1))).expect("sets");
    let volume = server.state().expect("reads").volume.expect("a gain stage");
    assert_eq!(volume.channels, [Gain::try_new(0.0).expect("finite"), Gain::try_new(-3.0).expect("finite")]);
}

#[test]
fn a_client_mutes_the_device_and_a_recording_hears_of_it() {
    let server = server(FakeEndpoint::umc202hd());
    at_48k(&server);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");

    ask(&server, SET_MUTE, PathOp::Call(SetMuteArgs { mute: true }.to_ww_bytes_owned().expect("encodes")));

    assert_eq!(server.state().expect("reads").mute, Some(true));
    read(&mut stream, 10);
    assert_eq!(server.metering().counters().expect("counters").state_changes.get(), 1);
    assert!((rms(&server) - eventfull_audio_in::SILENCE_DBFS).abs() < 0.01, "muted samples are zeros");
    server.set_mute(false).expect("unmutes");
}

#[test]
fn a_device_fixed_while_open_refuses_changes_and_a_probe_until_the_stream_goes() {
    let server = server(FakeEndpoint::umc202hd().fixed_while_open());
    at_48k(&server);
    let stream = server.open().expect("opens");
    assert!(server.metering().open());

    assert!(matches!(server.set_mute(true), Err(RefusalOwned::WrongState { .. })));
    assert!(matches!(server.reprobe(), Err(RefusalOwned::WrongState { .. })));
    drop(stream);

    assert!(!server.metering().open());
    server.set_mute(true).expect("mutes once the stream is gone");
    assert_eq!(server.reprobe().expect("probes").formats.len(), 6);
}

#[test]
fn the_live_stream_brings_each_window() {
    let server = server(FakeEndpoint::umc202hd());
    at_48k(&server);
    let opened = block_on(server.request(&CallContext::local(), &[LIVE], PathOp::Open(Vec::new()))).expect("opens");
    let PathAnswer::Stream { mut items, .. } = opened else {
        panic!("a plain stream")
    };

    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    read(&mut stream, 10);

    let item = block_on(items.next()).expect("an item").expect("bytes");
    let live = LiveOwned::from_ww_bytes_owned(&item).expect("decodes");
    assert!(live.levels.is_some() || live.counters.blocks.get() > 0, "{live:?}");
    let latest = server.metering().live().expect("live");
    assert_eq!(latest.counters.blocks.get(), 10);
}

/// The take a client reads of `server`.
fn take(server: &AudioInputServer<FakeInput>) -> Option<TakeOwned> {
    let bytes = ask(server, TAKE, PathOp::Call(Vec::new()));
    let answer = Result::<Option<TakeOwned>, RefusalOwned>::from_ww_bytes_owned(&bytes).expect("decodes");
    answer.expect("not refused")
}

#[test]
fn a_client_reads_the_take_its_host_kept_last() {
    let server = server(FakeEndpoint::umc202hd());
    assert_eq!(take(&server), None, "nothing recorded yet");

    let mut third = TakeOwned::new(Count::new(3));
    let gap = EventOwned::Discontinuity { at: Index::new(963), lost: Some(Count::new(3)), flagged: true };
    assert!(third.mark(Count::new(960), &gap));
    server.keep_take(third.clone());
    assert_eq!(take(&server), Some(third));

    let fourth = TakeOwned::new(Count::new(4));
    server.keep_take(fourth.clone());
    assert_eq!(take(&server), Some(fourth), "the new one in its place");
}

#[test]
fn a_take_keeps_its_newest_marks_and_padding_as_one() {
    let mut take = TakeOwned::new(Count::new(1));
    assert!(
        !take.mark(Count::new(0), &EventOwned::StartOffset { frames: Count::new(480) }),
        "nothing a person must know"
    );
    for block in 0..3 {
        let padding = EventOwned::Padding { at: Index::new(block * 100), samples: Count::new(2) };
        assert!(take.mark(Count::new(block * 100), &padding));
    }
    assert_eq!(take.marks.len(), 1, "blocks one after the other");
    assert!(matches!(take.marks[0].event, EventOwned::Padding { samples, .. } if samples.get() == 6));

    for n in 1..=u64::try_from(TAKE_MARKS_MAX).expect("small") {
        let gap = EventOwned::Discontinuity { at: Index::new(n * 1_000), lost: None, flagged: true };
        take.mark(Count::new(n * 1_000), &gap);
    }
    assert_eq!((take.marks.len(), take.marks_dropped.get()), (TAKE_MARKS_MAX, 1));
    assert_eq!(take.marks[0].at.get(), 1_000, "the oldest went");
}
