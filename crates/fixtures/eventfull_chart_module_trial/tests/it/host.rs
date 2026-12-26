//! What a host catches of modules that break the contract, and what the kit catches of its authors.

use eventfull_chart_api::{What, Why};
use eventfull_chart_host::Failure;
use eventfull_chart_module::tables::{JobErrorOwned, is_text};
use eventfull_chart_module_trial::{Fault, Lie, Lying, faulty, honest};
use eventfull_chart_testkit::{Given, check_charts, draw, under};
use eventfull_table_host::RunError;
use ve_chart as ve;

use crate::{ask, info};

#[test]
fn honest_charts_keep_the_contract() {
    check_charts(&honest(), &Given::default());
}

/// Why a host takes no drawing of a module that lies by `lie`, and how many jobs it cancelled.
fn lied(lie: Lie) -> (Failure, usize) {
    let module = Lying::new(lie);
    let info = info(honest().charts(), if lie == Lie::SetsOver { "limit" } else { "points" });
    let failure = draw(&module, &info, &ask(&info, 640.0), 50).unwrap_err();
    (failure, module.cancelled())
}

#[test]
fn a_module_that_lies_is_told_and_cancelled() {
    for lie in Lie::ALL {
        let (failure, cancelled) = lied(lie);
        let is_told = match lie {
            Lie::Early | Lie::DoneEarly | Lie::NeverDone | Lie::AllButDone | Lie::Hungry | Lie::Newer => {
                matches!(failure, Failure::Run(RunError::Answer(_)))
            }
            Lie::Denies => matches!(failure, Failure::Run(RunError::Call(_))),
            _ => matches!(failure, Failure::Refused(_)),
        };
        assert!(is_told, "{lie:?}: {failure:?}");
        assert!(is_text(&failure.to_string(), 1000), "{lie:?}: {failure}");
        assert_eq!(cancelled, 1, "{lie:?}");
    }
}

#[test]
fn a_click_never_sets_what_no_person_allowed() {
    for lie in [Lie::Sets, Lie::SetsOver] {
        let (failure, _) = lied(lie);
        assert!(
            matches!(&failure, Failure::Refused(refused) if refused.why == Why::NotAllowed(What::Click)),
            "{lie:?}: {failure:?}"
        );
    }
}

fn is_faulty(failure: &Failure) -> bool {
    matches!(failure, Failure::Run(RunError::Module(JobErrorOwned::Failed { reason })) if reason.starts_with("The module is faulty"))
}

/// What an author does wrong never leaves the module as a drawing.
#[test]
fn the_kit_catches_its_own_author() {
    let module = faulty();
    for fault in Fault::CAUGHT {
        let info = info(module.charts(), &fault.id());
        let failure = draw(&module, &info, &ask(&info, 640.0), 50).unwrap_err();
        assert!(is_faulty(&failure), "{fault:?}: {failure:?}");
    }
}

#[test]
fn an_overlay_is_put_over_the_chart_of_now_or_refused() {
    let module = honest();
    let info = info(module.charts(), "limit");
    let picture = draw(&module, &info, &ask(&info, 640.0), 50).unwrap();
    let again = picture.over(&under()).unwrap();
    assert_eq!(again.chart().panes.len(), 2);
    assert_eq!(again.chart().panes[0].layers.len(), 2);
    let mut other = under();
    other.panes[0].plane = ve::Plane::Smith(ve::Smith::in_ohms(50.0));
    assert!(picture.over(&other).is_err());
    // without volts the module says what it needs
    let elsewhere = ask(&info, 640.0).over(other.into());
    let failure = draw(&module, &info, &elsewhere, 50).unwrap_err();
    assert!(matches!(&failure, Failure::Run(RunError::Module(JobErrorOwned::Unfit { .. }))), "{failure:?}");
}

/// An app that asks for what the chart never said it takes hears of it before the module does.
#[test]
fn a_request_that_does_not_fit_never_reaches_the_module() {
    let module = Lying::new(Lie::Garbage);
    let points = info(honest().charts(), "points");
    let supply = info(honest().charts(), "supply");
    let failure = draw(&module, &supply, &ask(&points, 640.0), 50).unwrap_err();
    assert!(matches!(failure, Failure::Run(RunError::Request(_))), "{failure:?}");
    assert_eq!(module.cancelled(), 0);
}
