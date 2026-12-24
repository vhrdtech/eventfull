use std::time::Duration;

use eventfull_audio_in::Container;
use eventfull_audio_in::{
    AudioInput, CaptureStream, Captured, EventOwned, FakeEndpoint, FakeInput, FakeStep, Format, Period, Presence, RefusalOwned,
    SameDeviceOwned, StopCauseOwned, UMC202HD_ID, fake_samples,
};
use exact_units::{Count, Fixed, Index, Nanos};

/// The event a fake stream starts with.
const STARTED: EventOwned = EventOwned::Started { at: Nanos::new(1_000_000) };

/// Everything a stream delivers until it ends or `blocks` blocks came, then stopped by the caller.
fn drain(stream: &mut impl CaptureStream, blocks: usize) -> (Vec<EventOwned>, Vec<(u64, Vec<u8>)>) {
    let mut events = Vec::new();
    let mut got = Vec::new();
    loop {
        if got.len() == blocks {
            stream.stop().expect("stops");
        }
        match stream.next(Duration::ZERO) {
            Ok(Some(Captured::Block(b))) => got.push((b.position.get(), b.samples.as_slice().to_vec())),
            Ok(Some(Captured::Event(e))) => {
                let end = matches!(e, EventOwned::Stopped { .. });
                events.push(e);
                if end {
                    return (events, got);
                }
            }
            Ok(None) => panic!("a running fake never waits"),
            Err(e) => panic!("{e}"),
        }
    }
}

fn umc() -> FakeInput {
    FakeInput::new(FakeEndpoint::umc202hd())
}

#[test]
fn a_refused_format_names_every_format_the_device_takes() {
    let asked = Format::int(96_000, 2, Container::bounded(24), 24);
    let Err(RefusalOwned::FormatRefused { asked: a, accepted, held }) = umc().open(UMC202HD_ID, asked, Period::Default) else {
        panic!("a 24-bit container is refused");
    };
    assert_eq!(a, asked);
    assert_eq!(held, [], "nobody plays on the device");
    assert_eq!(accepted.len(), 6);
    assert!(accepted.iter().all(|f| f.container.get() == 32 && f.valid.get() == 24 && f.channels.get() == 2));
    let text = RefusalOwned::FormatRefused { asked: a, accepted, held }.to_string();
    assert!(
        text.starts_with("the device does not take 96000 Hz 2 ch int 24/24 mask 0x0; it takes 44100 Hz 2 ch int 24/32 mask 0x3"),
        "{text}"
    );
}

#[test]
fn an_invalid_format_and_a_short_period_are_refused_before_the_device() {
    let input = umc();
    assert!(matches!(
        input.open(UMC202HD_ID, Format::int(96_000, 2, Container::bounded(32), 33), Period::Default),
        Err(RefusalOwned::InvalidFormat { .. })
    ));
    let short = Period::Asked { period: exact_units::Nanos::new(1_000_000) };
    assert!(matches!(
        input.open(UMC202HD_ID, Format::int(96_000, 2, Container::bounded(32), 24).with_mask(3), short),
        Err(RefusalOwned::PeriodRefused { .. })
    ));
    assert!(matches!(
        input.open("nope", Format::int(96_000, 2, Container::bounded(32), 24), Period::Default),
        Err(RefusalOwned::NoSuchEndpoint { .. })
    ));
}

#[test]
fn a_held_device_is_in_use() {
    let mut e = FakeEndpoint::umc202hd();
    e.held = true;
    let format = Format::int(48_000, 2, Container::bounded(32), 24).with_mask(3);
    assert!(matches!(FakeInput::new(e).open(UMC202HD_ID, format, Period::Default), Err(RefusalOwned::InUse)));
}

#[test]
fn blocks_are_contiguous_and_carry_the_device_samples() {
    let format = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(3);
    let mut s = umc().open(UMC202HD_ID, format, Period::Default).expect("opens");
    assert_eq!(s.info().buffer.get(), 960);
    s.start().expect("starts");
    let (events, blocks) = drain(&mut s, 100);
    assert_eq!(events, [STARTED, EventOwned::Stopped { cause: StopCauseOwned::Caller }]);
    for (i, (position, samples)) in blocks.iter().enumerate() {
        assert_eq!(*position, i as u64 * 960);
        assert_eq!(*samples, fake_samples(format, *position, 960));
    }
    assert!(matches!(s.next(Duration::ZERO), Err(RefusalOwned::WrongState { .. })));
}

#[test]
fn gaps_flags_and_overruns_arrive_before_their_block() {
    let e = FakeEndpoint::umc202hd()
        .with_step(2, FakeStep::Skip(100))
        .with_step(4, FakeStep::Flag)
        .with_step(6, FakeStep::Overrun(960));
    let format = Format::int(192_000, 2, Container::bounded(32), 24).with_mask(3);
    let mut s = FakeInput::new(e).open(UMC202HD_ID, format, Period::Minimum).expect("opens");
    assert_eq!(s.info().buffer.get(), 576);
    s.start().expect("starts");
    let (events, blocks) = drain(&mut s, 8);
    assert_eq!(
        events[1..4],
        [
            EventOwned::Discontinuity {
                at: Index::new(2 * 576 + 100),
                lost: Some(Count::new(100)),
                flagged: false
            },
            EventOwned::Discontinuity {
                at: Index::new(4 * 576 + 100),
                lost: Some(Count::new(0)),
                flagged: true
            },
            EventOwned::Overrun { at: Index::new(6 * 576 + 100), frames: Count::new(960) },
        ]
    );
    assert_eq!(blocks[6].0, 6 * 576 + 100 + 960);
}

#[test]
fn a_device_going_away_ends_the_stream() {
    let e = FakeEndpoint::umc202hd().with_step(3, FakeStep::Gone);
    let mut s = FakeInput::new(e)
        .open(UMC202HD_ID, Format::int(44_100, 2, Container::bounded(32), 24).with_mask(3), Period::Default)
        .expect("opens");
    s.start().expect("starts");
    let (events, blocks) = drain(&mut s, 100);
    assert_eq!(blocks.len(), 3);
    assert_eq!(events.last(), Some(&EventOwned::Stopped { cause: StopCauseOwned::DeviceGone }));
}

#[test]
fn a_probe_lists_quirks_by_usb_id_and_driver() {
    let p = umc().probe(UMC202HD_ID).expect("probes");
    assert_eq!(p.formats.len(), 6);
    assert_eq!(p.quirks.len(), 2);
    assert_eq!(p.periods.min.get(), 3_000_000);
}

#[test]
fn a_device_stamping_at_the_block_end_has_a_start_offset_and_no_gap() {
    let format = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(3);
    let mut s = FakeInput::new(FakeEndpoint::umc202hd().stamping_at_end())
        .open(UMC202HD_ID, format, Period::Default)
        .expect("opens");
    s.start().expect("starts");
    let (events, blocks) = drain(&mut s, 3);
    assert_eq!(events[..2], [STARTED, EventOwned::StartOffset { frames: Count::new(960) }]);
    assert_eq!(events.len(), 3, "only the stop follows: {events:?}");
    assert_eq!(blocks.iter().map(|b| b.0).collect::<Vec<_>>(), [960, 1920, 2880]);
    assert_eq!(blocks[0].1, fake_samples(format, 0, 960), "the first block holds the first frames");
}

#[test]
fn a_format_refused_while_the_device_plays_names_who_holds_it() {
    let playing = FakeInput::new(FakeEndpoint::umc202hd().while_playing(Fixed::new(48_000), 4711));
    let asked = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(3);
    let refused = playing
        .open(UMC202HD_ID, asked, Period::Default)
        .expect_err("the device runs at 48 kHz")
        .to_string();
    assert_eq!(
        refused,
        "the device does not take 96000 Hz 2 ch int 24/32 mask 0x3; it takes 48000 Hz 2 ch int 24/32 mask 0x3; the same device's render \
         endpoint Speakers (UMC202HD 192k) is in use at 48000 Hz by process 4711, so other rates may be refused until it stops"
    );
    let state = playing.state(UMC202HD_ID).expect("reads");
    assert!(state.same_device.iter().all(SameDeviceOwned::streaming));
    let at_48k = Format::int(48_000, 2, Container::bounded(24), 24).with_mask(3);
    let Err(RefusalOwned::FormatRefused { held, .. }) = playing.open(UMC202HD_ID, at_48k, Period::Default) else {
        panic!("a 24-bit container is refused");
    };
    assert_eq!(held, [], "the rate is not why");
}

#[test]
fn an_unplugged_endpoint_is_listed_as_not_present() {
    let input = FakeInput::new(FakeEndpoint::umc202hd());
    let presence = || input.endpoints().expect("lists").remove(0).presence;

    assert_eq!(presence(), Presence::Active);
    input.unplug(UMC202HD_ID).expect("the card is there");
    assert_eq!(presence(), Presence::NotPresent, "as its state tells");
    input.plug(UMC202HD_ID).expect("the card is known");
    assert_eq!(presence(), Presence::Active);
}
