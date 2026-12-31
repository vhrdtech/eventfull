//! The kernel's driver behind the seam.

use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use eventfull_v4l2_sys::{Call, Device, Queue, Ready, Taken};
use exact_units::Nanos;
use rustix::time::{ClockId, clock_gettime};

use crate::driver::{Calls, Errno, Frames, Took};

impl Calls for Device {
    fn call(&self, call: Call, bytes: &mut [u8]) -> Result<(), Errno> {
        Ok(Self::call(self, call, bytes)?)
    }
}

/// A device that streams from its mapped buffers, until a byte comes in `wake`.
pub(super) struct Streaming<'d> {
    pub(super) device: &'d Device,
    pub(super) queue: Queue<'d>,
    pub(super) wake: OwnedFd,
}

impl Calls for Streaming<'_> {
    fn call(&self, call: Call, bytes: &mut [u8]) -> Result<(), Errno> {
        Ok(self.device.call(call, bytes)?)
    }
}

impl Frames for Streaming<'_> {
    fn wait(&mut self, wait: Duration) -> Result<Ready, Errno> {
        Ok(self.device.wait(self.wake.as_fd(), wait)?)
    }

    fn take(&mut self, seen: &mut dyn FnMut(&[u8], &[u8])) -> Result<Took, Errno> {
        match self.queue.take()? {
            Taken::Nothing => Ok(Took::Nothing),
            Taken::Strange(index) => Ok(Took::Strange(index)),
            Taken::Filled(filled) => {
                seen(filled.reply(), filled.bytes());
                Ok(filled.give_back().map_or_else(|error| Took::Kept(error.into()), |()| Took::Frame))
            }
        }
    }

    fn now(&self) -> Nanos<u64> {
        now()
    }
}

/// `CLOCK_MONOTONIC`, the clock drivers stamp frames by.
pub(super) fn now() -> Nanos<u64> {
    let time = clock_gettime(ClockId::Monotonic);
    let nanos = Duration::new(u64::try_from(time.tv_sec).unwrap_or(0), u32::try_from(time.tv_nsec).unwrap_or(0)).as_nanos();
    Nanos::new(u64::try_from(nanos).unwrap_or(u64::MAX))
}
