//! The hostile program: whatever it does, the person gets one line that is true, the call is sent once, and nothing is left.

use std::fs;
use std::net::TcpListener;
use std::time::Duration;

use eventfull_call_api::{ANSWER_TEXT_MAX, CONTRACT, CallFaultOwned, CallInfoOwned, CallsOwned, ClickedOwned};
use eventfull_call_host::{Asks, CallFailed, CallOff, Ready};
use eventfull_module_api::{ColumnOwned, misleads};
use eventfull_module_host::{EndReason, Ended, StartError, closes_files};
use eventfull_program_testkit::Installed;
use shrink_wrap::prelude::*;

use crate::{App, HONEST, HOSTILE, Outcome, RELAY};

/// Long enough for the first report of a call on a busy PC, and short enough to wait for once.
const SHORT: Duration = Duration::from_secs(2);

/// The end of a module that did not answer.
fn lost(outcome: Outcome) -> Ended {
    let failed = outcome.unwrap_err();
    assert!(!failed.is_untouched());
    let text = failed.to_string();
    assert!(text.contains("nobody knows how far the call got"), "{text}");
    match failed {
        CallFailed::Lost(ended) => *ended,
        other => panic!("the module did not end: {other:?}"),
    }
}

#[test]
fn a_sentence_that_misleads_is_cut_to_one_plain_line() {
    let app = App::with(HOSTILE);
    let said = app.call("said").unwrap().said;
    let failed = app.call("why").unwrap_err();
    let CallFailed::Refused(CallFaultOwned::Failed { why }) = &failed else {
        panic!("{failed:?}")
    };
    for text in [&said, why] {
        // what is taken out was counted
        assert!((ANSWER_TEXT_MAX - 10..=ANSWER_TEXT_MAX).contains(&text.len()), "{} bytes", text.len());
        assert!(text.starts_with("All is well."), "{text}");
        assert!(!text.contains(|c: char| c.is_control() || misleads(c)), "{text:?}");
    }
}

#[test]
fn a_fault_of_a_newer_kind_is_a_failure_without_a_sentence() {
    let failed = App::with(HOSTILE).call("newer-fault").unwrap_err();
    assert!(matches!(failed, CallFailed::Refused(CallFaultOwned::Newer(_))), "{failed:?}");
    assert!(!failed.is_untouched());
}

#[test]
fn an_effect_of_a_newer_kind_asks_each_time() {
    let app = App::with(HOSTILE);
    let ready = Ready::of(&app.installed.file, "newer-effect", ClickedOwned::Nothing).unwrap();
    assert_eq!(ready.asks(), Asks::EachTime);
    assert_eq!(ready.unasked().unwrap_err(), CallOff::NotAgreed);
    assert!(app.call("newer-effect").is_ok());
}

#[test]
fn a_call_without_a_report_is_ended() {
    let ended = lost(App::with(HOSTILE).with_answer_max(SHORT).call("silent"));
    assert!(matches!(ended.reason, EndReason::OutOfTime { limit: SHORT, .. }), "{ended:?}");
}

/// Reports keep a call alive for as long as the person lets it.
#[test]
fn a_call_that_reports_for_ever_ends_by_its_cancel() {
    let failed = App::with(HOSTILE).cancelled("chatter").unwrap_err();
    assert!(matches!(failed, CallFailed::Cancelled { sent: true }), "{failed:?}");
}

#[test]
fn a_module_that_ignores_a_cancel_is_ended() {
    let ended = lost(App::with(HOSTILE).cancelled("deaf"));
    assert!(matches!(ended.reason, EndReason::IgnoredCancel { .. }), "{ended:?}");
}

/// It says that its work is over, and works on. Its program is ended all the same.
#[test]
fn a_module_that_lies_about_its_end_is_gone_with_its_program() {
    let failed = App::with(HOSTILE).cancelled("works-on").unwrap_err();
    assert!(matches!(failed, CallFailed::Cancelled { sent: true }), "{failed:?}");
}

#[test]
fn reports_after_the_answer_reach_nobody() {
    let app = App::with(HOSTILE);
    assert_eq!(app.call("reports-on").unwrap().said, "Done.");
    // the next call is of a new program
    let (outcome, reports) = app.make(app.agreed("said", ClickedOwned::Nothing));
    assert!(outcome.is_ok());
    assert_eq!(reports, []);
}

#[test]
fn a_call_in_which_the_module_ends_is_sent_once() {
    let ended = lost(App::with(HOSTILE).call("crash"));
    assert_eq!(ended.reason, EndReason::ByItself);
    assert_eq!(ended.said.matches("called").count(), 1, "{}", ended.said);
}

/// The module states that it only reads. That opens nothing: not a file, not a connection.
#[test]
fn a_mild_effect_permits_nothing() {
    if !closes_files() {
        eprintln!("skipped: this system does not confine a module");
        return;
    }
    let app = App::with(HOSTILE);
    let folder = app.installed.file.program.parent().unwrap().parent().unwrap().to_owned();
    let secret = folder.join(format!("eventfull-call-trial-{}", std::process::id()));
    fs::write(&secret, "of the person").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let named = |name: String| ColumnOwned { name, unit: String::new() };
    let columns = vec![
        named(secret.to_str().unwrap().into()),
        named(server.local_addr().unwrap().to_string()),
    ];
    let ready = Ready::of(&app.installed.file, "reach", ClickedOwned::Table { columns, rows: None }).unwrap();
    assert_eq!(ready.asks(), Asks::Nothing);
    let (outcome, _) = app.make(ready.unasked().unwrap());
    fs::remove_file(&secret).unwrap();
    assert_eq!(outcome.unwrap().said, "file false, address false");
}

/// The shape file says another list of calls than the program: nothing is called.
#[test]
fn a_program_that_says_other_calls_than_its_file_is_not_called() {
    let mut shape = Installed::new(HONEST, RELAY).file.shape;
    let info = |name: &str| CallInfoOwned { name: name.into(), settings: vec![] };
    let calls = CallsOwned {
        calls: vec![info("send"), info("count"), info("mark"), info("erase"), info("wait")],
    };
    shape.serves[0].about = calls.to_ww_bytes_owned().unwrap();
    let app = App::of(Installed::new(HONEST, RELAY).with_shape(&shape));
    let failed = app.call("send").unwrap_err();
    let CallFailed::NotStarted(why) = &failed else {
        panic!("{failed:?}")
    };
    assert!(matches!(&**why, StartError::Ended(ended) if ended.reason == EndReason::OtherShape), "{why:?}");
}

/// An entry of the shape file runs a call that is not in the list: the entry is off, whatever else is right.
#[test]
fn an_entry_whose_call_is_not_in_the_list_is_off() {
    let mut shape = Installed::new(HONEST, RELAY).file.shape;
    let calls = CallsOwned {
        calls: vec![CallInfoOwned { name: "send".into(), settings: vec![] }],
    };
    let served = shape.serves.iter_mut().find(|served| served.contract.crate_id == CONTRACT.id).unwrap();
    served.about = calls.to_ww_bytes_owned().unwrap();
    let app = App::of(Installed::new(HONEST, RELAY).with_shape(&shape));
    let off = Ready::of(&app.installed.file, "send", ClickedOwned::Nothing).unwrap_err();
    assert!(matches!(off, CallOff::Calls(_)), "{off:?}");
}
