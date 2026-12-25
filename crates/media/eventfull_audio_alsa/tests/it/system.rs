use std::time::{Duration, Instant};

use eventfull_audio_alsa::AlsaInput;
use eventfull_audio_in::{AudioInput, CaptureStream, Captured, Container, EventOwned, Format, Period, RefusalOwned, StopCauseOwned};

/// The variable naming the capture device `captures_from_a_card` records from, as `hw:CARD=Generic_1,DEV=0`.
const CARD_VARIABLE: &str = "EVENTFULL_ALSA_DEVICE";

/// How long `captures_from_a_card` records.
const CAPTURE: Duration = Duration::from_secs(2);

#[test]
fn endpoints_list_without_error() {
    let endpoints = AlsaInput::new().endpoints().expect("the endpoint list");
    assert!(endpoints.iter().all(|e| !e.default), "ALSA names no default capture device: {endpoints:?}");
    assert!(
        endpoints.iter().all(|e| e.id.starts_with("hw:CARD=") || e.id.starts_with("pulse:")),
        "every id names a hw: device or a sound server's input: {endpoints:?}"
    );
}

#[test]
fn an_unknown_id_is_no_such_endpoint() {
    let input = AlsaInput::new();
    for id in ["hw:CARD=NoSuchCard,DEV=0", "plughw:0,0", "default"] {
        let no_such = RefusalOwned::NoSuchEndpoint { id: id.to_owned() };
        assert_eq!(input.probe(id).expect_err("no device has the id"), no_such);
        assert_eq!(input.state(id).expect_err("no device has the id"), no_such);
        let open = input.open(id, Format::int(48_000, 2, Container::bounded(16), 16), Period::Default);
        assert_eq!(open.err(), Some(no_such));
    }
}

/// Records from the device `EVENTFULL_ALSA_DEVICE` names at 48 kHz, 2 channels of 32 bits, taking the card from a
/// sound server that holds it: every frame in order, no gap, stopped by the caller.
#[test]
#[ignore = "needs a capture device named by EVENTFULL_ALSA_DEVICE taking 48 kHz, 2 ch, S32_LE"]
fn captures_from_a_card() {
    let id = std::env::var(CARD_VARIABLE).expect("EVENTFULL_ALSA_DEVICE names a capture device");
    let format = Format::int(48_000, 2, Container::bounded(32), 32);
    let mut stream = AlsaInput::new().open(&id, format, Period::Default).expect("the device opens");
    stream.start().expect("the stream starts");
    let (mut next, mut started, mut gaps) = (0u64, false, 0u32);
    let until = Instant::now() + CAPTURE;
    while Instant::now() < until {
        match stream.next(Duration::from_millis(100)).expect("the stream reads") {
            Some(Captured::Block(block)) => {
                assert_eq!(block.position.get(), next, "blocks follow one another");
                assert_eq!(block.samples.len(), block.frames.get() as usize * 8, "a block holds its frames");
                assert!(!block.flags.discontinuity, "no block is flagged");
                next += u64::from(block.frames.get());
            }
            Some(Captured::Event(EventOwned::Started { .. })) => started = true,
            Some(Captured::Event(EventOwned::Discontinuity { .. })) => gaps += 1,
            Some(Captured::Event(event)) => assert!(!matches!(event, EventOwned::Stopped { .. }), "the stream runs: {event:?}"),
            None => {}
        }
    }
    stream.stop().expect("the stream stops");
    let mut cause = None;
    while let Some(captured) = stream.next(Duration::from_millis(100)).expect("the stream reads") {
        if let Captured::Event(EventOwned::Stopped { cause: stopped }) = captured {
            cause = Some(stopped);
            break;
        }
    }
    assert!(started, "the stream told its start");
    assert_eq!(gaps, 0, "no gap");
    assert!(next >= 48_000, "about two seconds of frames: {next}");
    assert_eq!(cause, Some(StopCauseOwned::Caller));
}
