//! The client of the trial contract.

use eventfull_module_api::{Module, ShapeOwned};
use eventfull_module_host::{ClientError, ModuleClient};
use eventfull_module_trial_api::Trialled;
use wire_weaver::CallContext;
use wire_weaver_client::{ClientConfig, Commander, Error, PreparedConnection, WwClient};

/// Calls a module of the trial contract, through the contract's local trait.
pub struct TrialClient {
    /// The link to the module.
    pub cmd: Commander,
}

impl WwClient for TrialClient {
    fn default_config() -> ClientConfig {
        ClientConfig::default()
    }

    fn try_from_cmd(cmd: Commander) -> Result<Self, Error> {
        Ok(Self { cmd })
    }
}

/// The generated calls.
mod calls {
    wire_weaver::ww_codegen!(
        eventfull_module_trial_api :: Trial for super::TrialClient,
        client = "std_client",
        impl_local_trait = "eventfull_module_trial_api::Trialled",
    );
}

impl ModuleClient for TrialClient {
    type Level<'a> = <Self as Trialled>::Module<'a>;

    fn level(&self) -> Self::Level<'_> {
        Trialled::module(self)
    }
}

/// Makes the client, as an app does for the host.
///
/// # Errors
///
/// No link.
pub async fn link(config: ClientConfig) -> Result<TrialClient, ClientError> {
    Ok(PreparedConnection::<TrialClient>::new(config).connect().await?)
}

/// Connects without a host: the client, and the shape the module answers with.
///
/// # Errors
///
/// No link, or no answer.
pub async fn connect(config: ClientConfig) -> Result<(TrialClient, ShapeOwned), ClientError> {
    let client = link(config).await?;
    let shape = Module::shape(&Trialled::module(&client), &CallContext::local()).await?;
    Ok((client, shape))
}
