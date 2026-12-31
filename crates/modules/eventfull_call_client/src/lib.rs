//! Modules that are programs of their own, called from a menu (MOD-31).
//!
//! [CallProgram] is the bare program. An app calls through `eventfull_call_host`, which checks what is sent, asks the person and
//! cleans the answer.
#![forbid(unsafe_code)]

use eventfull_call_api::{CONTRACT, CallDoneOwned, CallFaultOwned, CallModule, CalledOwned};
use eventfull_module_host::{LongCallError, ShownReport};
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

eventfull_module_client::client! {
    contract: eventfull_call_api :: CallModuleApi,
    terms: CONTRACT,
    trait: CallModule,
    local: "eventfull_call_api::CallModule",
    client: CallClient,
    program: CallProgram,
}

impl CallProgram {
    /// Sends `called` once and waits for the answer, for as long as the module reports, as
    /// [Running::long_call](eventfull_module_host::Running::long_call) says. The answer is as the module gave it: not cleaned.
    ///
    /// # Errors
    ///
    /// The outer one: the call has no answer. The inner one: the module's, or that of the link.
    pub async fn call(
        &self,
        called: CalledOwned,
        cancel: impl Future<Output = ()>,
        on_report: impl FnMut(ShownReport),
    ) -> Result<Result<CallDoneOwned, CallError<CallFaultOwned>>, LongCallError> {
        let cx = CallContext::local();
        let call = CallModule::call(self.0.client(), &cx, called);
        self.0.long_call("the call", call, cancel, on_report).await
    }
}
