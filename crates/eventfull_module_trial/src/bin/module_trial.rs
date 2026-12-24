//! An honest module of the trial contract, as an author writes one.

use std::process::ExitCode;

use eventfull_module::Described;
use eventfull_module_trial::{Counted, shape, work};
use eventfull_module_trial_api::{Taken, Trialled};
use exact_units::Millis;
use wire_weaver::call::{Error, ItemSource};
use wire_weaver::{CallContext, shrink_wrap::tail_bytes::TailBytesOwned};

/// The module.
pub struct Honest {
    module: Described,
    counted: Counted,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and these answers are at hand"
)]
impl Trialled for Honest {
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

    async fn work(&self, _cx: &CallContext, steps: u16, pause: Millis<u32>) -> Result<u16, Error> {
        work(&self.module, steps, pause).await;
        Ok(steps)
    }

    async fn take(&self, _cx: &CallContext, items: ItemSource<TailBytesOwned>) -> Result<(), Error> {
        self.counted.take(items).await;
        Ok(())
    }

    async fn taken(&self, _cx: &CallContext) -> Result<Taken, Error> {
        Ok(self.counted.taken())
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: Trial,
    terms: eventfull_module_trial_api::CONTRACT,
    local: "eventfull_module_trial_api::Trialled",
    id: eventfull_module_trial_api::TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::TRIAL_WIRE_VERSION,
    module: crate::Honest,
}

fn main() -> ExitCode {
    let shape = shape();
    served::run(
        Honest {
            module: Described::new(shape.clone()),
            counted: Counted::default(),
        },
        &shape,
    )
}
