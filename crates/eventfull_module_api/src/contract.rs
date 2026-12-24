//! What differs from contract to contract, and the host must know.

use core::time::Duration;

use ww_version::WireVersion;

use crate::MESSAGE_MAX;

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
    /// A contract without a safe stop and without devices, whose modules have 1 s to end by themselves.
    pub const fn new(id: &'static str, wire: WireVersion, answer_max: Duration) -> Self {
        Self {
            id,
            wire,
            answer_max,
            exit_max: Duration::from_secs(1),
            stop: None,
            devices: false,
        }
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

    /// With modules that may ask for devices.
    #[must_use]
    pub const fn with_devices(mut self) -> Self {
        self.devices = true;
        self
    }
}
