use std::time::Duration;

use eventfull_audio_in::Container;
use eventfull_audio_in::{
    AudioInput, BlockMark, CaptureStream, Captured, ChannelSetupOwned, EndpointOwned, EventOwned, FakeEndpoint, FakeInput, FakeStep,
    Format, InputKind, Period, Presence, ProbeOwned, RefusalOwned, Remote, SetupOwned, SourceOwned, StopCauseOwned, UMC202HD_ID,
};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

#[test]
fn an_endpoint_s_remote_reason_survives_the_wire() {
    let endpoint = EndpointOwned {
        id: UMC202HD_ID.to_owned(),
        name: "Remote Audio".to_owned(),
        device: "Remote Audio".to_owned(),
        usb: None,
        driver: None,
        presence: Presence::Active,
        default: true,
        remote: Some(Remote::Session),
        modes: None,
    };
    let bytes = endpoint.to_ww_bytes_owned().expect("encodes");
    assert_eq!(EndpointOwned::from_ww_bytes_owned(&bytes).expect("decodes"), endpoint);
}

#[test]
fn a_probe_and_a_refusal_survive_the_wire() {
    let probe = FakeInput::new(FakeEndpoint::umc202hd()).probe(UMC202HD_ID).expect("probes");
    let bytes = probe.to_ww_bytes_owned().expect("encodes");
    assert_eq!(ProbeOwned::from_ww_bytes_owned(&bytes).expect("decodes"), probe);

    let refusal = RefusalOwned::FormatRefused {
        asked: Format::float(48_000, 2, Container::bounded(32)),
        accepted: probe.formats,
        held: probe.same_device,
    };
    let bytes = refusal.to_ww_bytes_owned().expect("encodes");
    assert_eq!(RefusalOwned::from_ww_bytes_owned(&bytes).expect("decodes"), refusal);
}

#[test]
fn what_a_recording_keeps_survives_the_wire() {
    let input = FakeInput::new(FakeEndpoint::umc202hd().with_step(1, FakeStep::Skip(3)).with_step(2, FakeStep::Gone));
    let mut stream = input
        .open(UMC202HD_ID, Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3), Period::Default)
        .expect("opens");
    let endpoint = input.endpoints().expect("lists").remove(0);
    let source = SourceOwned::new(
        stream.info().clone(),
        endpoint,
        input.state(UMC202HD_ID).expect("state"),
        "line input, gain at 12 o'clock",
    )
    .with_setup(SetupOwned {
        channels: vec![ChannelSetupOwned {
            input: InputKind::Instrument,
            phantom: Some(false),
            ..ChannelSetupOwned::default()
        }],
    });
    let bytes = source.to_ww_bytes_owned().expect("encodes");
    assert_eq!(SourceOwned::from_ww_bytes_owned(&bytes).expect("decodes"), source);

    stream.start().expect("starts");
    let mut marks = Vec::new();
    loop {
        match stream.next(Duration::ZERO).expect("delivers").expect("never waits") {
            Captured::Block(block) => {
                let mark = BlockMark::from(&block);
                let bytes = mark.to_ww_bytes_owned().expect("encodes");
                assert_eq!(BlockMark::from_ww_bytes_owned(&bytes).expect("decodes"), mark);
                marks.push((mark.position.get(), mark.frames.get()));
            }
            Captured::Event(event) => {
                let bytes = event.to_ww_bytes_owned().expect("encodes");
                assert_eq!(EventOwned::from_ww_bytes_owned(&bytes).expect("decodes"), event);
                if event == (EventOwned::Stopped { cause: StopCauseOwned::DeviceGone }) {
                    break;
                }
            }
        }
    }
    assert_eq!(marks, [(0, 960), (963, 960)]);
}
