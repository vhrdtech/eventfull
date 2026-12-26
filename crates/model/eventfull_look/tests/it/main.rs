//! What a module says about how its items are shown, and what an app takes of it.

use eventfull_look::{Look, LookError, LookOwned, LookPart, Severity, TextPart, parts};
use shrink_wrap::prelude::*;

mod show;

fn checked(look: &LookOwned) -> Result<(), LookError> {
    let bytes = look.to_ww_bytes_owned().expect("a look that writes");
    Look::from_ww_bytes(&bytes).expect("its own bytes").check()
}

#[test]
fn a_look_of_an_author_passes_its_check() {
    let look = LookOwned::line("{address:x} {{ {data}")
        .holds("Calls", "Calls on the bus.")
        .label("{address:x}")
        .key("{address}")
        .class("kind", "Read", 1)
        .severity("status.ok", "false", Severity::Error)
        .row("Address", "{address:x}")
        .field("address", "address", "The address of the device.");
    assert_eq!(checked(&look), Ok(()));
}

#[test]
fn a_text_falls_into_its_parts() {
    let address = TextPart::Field { path: "a.b", format: "x" };
    let whole: Option<Vec<_>> = parts("at {a.b:x}}}").collect();
    assert_eq!(whole, Some(vec![TextPart::Text("at "), address, TextPart::Text("}")]));
}

#[test]
fn what_cannot_be_shown_is_named() {
    let line = |text: &str| checked(&LookOwned::line(text));
    for wrong in ["", " ", "{", "}", "{}", "{a", "{a..b}", "{a:z}", "{a b}", "red \u{202e} text"] {
        assert_eq!(line(wrong), Err(LookError::Part(LookPart::Line)), "{wrong:?}");
    }
    assert_eq!(line(&"x".repeat(eventfull_look::TEXT_MAX + 1)), Err(LookError::Part(LookPart::Line)));
    let zero = LookOwned::line("x").class("kind", "Read", 0);
    assert_eq!(checked(&zero), Err(LookError::Part(LookPart::Classes)), "class 0 is the usual one");
}
