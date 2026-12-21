use eventfull_audio_in::{AudioInput, Container, Format, Gain, MissingOwned, NoBackend, Period, RefusalOwned};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

#[test]
fn a_system_without_a_backend_lists_nothing_and_says_why() {
    let input = NoBackend::new(MissingOwned::NotBuilt {
        system: "Linux".to_owned(),
        through: "ALSA or PipeWire".to_owned(),
    });
    let refused = RefusalOwned::NoBackend { why: input.why().clone() };
    assert_eq!(input.endpoints(), Err(refused.clone()));
    assert_eq!(input.probe("any").err(), Some(refused.clone()));
    assert_eq!(input.state("any").err(), Some(refused.clone()));
    let format = Format::float(48_000, 2, Container::bounded(32));
    assert_eq!(input.open("any", format, Period::Default).err(), Some(refused.clone()));
    assert_eq!(input.set_mute("any", true), Err(refused.clone()));
    assert_eq!(input.set_gain("any", Gain::try_new(0.0).expect("finite"), None), Err(refused.clone()));
    assert_eq!(input.watch("any", Box::new(|_| {})).err(), Some(refused.clone()));
    assert_eq!(
        refused.to_string(),
        "no sound backend here: no capture backend for Linux through ALSA or PipeWire is built yet"
    );
}

#[test]
fn the_reason_names_the_system_this_build_runs_on() {
    let here = MissingOwned::here();
    if cfg!(windows) {
        assert_eq!(here, None, "WASAPI serves Windows");
    } else if cfg!(target_os = "linux") {
        assert_eq!(
            here,
            Some(MissingOwned::NotBuilt {
                system: "Linux".to_owned(),
                through: "ALSA or PipeWire".to_owned()
            })
        );
    } else {
        assert!(here.is_some(), "no backend serves this system");
    }
    assert_eq!(NoBackend::here().map(|input| input.why().clone()), here);
}

#[test]
fn a_refusal_for_no_backend_survives_the_wire() {
    for why in [
        MissingOwned::Browser,
        MissingOwned::NotBuilt { system: "macOS".to_owned(), through: "Core Audio".to_owned() },
    ] {
        let refusal = RefusalOwned::NoBackend { why };
        let bytes = refusal.to_ww_bytes_owned().expect("encodes");
        assert_eq!(RefusalOwned::from_ww_bytes_owned(&bytes).expect("decodes"), refusal);
    }
    assert_eq!(
        MissingOwned::Browser.to_string(),
        "a web browser gives a page no sound card; the native program lists them"
    );
}
