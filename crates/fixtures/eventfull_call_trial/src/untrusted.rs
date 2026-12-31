//! The answer of a module as bytes nobody vouches for: the body of the fuzz target `call-answers`.
//!
//! The form of an input is that of [tampered].

use std::time::Duration;

use eventfull_call_api::{ANSWER_TEXT_MAX, CONTRACT, CallDoneOwned, CallFaultOwned, CallModule, CalledOwned, ClickedOwned};
use eventfull_call_client::CallClient;
use eventfull_call_host::{CallFailed, taken};
use eventfull_call_module::{Answer, Desk, Module};
use eventfull_module_api::{Module as ModuleLevel, REPORT_MAX, misleads};
use eventfull_module_client::link;
use eventfull_module_host::{ShownReport, client_config};
use eventfull_module_trial::{serve_one, tampered};
use tokio::io::DuplexStream;
use wire_weaver::CallContext;
use wire_weaver::call::next_item;
use wire_weaver_client::{ClientConfig, WwClient};

/// How long the link may take to come up, in the runtime's own time.
const SETUP_MAX: Duration = Duration::from_secs(2);
/// How long a report may take to come, in the runtime's own time. A client can't know that one was lost.
const REPORT_WAIT_MAX: Duration = Duration::from_secs(10);
/// The sentence of the honest module.
const SAID: &str = "The counters are set back.";
/// Why it fails when it does.
const WHY: &str = "The counters are gone.";

eventfull_module::serve! {
    contract: eventfull_call_api :: CallModuleApi,
    terms: eventfull_call_api::CONTRACT,
    local: "eventfull_call_api::CallModule",
    id: eventfull_call_api::CALL_MODULE_API_FULL_GID,
    wire: eventfull_call_api::CALL_MODULE_API_WIRE_VERSION,
    module: eventfull_call_module::Module,
}

/// What came of an input as the output of a module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Answers {
    /// The link came up.
    pub linked: bool,
    /// The calls that gave an answer of the contract, of two.
    pub answered: usize,
    /// The answers that are those of the honest module.
    pub right: usize,
    /// The report came, as the honest module gave it.
    pub reported: bool,
    /// The edits done. One past the last byte the module sent is not done.
    pub edits: usize,
}

/// Takes `input` as the output of a module, makes a call that is done and one that fails, and cleans the answers as the host does.
///
/// # Errors
///
/// The client hangs: neither an answer nor an error came.
///
/// # Panics
///
/// The system gives no runtime, or the host would show a text that is not fit for it.
pub fn answers(input: &[u8]) -> Result<Answers, String> {
    let (seen, edits) = tampered(input, serve, |host_output, host_input| {
        call(client_config(CallClient::default_config(), &CONTRACT, "fuzz", host_output, host_input, SETUP_MAX))
    })?;
    Ok(Answers { edits, ..seen })
}

/// Makes both calls.
async fn call(config: ClientConfig) -> Answers {
    let Ok(client) = link::<CallClient>(config).await else {
        return Answers::default();
    };
    let cx = CallContext::local();
    let reports = ModuleLevel::progress(&client.module(), &cx).await;
    let called = |name: &str| CalledOwned {
        name: name.into(),
        clicked: ClickedOwned::Nothing,
        settings: vec![],
    };
    let answers = [
        taken(CallModule::call(&client, &cx, called("reset")).await),
        taken(CallModule::call(&client, &cx, called("fail")).await),
    ];
    let mut reported = false;
    if let Ok(mut reports) = reports
        && let Ok(Some(Ok(report))) = tokio::time::timeout(REPORT_WAIT_MAX, next_item(&mut reports)).await
    {
        let shown = ShownReport::of(report);
        fit_to_show(&shown.text, REPORT_MAX);
        reported = shown.text == SAID;
    }
    // a module that lies about its end must not hang the host either
    drop(ModuleLevel::settled(&client.module(), &cx).await);
    let [done, failed] = answers;
    let is_right = [
        done.as_ref().is_ok_and(|done| done.said == SAID),
        matches!(&failed, Err(CallFailed::Refused(CallFaultOwned::Failed { why })) if why == WHY),
    ];
    let answers = [done, failed];
    for answer in &answers {
        match answer {
            Ok(CallDoneOwned { said }) => fit_to_show(said, ANSWER_TEXT_MAX),
            Err(failed) => {
                assert!(!failed.to_string().is_empty(), "{failed:?} says nothing");
                // the app's own words around those of the module
                fit_to_show(&failed.to_string(), 2 * ANSWER_TEXT_MAX);
            }
        }
    }
    let is_answer = |answer: &&Result<CallDoneOwned, CallFailed>| matches!(answer, Ok(_) | Err(CallFailed::Refused(_)));
    Answers {
        linked: true,
        answered: answers.iter().filter(is_answer).count(),
        right: is_right.into_iter().filter(|right| *right).count(),
        reported,
        edits: 0,
    }
}

/// # Panics
///
/// `text` is not fit to be shown.
fn fit_to_show(text: &str, max: usize) {
    assert!(text.len() <= max, "{text:?} is too long");
    assert!(!text.contains(|c: char| c.is_control() || misleads(c)), "{text:?} misleads");
}

/// Serves the honest module on one connection until it ends.
async fn serve(input: DuplexStream, output: DuplexStream) {
    let info = |name: &str| eventfull_call_api::CallInfoOwned { name: name.into(), settings: vec![] };
    let module = Module::new("tech.vhrd.call-fuzz", "Fuzz", "1.0.0", "MIT")
        .call(info("reset"), reset)
        .call(info("fail"), fail);
    let (link, make) = served::parts(module);
    serve_one(input, output, link, CONTRACT.message_max(), make).await;
}

async fn reset(_: CalledOwned, desk: Desk) -> Answer {
    desk.report(SAID, 1.0).await;
    Ok(CallDoneOwned { said: SAID.into() })
}

async fn fail(_: CalledOwned, _: Desk) -> Answer {
    Err(CallFaultOwned::Failed { why: WHY.into() })
}
