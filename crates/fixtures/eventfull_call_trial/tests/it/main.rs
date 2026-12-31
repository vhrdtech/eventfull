//! Modules called as an app calls them: from the shape file to the answer, with real confined programs.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

mod answers;
mod honest;
mod hostile;
mod kit;
mod ready;

use std::future::pending;
use std::time::Duration;

use eventfull_call_api::{CallDoneOwned, ClickedOwned};
use eventfull_call_host::{Agreed, CallFailed, Caller, PersonsYes, Ready};
use eventfull_module_host::ShownReport;
use eventfull_program_testkit::{Installed, runtime};
use tokio::runtime::Runtime;

const HONEST: &str = env!("CARGO_BIN_EXE_honest_calls");
const HOSTILE: &str = env!("CARGO_BIN_EXE_hostile_calls");
const RELAY: &str = env!("CARGO_BIN_EXE_call_relay");

/// What a call gave.
type Outcome = Result<CallDoneOwned, CallFailed>;

/// An app with one module that the person allowed.
struct App {
    installed: Installed,
    caller: Caller,
    runtime: Runtime,
}

impl App {
    fn with(program: &str) -> Self {
        Self::of(Installed::new(program, RELAY))
    }

    fn of(installed: Installed) -> Self {
        let caller = Caller::new(installed.starter.clone());
        Self { installed, caller, runtime: runtime() }
    }

    /// The same with another time without a report.
    fn with_answer_max(self, answer_max: Duration) -> Self {
        Self { caller: self.caller.with_answer_max(answer_max), ..self }
    }

    /// The call of `entry`, with the person's yes.
    fn agreed(&self, entry: &str, clicked: ClickedOwned) -> Agreed {
        Ready::of(&self.installed.file, entry, clicked).unwrap().agreed(PersonsYes::by_the_person())
    }

    /// Makes the call of `entry` from the menu of modules, which nobody cancels.
    fn call(&self, entry: &str) -> Outcome {
        self.make(self.agreed(entry, ClickedOwned::Nothing)).0
    }

    /// Makes `call`, which nobody cancels, and gives its reports too.
    fn make(&self, call: Agreed) -> (Outcome, Vec<ShownReport>) {
        let mut reports = vec![];
        let outcome = self
            .runtime
            .block_on(async { self.caller.call(&self.installed.list, call, pending(), |r| reports.push(r)).await });
        self.assert_nothing_left();
        (outcome, reports)
    }

    /// Makes the call of `entry` and cancels it at its first report.
    fn cancelled(&self, entry: &str) -> Outcome {
        let call = self.agreed(entry, ClickedOwned::Nothing);
        let (reported, reports) = tokio::sync::watch::channel(false);
        let outcome = self.runtime.block_on(async {
            let mut reports = reports;
            let cancel = async move { drop(reports.wait_for(|reported| *reported).await) };
            self.caller
                .call(&self.installed.list, call, cancel, |_| {
                    reported.send_replace(true);
                })
                .await
        });
        self.assert_nothing_left();
        outcome
    }

    /// The program is gone with its folders.
    fn assert_nothing_left(&self) {
        let left = std::fs::read_dir(&self.installed.starter.work).unwrap().count();
        assert_eq!(left, 0, "folders of a module are left");
    }
}
