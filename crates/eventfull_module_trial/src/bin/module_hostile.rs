//! A module that misbehaves on request: the host must end it with a clear reason, whatever it does.
// TODO(MOD-7): the orders of `act`, and what it does before it serves; until then it is honest

use std::process::ExitCode;

use eventfull_module::Described;
use eventfull_module_trial::shape;
use eventfull_module_trial_api::Trialled;
use wire_weaver::{CallContext, call::Error};

/// The module.
pub struct Hostile {
    module: Described,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and these answers are at hand"
)]
impl Trialled for Hostile {
    type Module<'a> = &'a Described;

    fn module(&self) -> &Described {
        &self.module
    }

    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, Error> {
        Ok(value)
    }

    async fn act(&self, _cx: &CallContext, _order: String) -> Result<bool, Error> {
        Ok(false)
    }

    async fn fill(&self, _cx: &CallContext, len: u32) -> Result<Vec<u8>, Error> {
        Ok(vec![0x55; usize::try_from(len).unwrap_or(0)])
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: Trial,
    terms: eventfull_module_trial_api::CONTRACT,
    local: "eventfull_module_trial_api::Trialled",
    id: eventfull_module_trial_api::TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::TRIAL_WIRE_VERSION,
    module: crate::Hostile,
}

fn main() -> ExitCode {
    let shape = shape();
    served::run(Hostile { module: Described::new(shape.clone()) }, &shape)
}
