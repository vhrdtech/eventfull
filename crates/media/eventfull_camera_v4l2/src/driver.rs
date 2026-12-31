//! The seam to the driver: its calls and its frames, answered by the kernel or, in tests, from a written list.

use std::io;
use std::time::Duration;

use eventfull_camera_in::RefusalOwned;
use eventfull_v4l2_sys::{Call, Ready};
use exact_units::Nanos;

/// A code of the system's, by the numbers x86_64 and aarch64 share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub i32);

impl Errno {
    /// `EPERM`: not permitted.
    pub const PERM: Self = Self(1);
    /// `ENOENT`: nothing there; no event waits.
    pub const NOENT: Self = Self(2);
    /// `ENXIO`: no such device.
    pub const NXIO: Self = Self(6);
    /// `EACCES`: denied; for a control, that it is read only.
    pub const ACCES: Self = Self(13);
    /// `EBUSY`: another program uses it.
    pub const BUSY: Self = Self(16);
    /// `ENODEV`: the device is gone.
    pub const NODEV: Self = Self(19);
    /// `EINVAL`: past the end of a list, or not taken.
    pub const INVAL: Self = Self(22);
    /// `ENOTTY`: the driver has no such call.
    pub const NOTTY: Self = Self(25);
    /// `ENOSPC`: no room on the bus.
    pub const NOSPC: Self = Self(28);
    /// `ERANGE`: past a control's range.
    pub const RANGE: Self = Self(34);

    /// Whether it says the device is gone.
    pub(crate) fn is_gone(self) -> bool {
        matches!(self, Self::NODEV | Self::NXIO)
    }

    /// The system's text.
    pub(crate) fn text(self) -> String {
        io::Error::from_raw_os_error(self.0).to_string()
    }

    /// The code as the refusal of `call`; the programs that hold a busy camera are the caller's to add.
    pub(crate) fn refusal(self, call: &str) -> RefusalOwned {
        match self {
            gone if gone.is_gone() => RefusalOwned::Gone,
            Self::BUSY => RefusalOwned::Busy { holders: Vec::new() },
            Self::ACCES | Self::PERM => RefusalOwned::Denied,
            Self::NOSPC => RefusalOwned::NoBandwidth,
            _ => RefusalOwned::Failed { call: call.to_owned(), code: self.0, text: self.text() },
        }
    }
}

impl From<io::Error> for Errno {
    /// The code; 0 for an error that is not the system's: an answer that cannot be.
    fn from(error: io::Error) -> Self {
        Self(error.raw_os_error().unwrap_or(0))
    }
}

/// The calls of an open device.
pub trait Calls {
    /// Makes `call`, whose answer replaces `bytes`, as long as [Call::size].
    ///
    /// # Errors
    ///
    /// The driver's code.
    fn call(&self, call: Call, bytes: &mut [u8]) -> Result<(), Errno>;
}

/// What came of taking a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// A frame, seen and given back.
    Frame,
    /// None is ready.
    Nothing,
    /// The driver named a buffer it does not have: its number.
    Strange(u32),
    /// A frame was seen, and its buffer could not be given back.
    Kept(Errno),
}

/// The frames of a device that streams.
pub trait Frames: Calls {
    /// Waits at most `wait` for a frame, an event or the wish to stop.
    ///
    /// # Errors
    ///
    /// The system's code.
    fn wait(&mut self, wait: Duration) -> Result<Ready, Errno>;

    /// Takes the next frame, if one is ready, and shows `seen` the driver's `struct v4l2_buffer` and the whole buffer.
    ///
    /// # Errors
    ///
    /// The driver's code.
    fn take(&mut self, seen: &mut dyn FnMut(&[u8], &[u8])) -> Result<Took, Errno>;

    /// The monotonic time now.
    fn now(&self) -> Nanos<u64>;
}
