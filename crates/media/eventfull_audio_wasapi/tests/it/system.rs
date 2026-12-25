use eventfull_audio_in::Container;
use eventfull_audio_in::{AudioInput, Format, Period, RefusalOwned};
use eventfull_audio_wasapi::WasapiInput;

const NO_SUCH: &str = "{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}";

#[test]
fn endpoints_list_without_error() {
    let endpoints = WasapiInput::new().endpoints().expect("the endpoint list");
    assert!(
        endpoints.iter().filter(|e| e.default).count() <= 1,
        "at most one default capture endpoint: {endpoints:?}"
    );
}

#[test]
fn an_unknown_id_is_no_such_endpoint() {
    let input = WasapiInput::new();
    let no_such = RefusalOwned::NoSuchEndpoint { id: NO_SUCH.to_owned() };
    assert_eq!(input.probe(NO_SUCH).expect_err("no endpoint has the id"), no_such);
    assert_eq!(input.state(NO_SUCH).expect_err("no endpoint has the id"), no_such);
    let open = input.open(NO_SUCH, Format::int(48_000, 2, Container::bounded(16), 16), Period::Default);
    assert_eq!(open.err(), Some(no_such));
}
