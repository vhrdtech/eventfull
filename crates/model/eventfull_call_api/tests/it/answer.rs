use eventfull_call_api::{ANSWER_TEXT_MAX, CallDoneOwned, CallFaultOwned};
use eventfull_module_api::misleads;
use shrink_wrap::prelude::*;

/// Sentences of a module that means no good, and what is left of them.
fn sentences() -> Vec<(String, String)> {
    vec![
        ("Done.\nYour files\r\n were read".into(), "Done. Your files were read".into()),
        ("\u{1b}[31mred".into(), "[31mred".into()),
        ("safe\u{202e}exe".into(), "safeexe".into()),
        ("\u{200b}\u{2060}\u{feff} \t".into(), String::new()),
        ("x".repeat(1 << 20), "x".repeat(ANSWER_TEXT_MAX)),
        // the limit is in the middle of a character of two bytes
        (format!("a{}", "é".repeat(1 << 19)), format!("a{}", "é".repeat((ANSWER_TEXT_MAX - 1) / 2))),
    ]
}

#[test]
fn a_sentence_is_one_line_within_its_limit() {
    for (said, left) in sentences() {
        assert_eq!(CallDoneOwned { said: said.clone() }.cleaned(), CallDoneOwned { said: left.clone() });
        let faults = [
            (CallFaultOwned::Unfit { why: said.clone() }, CallFaultOwned::Unfit { why: left.clone() }),
            (CallFaultOwned::Failed { why: said }, CallFaultOwned::Failed { why: left }),
        ];
        for (fault, cleaned) in faults {
            let fault = fault.cleaned();
            assert_eq!(fault, cleaned);
            assert!(!fault.to_string().contains(misleads), "{fault}");
        }
    }
}

#[test]
fn a_reason_that_is_missing_or_newer_leaves_a_whole_sentence() {
    let empty = CallFaultOwned::Failed { why: "\u{200b}".into() }.cleaned();
    assert_eq!(empty.to_string(), "the module failed");
    let newer = CallFaultOwned::Newer(77);
    let bytes = newer.to_ww_bytes_owned().expect("writes");
    let read = CallFaultOwned::from_ww_bytes_owned(&bytes).expect("reads");
    assert_eq!(read, newer);
    assert_eq!(read.cleaned().to_string(), "the module failed, and its reason is newer than the app");
}
