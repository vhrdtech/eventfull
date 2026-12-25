//! The client of the contract that is a block feed.

use eventfull_module_host::{ClientError, ModuleClient};
use eventfull_module_trial_api::FeedTrialled;
use wire_weaver_client::{ClientConfig, Commander, Error, PreparedConnection, WwClient};

/// Calls a module of `FeedTrial`, through the contract's local trait: `FeedTrialled::feed` is the feed.
pub struct FeedTrialClient {
    /// The link to the module.
    pub cmd: Commander,
}

impl WwClient for FeedTrialClient {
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
        eventfull_module_trial_api :: FeedTrial for super::FeedTrialClient,
        client = "std_client",
        impl_local_trait = "eventfull_module_trial_api::FeedTrialled",
    );
}

impl ModuleClient for FeedTrialClient {
    type Level<'a> = <Self as FeedTrialled>::Module<'a>;

    fn level(&self) -> Self::Level<'_> {
        FeedTrialled::module(self)
    }
}

/// Makes the client, as an app does for the host.
///
/// # Errors
///
/// No link.
pub async fn feed_link(config: ClientConfig) -> Result<FeedTrialClient, ClientError> {
    Ok(Box::pin(PreparedConnection::<FeedTrialClient>::new(config).connect()).await?)
}
