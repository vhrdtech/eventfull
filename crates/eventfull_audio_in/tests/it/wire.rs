use eventfull_audio_in::{AudioInput, FakeEndpoint, FakeInput, Format, ProbeOwned, RefusalOwned, UMC202HD_ID};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

#[test]
fn a_probe_and_a_refusal_survive_the_wire() {
    let probe = FakeInput::new(FakeEndpoint::umc202hd()).probe(UMC202HD_ID).expect("probes");
    let bytes = probe.to_ww_bytes_owned().expect("encodes");
    assert_eq!(ProbeOwned::from_ww_bytes_owned(&bytes).expect("decodes"), probe);

    let refusal = RefusalOwned::FormatRefused {
        asked: Format::float(48_000, 2, 32),
        accepted: probe.formats,
        held: probe.same_device,
    };
    let bytes = refusal.to_ww_bytes_owned().expect("encodes");
    assert_eq!(RefusalOwned::from_ww_bytes_owned(&bytes).expect("decodes"), refusal);
}
