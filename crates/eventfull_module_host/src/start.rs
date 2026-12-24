//! Starting a module.

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fmt, io};

use eventfull_module_api::{Contract, ShapeOwned};
use exact_units::Bytes;
use wire_weaver_client::ClientConfig;
use ww_version::WireVersion;

use crate::link::shown;
use crate::{AllowedModule, ConfineError, Ended, OpenPart, Relay, Running};

/// How an app starts modules, the same for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starter {
    /// The app's own program as the relay that confines a module. Unused on Windows.
    pub relay: Relay,
    /// The folder in which every started module gets an empty folder of its own, removed after its end.
    pub work: PathBuf,
    /// The most memory a module gets, whatever its shape asks for.
    pub memory_max: Bytes<u64>,
    /// How long a module has from its start to its shape.
    pub start_max: Duration,
}

/// A started module that answered with the shape it was allowed with.
#[derive(Debug)]
pub struct Started<C> {
    /// The contract's client.
    pub client: C,
    /// The process, its limits and its end.
    pub running: Running,
    /// What this system leaves open to it.
    pub open: Vec<OpenPart>,
}

/// What a contract's client fails with.
pub type ClientError = Box<dyn std::error::Error + Send + Sync>;

/// Starts `module` for `contract` and connects its client.
///
/// The files are hashed again first. The program gets no environment, an empty working folder, a process group (a job
/// on Windows) of its own and the [Confinement](crate::Confinement) of its shape. `connect` makes the contract's client
/// over the config it gets and asks for the shape. A module that answers with another shape than its file has is
/// ended.
///
/// # Errors
///
/// Nothing is left running after any of them.
pub async fn start<C, F, Fut>(module: &AllowedModule, contract: &Contract, starter: &Starter, connect: F) -> Result<Started<C>, StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<(C, ShapeOwned), ClientError>>,
{
    // TODO(MOD-4): the whole of it
    let _ = (contract, connect);
    let work = work_folder(&starter.work, &shown(&module.file().program))?;
    drop(work);
    Err(StartError::Confine(ConfineError::Unsupported))
}

/// A new empty folder under `work` for one start of the program `name`, removed when it drops.
fn work_folder(work: &Path, name: &str) -> Result<tempfile::TempDir, StartError> {
    tempfile::Builder::new()
        .prefix(&format!("{name}-"))
        .tempdir_in(work)
        .map_err(|cause| StartError::Io { what: "the working folder", cause })
}

/// Why a module was not started, or was ended before it could be used.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// The program or its shape file changed since the person allowed it.
    Changed {
        /// The program.
        program: PathBuf,
    },
    /// The module does not serve the contract.
    NotServed {
        /// The contract's id.
        contract: &'static str,
    },
    /// The module serves the contract in another wire line. The older side needs an update.
    WireLine {
        /// The module's.
        module: WireVersion,
        /// The app's.
        app: WireVersion,
    },
    /// The module asks for devices, and the contract gives none.
    Devices {
        /// The contract's id.
        contract: &'static str,
    },
    /// A folder or the process could not be made.
    Io {
        /// What: "the working folder", "the process".
        what: &'static str,
        /// What the system said.
        cause: io::Error,
    },
    /// The module could not be confined.
    Confine(ConfineError),
    /// The client got no link or no shape. `ended` has what the module wrote.
    Connect {
        /// What the client said.
        cause: ClientError,
        /// How the module ended.
        ended: Box<Ended>,
    },
    /// The module was ended before its shape came, or answered with another one.
    Ended(Box<Ended>),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed { program } => write!(f, "{} changed since it was allowed", program.display()),
            Self::NotServed { contract } => write!(f, "the module does not serve {contract}"),
            Self::WireLine { module, app } => {
                let older = if (module.line, module.revision) < (app.line, app.revision) {
                    "module"
                } else {
                    "app"
                };
                write!(f, "the module speaks {module} and the app {app}: update the {older}")
            }
            Self::Devices { contract } => write!(f, "the module asks for devices, which {contract} does not give"),
            Self::Io { what, .. } => write!(f, "{what} of the module can't be made"),
            Self::Confine(_) => f.write_str("the module can't be confined"),
            Self::Connect { ended, .. } => write!(f, "no link to the module: {ended}"),
            Self::Ended(ended) => ended.fmt(f),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { cause, .. } => Some(cause),
            Self::Confine(cause) => Some(cause),
            Self::Connect { cause, .. } => Some(cause.as_ref()),
            Self::Changed { .. } | Self::NotServed { .. } | Self::WireLine { .. } | Self::Devices { .. } | Self::Ended(_) => None,
        }
    }
}
