//! What differs from contract to contract, and the host must know.

use core::fmt;
use core::time::Duration;

use exact_units::Bytes;
use ww_version::WireVersion;

use crate::MESSAGE_MAX;
#[cfg(feature = "std")]
use crate::{PermissionKindOwned, ShapeOwned};

/// The contract that [Runs::Call](crate::Runs::Call) calls: `CONTRACT.id` of `eventfull_call_api`, which lies above this crate.
pub const CALL_CONTRACT: &str = "eventfull_call_api";

/// How a host treats the modules of one contract. Each contract crate has one as a constant; it never crosses the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Contract {
    /// The contract's crate: `eventfull_export_api`.
    pub id: &'static str,
    /// Its wire version. A module of another line is refused.
    pub wire: WireVersion,
    /// The longest a call may take. A module that takes longer is ended. The contract's host may set another limit for
    /// a call, or take one from the person's settings.
    pub answer_max: Duration,
    /// How long a module has to end by itself after its input is closed. Then it is killed.
    pub exit_max: Duration,
    /// The call made before a module is ended. `None`: it may be ended at any time.
    pub stop: Option<SafeStop>,
    /// Whether its modules may ask for devices. A shape with devices is refused where not.
    pub devices: bool,
    /// The buffer a module has for each credit sink of the contract: the most bytes a host has on the way into it. An item
    /// larger than this never leaves the host.
    pub credit: Bytes<u32>,
}

/// The call that brings a module to rest before it is ended, such as a machine that must stand still.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafeStop {
    /// The call's name in the contract, for messages. The contract's host makes the call.
    pub call: &'static str,
    /// How long it may take. Then the module is ended all the same.
    pub answer_max: Duration,
}

impl Contract {
    /// A contract without a safe stop and without devices, whose modules have 5 s to end by themselves and 16 KiB for each credit
    /// sink.
    pub const fn new(id: &'static str, wire: WireVersion, answer_max: Duration) -> Self {
        Self {
            id,
            wire,
            answer_max,
            exit_max: Duration::from_secs(5),
            stop: None,
            devices: false,
            credit: Bytes::new(16 << 10),
        }
    }

    /// Whether a host can start a module of `shape` for this contract. The host asks before a start, and the module's own
    /// program before it writes its shape file.
    ///
    /// # Errors
    ///
    /// The module does not serve the contract, serves another wire line of it, or needs what no host gives.
    #[cfg(feature = "std")]
    pub fn check(&self, shape: &ShapeOwned) -> Result<(), Unfit> {
        let wires = || shape.serves.iter().filter(|one| one.contract.crate_id == self.id).map(|one| one.wire);
        let Some(module) = wires().next() else {
            return Err(Unfit::NotServed { contract: self.id });
        };
        if !wires().any(|wire| wire.same_line(&self.wire)) {
            return Err(Unfit::WireLine { module, app: self.wire });
        }
        let mut kinds = shape.needs.permissions.iter().map(|one| &one.kind);
        if !self.devices && kinds.any(|kind| matches!(kind, PermissionKindOwned::Device(_))) {
            return Err(Unfit::Devices { contract: self.id });
        }
        Ok(())
    }

    /// The bytes of one message between a host and a module of this contract, either way: [MESSAGE_MAX] for every contract.
    pub const fn message_max(&self) -> usize {
        MESSAGE_MAX
    }

    /// With another time for a module to end by itself.
    #[must_use]
    pub const fn with_exit_max(mut self, exit_max: Duration) -> Self {
        self.exit_max = exit_max;
        self
    }

    /// With a call made before a module is ended.
    #[must_use]
    pub const fn with_stop(mut self, stop: SafeStop) -> Self {
        self.stop = Some(stop);
        self
    }

    /// With another buffer for each credit sink.
    #[must_use]
    pub const fn with_credit(mut self, credit: Bytes<u32>) -> Self {
        self.credit = credit;
        self
    }

    /// With modules that may ask for devices.
    #[must_use]
    pub const fn with_devices(mut self) -> Self {
        self.devices = true;
        self
    }
}

/// Why no host starts a module for a contract, though its shape is a good one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unfit {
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
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
        }
    }
}

impl core::error::Error for Unfit {}
