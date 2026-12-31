//! The honest program: each kind of click, reports, a cancel, and what the host refuses before it starts anything.

use std::future::{pending, ready};
use std::pin::pin;

use eventfull_call_api::{CallFaultOwned, ClickedOwned};
use eventfull_call_host::{Asks, CallFailed, CallOff, PersonsYes, Ready, selection};
use eventfull_call_module::value;
use eventfull_call_trial::EraseSettings;
use eventfull_module_api::{ColumnOwned, Element, FitsOwned};
use eventfull_module_host::{AllowList, StartError};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use futures_lite::future::{block_on, poll_once};

use crate::{App, HONEST};

fn table(rows: Option<u64>) -> ClickedOwned {
    let column = |name: &str, unit: &str| ColumnOwned { name: name.into(), unit: unit.into() };
    ClickedOwned::Table {
        columns: vec![column("time", "s"), column("load current", "mA")],
        rows,
    }
}

#[test]
fn an_entry_goes_from_the_shape_file_to_an_answer_without_a_question() {
    let app = App::with(HONEST);
    let ready = Ready::of(&app.installed.file, "count", table(Some(3))).unwrap();
    assert_eq!((ready.asks(), ready.module()), (Asks::Nothing, "tech.vhrd.call-trial"));
    let (outcome, reports) = app.make(ready.unasked().unwrap());
    assert_eq!(outcome.unwrap().said, "2 columns and 3 rows.");
    assert_eq!(reports, []);
    // the module can't do it with a table whose rows nobody counted
    let (outcome, _) = app.make(app.agreed("count", table(None)));
    let failed = outcome.unwrap_err();
    assert!(matches!(failed, CallFailed::Refused(CallFaultOwned::Unfit { .. })), "{failed:?}");
    assert!(failed.is_untouched());
}

#[test]
fn a_selection_reaches_the_module_without_the_name_of_its_clock() {
    let app = App::with(HONEST);
    let rate = Rate::new(Magnitude::pow10(3));
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "customer 7".into()).unwrap();
    let spans = [TickSpan::new(Tick(1), Tick(2)).unwrap(), TickSpan::instant(Tick(9))];
    let track = FitsOwned::Series { elements: vec![Element::F32] };
    let clicked = selection(track, &spans, ClockKey(1), &clock, None).unwrap();
    let ready = Ready::of(&app.installed.file, "mark", clicked).unwrap();
    assert_eq!(ready.asks(), Asks::Nothing);
    let (outcome, _) = app.make(ready.unasked().unwrap());
    assert_eq!(outcome.unwrap().said, "2 spans on a clock named \"\".");
}

#[test]
fn a_call_that_erases_runs_after_a_yes_with_the_settings_of_the_person() {
    let app = App::with(HONEST);
    let file = &app.installed.file;
    let ready = || Ready::of(file, "erase", ClickedOwned::Nothing).unwrap();
    assert_eq!(ready().asks(), Asks::EachTime);
    assert_eq!(ready().unasked().unwrap_err(), CallOff::NotAgreed);
    let two = value(&EraseSettings { pages: 2 }).unwrap();
    let call = ready().with_settings(vec![two]).unwrap().agreed(PersonsYes::by_the_person());
    let (outcome, reports) = app.make(call);
    assert_eq!(outcome.unwrap().said, "2 pages are erased.");
    // a few a second are shown, and the first is always one of them
    assert_eq!(reports.first().unwrap().text, "Page 1 of 2");
}

#[test]
fn an_answer_may_have_nothing_to_say() {
    let app = App::with(HONEST);
    assert_eq!(app.call("send").unwrap().said, "");
}

#[test]
fn a_cancelled_call_is_given_up_and_the_next_one_runs() {
    let app = App::with(HONEST);
    let failed = app.cancelled("wait").unwrap_err();
    assert!(matches!(failed, CallFailed::Cancelled { sent: true }), "{failed:?}");
    assert!(!failed.is_untouched());
    assert!(app.call("send").is_ok());
}

#[test]
fn a_call_cancelled_before_it_is_sent_did_nothing() {
    let app = App::with(HONEST);
    let call = app.agreed("wait", ClickedOwned::Nothing);
    let outcome = app.runtime.block_on(async { app.caller.call(&app.installed.list, call, ready(()), drop).await });
    let failed = outcome.unwrap_err();
    assert!(matches!(failed, CallFailed::Cancelled { sent: false }), "{failed:?}");
    assert!(failed.is_untouched());
}

/// The turn is taken when the call is made, not when it is first polled, and is free once the call is dropped.
#[test]
fn a_module_works_on_one_call_at_a_time() {
    let app = App::with(HONEST);
    let _entered = app.runtime.enter();
    let make = || app.caller.call(&app.installed.list, app.agreed("send", ClickedOwned::Nothing), pending(), drop);
    let first = make();
    let second = block_on(poll_once(pin!(make())));
    assert!(matches!(second, Some(Err(CallFailed::Busy))), "{second:?}");
    drop(first);
    assert!(app.runtime.block_on(make()).is_ok());
}

#[test]
fn a_module_that_is_not_allowed_is_not_started() {
    let app = App::with(HONEST);
    let call = app.agreed("send", ClickedOwned::Nothing);
    let nobody = AllowList::default();
    let outcome = app.runtime.block_on(async { app.caller.call(&nobody, call, pending(), drop).await });
    let failed = outcome.unwrap_err();
    assert!(
        matches!(&failed, CallFailed::NotStarted(why) if matches!(**why, StartError::NotAllowed(_))),
        "{failed:?}"
    );
    assert!(failed.is_untouched());
}
