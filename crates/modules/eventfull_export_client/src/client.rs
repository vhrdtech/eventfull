//! The client of the contract.

use eventfull_export_api::ExportModule;
use eventfull_module_host::{ClientError, ModuleClient};
use wire_weaver_client::{ClientConfig, Commander, Error, PreparedConnection, WwClient};

/// The bare link to a program: its calls have only the limits of the link's own config. An app takes an
/// [ExportProgram](crate::ExportProgram) in its place.
pub struct ExportClient {
    /// The link.
    pub cmd: Commander,
}

impl WwClient for ExportClient {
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
        eventfull_export_api :: ExportModuleApi for super::ExportClient,
        client = "std_client",
        impl_local_trait = "eventfull_export_api::ExportModule",
    );
}

impl ModuleClient for ExportClient {
    type Level<'a> = <Self as ExportModule>::Module<'a>;

    fn level(&self) -> Self::Level<'_> {
        ExportModule::module(self)
    }
}

/// Connects the client over `config`.
///
/// # Errors
///
/// No link.
pub async fn link(config: ClientConfig) -> Result<ExportClient, ClientError> {
    Ok(PreparedConnection::<ExportClient>::new(config).connect().await?)
}
