//! Listening before a recording: every way it ends, the hand-over to a recording and back, and a recording that no
//! listener touches.

use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::task::Poll;
use std::time::Duration;

use eventfull_audio_in::{
    Activity, AudioInputServer, CaptureStream, Captured, Container, EventOwned, FakeEndpoint, FakeInput, FakePace, FakeStep, Format, Gain,
    Listener, LiveOwned, Period, RecordStream, RefusalOwned, SILENCE_DBFS, SessionOwned, SessionState, StopCauseOwned, UMC202HD_ID,
    fake_samples,
};
use exact_units::Index;
use futures_lite::StreamExt;
use futures_lite::future::{block_on, poll_fn};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathAnswer, PathOp};
use wire_weaver::derive_shrink_wrap;

type Server = AudioInputServer<FakeInput>;

/// Items of `AudioInputApi`, in its order.
const LISTEN: u32 = 16;
const ACTIVITY_CHANGES: u32 = 19;

const FOREVER: Duration = Duration::MAX;
const PATIENCE: Duration = Duration::from_secs(60);

fn format(rate: u32) -> Format {
    Format::int(rate, 2, Container::bounded(32), 24).with_mask(0x3)
}

/// A server of the UMC202HD whose blocks a test lets out, its stream open for `linger` after the last listener.
fn stepped(endpoint: FakeEndpoint, linger: Duration) -> Server {
    let input = FakeInput::new(endpoint.paced(FakePace::Stepped));
    AudioInputServer::with_linger(Arc::new(input), UMC202HD_ID, linger)
}

fn at_48k(server: &Server) -> Listener {
    server.listen(format(48_000), Period::Default, false).expect("listens")
}

/// The listener's readings once `found` accepts them: new ones come once a window, which two blocks fill.
fn heard(listener: &mut Listener, found: impl Fn(&LiveOwned) -> bool) -> LiveOwned {
    loop {
        let live = block_on(poll_fn(|cx| listener.poll_live(cx))).expect("the stream goes on");
        if found(&live) {
            return live;
        }
    }
}

/// The listener's last readings: its stream ended.
fn last(listener: &mut Listener) -> LiveOwned {
    let mut last = None;
    while let Some(live) = block_on(poll_fn(|cx| listener.poll_live(cx))) {
        last = Some(live);
    }
    last.expect("the last readings come before the end")
}

/// Waits until the stream is open for `wanted`.
fn until(server: &Server, wanted: Activity) {
    let mut told = None;
    while block_on(poll_fn(|cx| server.metering().poll_activity(&mut told, cx))) != wanted {}
}

fn choose(server: &Server, rate: u32) {
    let bytes = Some(format(rate)).to_ww_bytes_owned().expect("encodes");
    block_on(server.request(&CallContext::local(), &[4], PathOp::Write(bytes))).expect("sets the format");
}

/// What a recording got: its events and, one after the other, its blocks' positions and samples.
#[derive(Default)]
struct Got {
    events: Vec<EventOwned>,
    positions: Vec<u64>,
    samples: Vec<u8>,
}

impl Got {
    /// Reads until `blocks` more blocks came, or the end.
    fn read<S: CaptureStream>(&mut self, stream: &mut RecordStream<S>, blocks: usize) {
        let wanted = self.positions.len() + blocks;
        while self.positions.len() < wanted {
            match stream.next(PATIENCE).expect("reads") {
                None => {}
                Some(Captured::Block(block)) => {
                    self.positions.push(block.position.get());
                    self.samples.extend_from_slice(block.samples.as_slice());
                }
                Some(Captured::Event(event)) => {
                    let end = matches!(event, EventOwned::Stopped { .. });
                    self.events.push(event);
                    if end {
                        return;
                    }
                }
            }
        }
    }

    fn end(&mut self, stream: &mut RecordStream<impl CaptureStream>) {
        stream.stop().expect("stops");
        self.read(stream, usize::MAX - self.positions.len());
    }
}

const BLOCK: u64 = 480;

#[test]
fn listening_gives_levels_with_nothing_recorded() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    assert_eq!(server.activity(), Activity::Closed);

    let mut listener = at_48k(&server);
    server.input().release(UMC202HD_ID, 10);
    let live = heard(&mut listener, |live| live.counters.blocks.get() == 10);

    assert_eq!(server.activity(), Activity::Listening);
    let levels = live.levels.expect("ten blocks are five windows");
    assert!(levels.channels.iter().all(|channel| channel.peak.get() > -1.0), "{levels:?}");
    assert_eq!(server.take(), None, "no take of it");
}

#[test]
fn the_last_listener_closes_the_stream_after_the_linger() {
    let server = stepped(FakeEndpoint::umc202hd(), Duration::ZERO);
    let (first, second) = (at_48k(&server), at_48k(&server));
    drop(first);
    assert_eq!(server.activity(), Activity::Listening, "one still listens");

    drop(second);
    until(&server, Activity::Closed);
    assert!(!server.input().streaming(UMC202HD_ID), "the device is let go");
}

#[test]
fn a_listener_within_the_linger_finds_the_stream_running() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    drop(at_48k(&server));
    let mut again = at_48k(&server);
    server.input().release(UMC202HD_ID, 2);
    heard(&mut again, |live| live.counters.blocks.get() == 2);
    assert_eq!(server.input().opens(), 1);
}

/// The arguments of `listen`, as a client encodes them.
#[derive_shrink_wrap(owned)]
struct ListenArgs {
    format: Format,
    period: Period,
    take_over: bool,
}

#[test]
fn a_client_that_goes_away_listens_no_more() {
    let server = stepped(FakeEndpoint::umc202hd(), Duration::ZERO);
    let changes = block_on(server.request(&CallContext::local(), &[ACTIVITY_CHANGES], PathOp::Open(Vec::new()))).expect("opens");
    let mut changes = changes.into_stream().expect("a plain stream");
    let mut change = || Activity::from_ww_bytes_owned(&block_on(changes.next()).expect("goes on").expect("bytes")).expect("decodes");
    assert_eq!(change(), Activity::Closed);

    let args = ListenArgs {
        format: format(48_000),
        period: Period::Default,
        take_over: false,
    };
    let op = PathOp::Open(args.to_ww_bytes_owned().expect("encodes"));
    let opened = block_on(server.request(&CallContext::local(), &[LISTEN], op)).expect("opens");
    let PathAnswer::Stream { mut items, .. } = opened else {
        panic!("a plain stream")
    };
    server.input().release(UMC202HD_ID, 2);
    let item = block_on(items.next()).expect("an item").expect("bytes");
    LiveOwned::from_ww_bytes_owned(&item).expect("decodes");
    assert_eq!(change(), Activity::Listening);

    // the server drops the stream of a client whose connection is gone, with no close from it
    drop(items);
    assert_eq!(change(), Activity::Closed, "every client is told");
}

#[test]
fn an_unplugged_card_ends_its_listeners_with_the_cause() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let (mut one, mut other) = (at_48k(&server), at_48k(&server));

    server.input().unplug(UMC202HD_ID).expect("unplugs");

    for listener in [&mut one, &mut other] {
        assert_eq!(last(listener).counters.stopped, Some(StopCauseOwned::DeviceGone));
    }
    assert_eq!(server.activity(), Activity::Closed);
    let refused = server.listen(format(48_000), Period::Default, true).expect_err("it is gone");
    assert_eq!(refused, RefusalOwned::EndpointGone);
    server.input().plug(UMC202HD_ID).expect("plugs");
    at_48k(&server);
}

#[test]
fn a_recording_joins_the_stream_at_its_next_block() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    server.input().release(UMC202HD_ID, 6);
    heard(&mut listener, |live| live.counters.blocks.get() == 6);
    let fit = server.metering().clock().expect("a fit").history.len();

    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    server.input().release(UMC202HD_ID, 4);
    let mut got = Got::default();
    got.read(&mut stream, 4);

    assert_eq!(server.input().opens(), 1, "the card did not close");
    assert_eq!(server.activity(), Activity::Recording);
    let first = 6 * BLOCK;
    assert!(
        matches!(got.events.as_slice(), [EventOwned::Started { .. }, EventOwned::StartOffset { frames }] if frames.get() == first),
        "{:?}",
        got.events
    );
    assert_eq!(got.positions, (6..10).map(|block| block * BLOCK).collect::<Vec<_>>());
    assert_eq!(got.samples, fake_samples(format(48_000), first, 1_920));
    let counters = server.metering().counters().expect("counters");
    assert_eq!(counters.blocks.get(), 4, "the recording's alone");
    assert!(server.metering().clock().expect("a fit").history.len() >= fit, "the clock fit goes on");
    assert_eq!(heard(&mut listener, |_| true).counters, counters, "its listener reads on");
}

#[test]
fn what_the_device_lost_before_a_recording_joins_is_not_its_gap() {
    let endpoint = FakeEndpoint::umc202hd().with_step(2, FakeStep::Skip(7)).with_step(2, FakeStep::Flag);
    let server = stepped(endpoint, FOREVER);
    let mut listener = at_48k(&server);
    server.input().release(UMC202HD_ID, 2);
    heard(&mut listener, |live| live.counters.blocks.get() == 2);

    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    server.input().release(UMC202HD_ID, 1);
    let mut got = Got::default();
    got.read(&mut stream, 1);

    assert_eq!(got.positions, [2 * BLOCK + 7]);
    assert_eq!(got.events.len(), 2, "started, and where: {:?}", got.events);
    assert_eq!(server.metering().counters().expect("counters").gaps.get(), 0);
}

#[test]
fn listeners_hear_on_after_the_recording_stops() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    server.input().release(UMC202HD_ID, 4);
    let mut got = Got::default();
    got.read(&mut stream, 4);
    got.end(&mut stream);

    assert_eq!(got.events.last(), Some(&EventOwned::Stopped { cause: StopCauseOwned::Caller }));
    assert!(matches!(stream.next(Duration::ZERO), Err(RefusalOwned::WrongState { .. })), "nothing follows");
    assert_eq!(server.activity(), Activity::Listening, "before the recording is dropped");
    server.input().release(UMC202HD_ID, 2);
    let live = heard(&mut listener, |live| live.counters.blocks.get() == 2);
    assert_eq!(live.counters.position.map(Index::get), Some(6 * BLOCK), "the same stream");
    assert_eq!(server.input().opens(), 1);
}

#[test]
fn a_recording_with_no_listener_left_closes_the_card() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let listener = at_48k(&server);
    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    drop(listener);
    server.input().release(UMC202HD_ID, 1);
    let mut got = Got::default();
    got.read(&mut stream, 1);
    got.end(&mut stream);
    drop(stream);
    assert_eq!(server.activity(), Activity::Closed);
    assert!(!server.input().streaming(UMC202HD_ID));
}

#[test]
fn a_card_unplugged_while_recording_ends_the_recording_and_its_listeners() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");

    server.input().unplug(UMC202HD_ID).expect("unplugs");
    let mut got = Got::default();
    got.read(&mut stream, 1);
    assert_eq!(got.events.last(), Some(&EventOwned::Stopped { cause: StopCauseOwned::DeviceGone }));
    drop(stream);

    assert_eq!(last(&mut listener).counters.stopped, Some(StopCauseOwned::DeviceGone));
    assert_eq!(server.activity(), Activity::Closed);
}

#[test]
fn a_card_unplugged_before_a_joining_recording_starts_refuses_the_start() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    choose(&server, 48_000);
    let mut stream = server.open().expect("opens");
    server.input().unplug(UMC202HD_ID).expect("unplugs");
    last(&mut listener);
    assert_eq!(stream.start(), Err(RefusalOwned::EndpointGone));
    drop(stream);
    assert_eq!(server.activity(), Activity::Closed);
}

#[test]
fn a_recording_at_another_format_opens_the_stream_again() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    choose(&server, 96_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    server.input().release(UMC202HD_ID, 2);
    let mut got = Got::default();
    got.read(&mut stream, 2);

    assert_eq!(server.input().opens(), 2);
    assert_eq!(got.positions, [0, 960], "from the start of its own stream");
    let live = heard(&mut listener, |live| live.counters.blocks.get() == 2);
    assert_eq!(live.counters.info.format, format(96_000), "the listener reads the recording's levels");
    let late = at_48k(&server);
    assert_eq!(late.info().format, format(96_000), "a recording keeps its format");
}

#[test]
fn a_recording_refused_leaves_the_listeners_their_stream() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    choose(&server, 8_000);
    assert!(matches!(server.open(), Err(RefusalOwned::FormatRefused { .. })));
    assert_eq!(server.activity(), Activity::Listening);
    server.input().release(UMC202HD_ID, 2);
    let live = heard(&mut listener, |live| live.counters.blocks.get() == 2);
    assert_eq!(live.counters.info.format, format(48_000));
}

#[test]
fn a_listener_at_another_format_opens_the_stream_again_for_all() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut first = at_48k(&server);
    let second = server.listen(format(96_000), Period::Default, false).expect("listens");
    assert_eq!(second.info().format, format(96_000));
    heard(&mut first, |live| live.counters.info.format == format(96_000));

    let refused = server.listen(format(8_000), Period::Default, false);
    assert!(matches!(refused, Err(RefusalOwned::FormatRefused { .. })));
    heard(&mut first, |live| live.counters.info.format == format(96_000));
    assert_eq!(server.activity(), Activity::Listening, "a refused one ends nobody's stream");
}

#[test]
fn another_programs_card_is_taken_only_when_asked() {
    let server = stepped(FakeEndpoint::umc202hd().used_by(4_711, "audacity"), FOREVER);
    let users = server.in_use().expect("reads");
    assert_eq!(users.iter().map(ToString::to_string).collect::<Vec<_>>(), ["audacity"]);

    let refused = server.listen(format(48_000), Period::Default, false).expect_err("in use");
    assert!(matches!(&refused, RefusalOwned::Held { sessions, .. } if sessions.len() == 1), "{refused:?}");
    assert!(refused.to_string().contains("audacity (process 4711)"), "{refused}");
    assert_eq!((server.input().opens(), server.activity()), (0, Activity::Closed), "nothing was touched");

    server.listen(format(48_000), Period::Default, true).expect("takes it");
    assert_eq!(server.in_use().expect("reads"), []);
}

#[test]
fn a_program_that_does_not_let_go_is_named_when_its_card_is_asked_for() {
    let mut endpoint = FakeEndpoint::umc202hd().used_by(4_711, "audacity");
    endpoint.held = true;
    let server = stepped(endpoint, FOREVER);
    let refused = server.listen(format(48_000), Period::Default, true).expect_err("held");
    assert!(refused.to_string().contains("audacity"), "{refused}");
}

#[test]
fn an_idle_sound_server_leaves_the_card_free() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let idle = SessionOwned {
        process: 9,
        name: "pipewire".to_owned(),
        state: SessionState::Inactive,
    };
    server.input().set_sessions(UMC202HD_ID, vec![idle]).expect("sets");
    assert_eq!(server.in_use().expect("reads"), []);
    at_48k(&server);
}

#[test]
fn clearing_is_one_listeners_own() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let (mut clears, mut keeps) = (at_48k(&server), at_48k(&server));
    server.input().release(UMC202HD_ID, 10);
    heard(&mut clears, |live| live.counters.blocks.get() == 10);
    let recorded = server.metering().levels();
    // zeros from here on, so what is held is what was held before
    server.set_mute(true).expect("mutes");
    server.input().release(UMC202HD_ID, 2);
    heard(&mut keeps, |live| live.counters.blocks.get() == 12);

    clears.clear();

    let held = |live: Option<LiveOwned>| live.expect("live").levels.expect("levels").channels[0].held.get();
    assert!((held(clears.live()) - SILENCE_DBFS).abs() < 0.01);
    assert!(held(keeps.live()) > -1.0, "another listener's stays");
    assert!(held(server.metering().live()) > -1.0, "and the stream's own");
    assert!(recorded.is_some());
}

#[test]
fn a_gain_the_backend_fixes_while_open_is_set_between_two_listening_streams() {
    let server = stepped(FakeEndpoint::umc202hd().fixed_while_open(), FOREVER);
    let mut listener = at_48k(&server);
    let gain = Gain::try_new(-6.0).expect("finite");

    server.set_gain(gain, None).expect("sets it with the stream closed");
    assert_eq!((server.input().opens(), server.activity()), (2, Activity::Listening));
    server.reprobe().expect("a probe takes the card for a moment too");
    server.input().release(UMC202HD_ID, 2);
    heard(&mut listener, |live| live.counters.blocks.get() == 2);

    choose(&server, 48_000);
    let _recording = server.open().expect("opens");
    assert!(matches!(server.set_gain(gain, None), Err(RefusalOwned::WrongState { .. })), "not while recording");
}

/// The samples and events of a recording of `blocks` blocks from the start of the stream.
fn record(server: &Server, blocks: usize) -> Got {
    choose(server, 48_000);
    let mut stream = server.open().expect("opens");
    stream.start().expect("starts");
    server.input().release(UMC202HD_ID, u64::try_from(blocks).expect("few"));
    let mut got = Got::default();
    got.read(&mut stream, blocks);
    got.end(&mut stream);
    got
}

#[test]
fn a_recording_is_the_same_with_many_listeners_one_of_them_stuck() {
    const BLOCKS: usize = 500;
    const LISTENERS: usize = 16;
    let alone = record(&stepped(FakeEndpoint::umc202hd(), FOREVER), BLOCKS);

    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut stuck = at_48k(&server);
    let never = at_48k(&server);
    let mut readers: Vec<Listener> = (0..LISTENERS).map(|_| at_48k(&server)).collect();
    let (free, waits) = sync_channel::<()>(0);
    let (is_stuck, once_stuck) = sync_channel(1);
    let watched = std::thread::scope(|scope| {
        let stuck = scope.spawn(move || {
            block_on(poll_fn(|cx| stuck.poll_live(cx))).expect("a reading");
            is_stuck.send(()).expect("the test waits");
            // in the middle of its reading until the recording is over
            waits.recv().expect("freed at the end");
            stuck
        });
        for listener in &mut readers {
            scope.spawn(move || {
                let full = u64::try_from(BLOCKS).expect("few");
                heard(listener, |live| live.counters.blocks.get() == full || live.counters.stopped.is_some());
            });
        }
        once_stuck.recv().expect("it got stuck");
        choose(&server, 48_000);
        let mut stream = server.open().expect("opens");
        stream.start().expect("starts");
        server.input().release(UMC202HD_ID, u64::try_from(BLOCKS).expect("few"));
        let mut got = Got::default();
        got.read(&mut stream, BLOCKS);
        let counters = server.metering().counters().expect("counters");
        assert_eq!((counters.gaps.get(), counters.overruns.get(), counters.events_lost.get()), (0, 0, 0));
        free.send(()).expect("it waits");
        let stuck = stuck.join().expect("no panic");
        (got, stuck, stream)
    });
    let (mut got, stuck, mut stream) = watched;
    got.end(&mut stream);
    drop((stuck, never));

    assert_eq!(server.input().opens(), 1, "one stream for all of it");
    assert_eq!(got.positions, alone.positions, "no gap");
    assert_eq!(got.samples, alone.samples, "and the same samples");
    assert_eq!(got.events.len(), alone.events.len() + 1, "besides where it joined: {:?}", got.events);
}

#[test]
fn without_a_block_nothing_is_ready() {
    let server = stepped(FakeEndpoint::umc202hd(), FOREVER);
    let mut listener = at_48k(&server);
    heard(&mut listener, |live| live.counters.started.is_some());
    let again = block_on(poll_fn(|cx| Poll::Ready(listener.poll_live(cx))));
    assert!(again.is_pending());
}
