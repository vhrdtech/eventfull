//! Shared use of an endpoint: what it says of itself, the hand-over from a shared listening to an exclusive recording
//! and back, and what a shared recording keeps and tells.

use std::sync::Arc;
use std::time::Duration;

use eventfull_audio_in::{
    Activity, AudioInput, AudioInputServer, CaptureStream, Captured, Container, EngineLevels, EventOwned, FakeEndpoint, FakeInput,
    FakePace, Format, Gain, Listener, LiveOwned, Mode, NoticeOwned, Period, RecordStream, RefusalOwned, SessionOwned, SessionState,
    SourceOwned, UMC202HD_ID, notices,
};
use futures_lite::future::{block_on, poll_fn};
use shrink_wrap::SerializeShrinkWrapOwned;
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathOp};

type Server = AudioInputServer<FakeInput>;

/// Items of `AudioInputApi`, in its order.
const FORMAT: u32 = 4;
const MODE: u32 = 21;

const PATIENCE: Duration = Duration::from_secs(60);

fn exact() -> Format {
    Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3)
}

fn server(endpoint: FakeEndpoint) -> Server {
    let input = FakeInput::new(endpoint.paced(FakePace::Stepped));
    let server = AudioInputServer::with_linger(Arc::new(input), UMC202HD_ID, Duration::ZERO);
    write(&server, FORMAT, &Some(exact()));
    server
}

fn write(server: &Server, item: u32, value: &impl SerializeShrinkWrapOwned) {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    block_on(server.request(&CallContext::local(), &[item], PathOp::Write(bytes))).expect("sets it");
}

fn modes(server: &Server) -> Vec<Mode> {
    server.input().open_modes(UMC202HD_ID)
}

fn until(server: &Server, wanted: Activity) {
    let mut told = None;
    while block_on(poll_fn(|cx| server.metering().poll_activity(&mut told, cx))) != wanted {}
}

/// The listener's next readings of a stream in `mode`, with ten blocks let out for them.
fn heard(server: &Server, listener: &mut Listener, mode: Mode) -> LiveOwned {
    server.input().release(UMC202HD_ID, 10);
    loop {
        let live = block_on(poll_fn(|cx| listener.poll_live(cx))).expect("the listener's stream goes on");
        if live.counters.info.mode == mode && live.levels.is_some() {
            return live;
        }
    }
}

/// Reads one block of a recording; its position, and the events before it.
fn block<S: CaptureStream>(server: &Server, stream: &mut RecordStream<S>) -> (u64, Vec<EventOwned>) {
    server.input().release(UMC202HD_ID, 1);
    let mut events = Vec::new();
    loop {
        match stream.next(PATIENCE).expect("reads") {
            None => {}
            Some(Captured::Block(block)) => return (block.position.get(), events),
            Some(Captured::Event(event)) => events.push(event),
        }
    }
}

fn end<S: CaptureStream>(server: &Server, mut stream: RecordStream<S>) {
    stream.stop().expect("stops");
    server.input().release(UMC202HD_ID, 1_000);
    while !matches!(stream.next(PATIENCE).expect("reads"), Some(Captured::Event(EventOwned::Stopped { .. }))) {}
}

#[test]
fn an_endpoint_says_which_modes_it_offers() {
    let list = |endpoint| FakeInput::new(endpoint).endpoints().expect("lists").remove(0);
    let both = list(FakeEndpoint::umc202hd());
    assert!(both.offers(Mode::Exclusive));
    assert!(both.offers(Mode::Shared));
    assert!(both.quiet_to_open());
    assert_eq!(both.shared().map(|shared| shared.format.rate.get()), Some(48_000));

    let alone = list(FakeEndpoint::umc202hd().exclusive_only());
    assert!(!alone.offers(Mode::Shared));
    assert!(!alone.quiet_to_open(), "nothing listens to it unasked");

    let headset = list(FakeEndpoint::umc202hd().switching_profile());
    assert!(headset.offers(Mode::Shared));
    assert!(!headset.quiet_to_open(), "opening it changes how it plays");
}

#[test]
fn listening_shared_takes_the_device_from_nobody() {
    let server = server(FakeEndpoint::umc202hd().used_by(7, "a call"));
    let mut listener = server.listen_shared().expect("listens beside the call");
    assert_eq!(heard(&server, &mut listener, Mode::Shared).counters.info.format.rate.get(), 48_000);

    let state = server.state().expect("reads");
    assert_eq!(state.open, Some(Mode::Shared));
    let call = SessionOwned {
        process: 7,
        name: "a call".to_owned(),
        state: SessionState::Active,
    };
    assert_eq!(state.sessions, [call]);
}

#[test]
fn an_exclusive_recording_ends_the_shared_stream_and_starts_at_its_first_frame() {
    let server = server(FakeEndpoint::umc202hd());
    let mut listener = server.listen_shared().expect("listens");
    heard(&server, &mut listener, Mode::Shared);

    let mut recording = server.open().expect("opens");
    assert_eq!(modes(&server), [Mode::Exclusive], "the shared stream closed first");
    assert_eq!((recording.info().mode, recording.info().format), (Mode::Exclusive, exact()));
    recording.start().expect("starts");
    let (position, events) = block(&server, &mut recording);
    assert_eq!(position, 0, "no frame before the first block is lost");
    assert!(matches!(events.as_slice(), [EventOwned::Started { .. }]), "{events:?}");
    heard_while_recording(&server, &mut recording, &mut listener);

    end(&server, recording);
    until(&server, Activity::Listening);
    assert_eq!(modes(&server), [Mode::Shared], "the card is held no more");
    heard(&server, &mut listener, Mode::Shared);
}

/// The listener reads the levels of the recording it shares the device's stream with.
fn heard_while_recording<S: CaptureStream>(server: &Server, recording: &mut RecordStream<S>, listener: &mut Listener) {
    for _ in 0..20 {
        block(server, recording);
    }
    while block_on(poll_fn(|cx| listener.poll_live(cx))).expect("goes on").counters.info.mode != Mode::Exclusive {}
}

#[test]
fn the_shared_stream_comes_back_once_the_system_has_the_device_again() {
    let server = server(FakeEndpoint::umc202hd());
    let mut listener = server.listen_shared().expect("listens");
    let mut recording = server.open().expect("opens");
    recording.start().expect("starts");
    block(&server, &mut recording);

    server.input().keep_away(3);
    end(&server, recording);
    until(&server, Activity::Listening);
    heard(&server, &mut listener, Mode::Shared);
}

#[test]
fn a_recording_dropped_before_its_start_gives_the_listeners_their_shared_stream() {
    let server = server(FakeEndpoint::umc202hd());
    let mut listener = server.listen_shared().expect("listens");
    drop(server.open().expect("opens"));
    until(&server, Activity::Listening);
    assert_eq!(modes(&server), [Mode::Shared]);
    heard(&server, &mut listener, Mode::Shared);
}

#[test]
fn who_starts_to_listen_during_a_recording_shares_the_device_after_it() {
    let server = server(FakeEndpoint::umc202hd());
    let mut recording = server.open().expect("opens");
    recording.start().expect("starts");
    let mut listener = server.listen_shared().expect("joins the recording");
    assert_eq!(listener.info().mode, Mode::Exclusive, "a recording keeps its own mode");
    block(&server, &mut recording);
    end(&server, recording);
    until(&server, Activity::Listening);
    heard(&server, &mut listener, Mode::Shared);
}

#[test]
fn a_shared_recording_joins_the_shared_stream() {
    let server = server(FakeEndpoint::umc202hd());
    write(&server, MODE, &Mode::Shared);
    let mut listener = server.listen_shared().expect("listens");
    heard(&server, &mut listener, Mode::Shared);
    let mut recording = server.open().expect("opens");
    recording.start().expect("starts");
    block(&server, &mut recording);
    assert_eq!(recording.info().mode, Mode::Shared);
    assert_eq!(server.input().opens(), 1, "the device did not reopen");
}

#[test]
fn a_shared_recording_says_what_it_is() {
    let input = FakeInput::new(FakeEndpoint::umc202hd().used_by(7, "a call"));
    let stream = input.open_shared(UMC202HD_ID, Period::Default).expect("opens");
    let probe = input.probe(UMC202HD_ID).expect("probes");
    let mut state = input.state(UMC202HD_ID).expect("reads");
    let source = SourceOwned::new(stream.info().clone(), probe.endpoint.clone(), state.clone(), "");
    assert_eq!(source.stream.mode, Mode::Shared);

    let found = notices(&probe, &state, Mode::Shared, Some(&exact()));
    let [shared @ NoticeOwned::Shared { .. }] = found.as_slice() else {
        panic!("the call blocks nothing: {found:?}")
    };
    assert!(!shared.blocks());
    let text = shared.to_string();
    assert!(text.contains("48000 Hz"), "{text}");
    assert!(text.contains("not exact"), "{text}");

    let levels = EngineLevels { gain: Gain::try_new(-6.0).expect("finite"), mute: false };
    state.engine = Some(levels);
    assert!(notices(&probe, &state, Mode::Shared, None).contains(&NoticeOwned::Engine { levels }));
    assert!(
        !notices(&probe, &state, Mode::Exclusive, None).contains(&NoticeOwned::Engine { levels }),
        "it does not reach exact samples"
    );
}

#[test]
fn without_a_sharing_system_shared_use_is_refused_and_told() {
    let server = server(FakeEndpoint::umc202hd().exclusive_only());
    assert!(matches!(server.listen_shared().err(), Some(RefusalOwned::Unsupported { .. })));
    write(&server, MODE, &Mode::Shared);
    let not_offered = NoticeOwned::NotOffered { mode: Mode::Shared };
    assert!(not_offered.blocks());
    assert!(server.notices().expect("checks").contains(&not_offered));
    assert!(matches!(server.open().err(), Some(RefusalOwned::Unsupported { .. })));
}

#[test]
fn a_first_probe_puts_only_its_own_listeners_aside() {
    let server = server(FakeEndpoint::umc202hd().probed_alone());
    let mut listener = server.listen_shared().expect("listens");
    heard(&server, &mut listener, Mode::Shared);
    assert_ne!(server.probe().expect("the listeners step aside").formats, []);
    heard(&server, &mut listener, Mode::Shared);
    assert_eq!(server.probed().expect("kept").count.get(), 1);
}

#[test]
fn a_shared_recording_of_a_card_another_program_uses_needs_no_probe() {
    let server = server(FakeEndpoint::umc202hd().probed_alone().used_by(4711, "a call"));
    write(&server, MODE, &Mode::Shared);
    let told = server.notices().expect("told without the device");
    assert!(told.iter().any(|notice| matches!(notice, NoticeOwned::Shared { .. })), "{told:?}");
    assert!(!told.iter().any(NoticeOwned::blocks), "{told:?}");
    drop(server.open().expect("opens beside the call"));
    assert_eq!(server.probed(), None, "the device was not asked");
}
