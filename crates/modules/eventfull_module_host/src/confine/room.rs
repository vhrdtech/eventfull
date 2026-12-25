//! A memory limit that counts from what a process has in use.

use exact_units::Bytes;

use super::ConfineError;

/// Limits the memory of this process later than [confine_self](super::confine_self) does: once its threads run, whose
/// stacks count too.
///
/// Made before `confine_self`, which closes the file that tells the memory in use, and used after it, with
/// [Confinement::memory](super::Confinement::memory) `None` there. Only Linux has it.
#[derive(Debug)]
pub struct MemoryRoom {
    /// `/proc/self/status`, told anew each time it is read from its start.
    #[cfg(target_os = "linux")]
    status: std::fs::File,
    /// No other system tells it, so there none is ever made.
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl MemoryRoom {
    /// Opens what tells the memory in use.
    ///
    /// # Errors
    ///
    /// [ConfineError::Unsupported] where the system is not Linux, or the file can't be opened.
    pub fn new() -> Result<Self, ConfineError> {
        #[cfg(target_os = "linux")]
        {
            let status = std::fs::File::open("/proc/self/status").map_err(|cause| ConfineError::Limit { limit: LIMIT, cause })?;
            Ok(Self { status })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(ConfineError::Unsupported)
        }
    }

    /// Limits this process, all its threads, to what it has in use now and `room` more, for good.
    ///
    /// Counted is what it can write to and shares with no other process, used yet or not, so whole stacks. Memory it
    /// shares, and addresses it only reserves, are not limited. A lower limit the process already has stays.
    ///
    /// # Errors
    ///
    /// The system does not tell the memory in use, or does not take the limit. There is no limit then: the caller must
    /// not go on.
    pub fn limit(self, room: Bytes<u64>) -> Result<(), ConfineError> {
        #[cfg(target_os = "linux")]
        {
            let used = linux::used(&self.status).map_err(|cause| ConfineError::Limit { limit: LIMIT, cause })?;
            let max = used.get().saturating_add(room.get());
            super::limits::set(LIMIT, rustix::process::Resource::Data, max)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = room;
            match self.never {}
        }
    }
}

/// The limit as an error names it.
#[cfg(target_os = "linux")]
const LIMIT: &str = "memory";

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::File;
    use std::io::{self, Read, Seek};

    use exact_units::Bytes;

    /// The most bytes of a status: the kernel's has about 1500.
    const STATUS_MAX: u64 = 64 << 10;

    /// The memory in use as the kernel counts it for the limit.
    pub fn used(mut status: &File) -> io::Result<Bytes<u64>> {
        let mut text = String::new();
        status.rewind()?;
        status.take(STATUS_MAX).read_to_string(&mut text)?;
        data(&text).ok_or_else(|| io::Error::other("the system does not tell the memory in use"))
    }

    /// The line `VmData` of a status, which is in KiB. `/proc/self/statm` has it only with the first stack added.
    fn data(status: &str) -> Option<Bytes<u64>> {
        let line = status.lines().find_map(|line| line.strip_prefix("VmData:"))?;
        let kib: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
        kib.checked_mul(1 << 10).map(Bytes::new)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_memory_in_use_is_read_in_kib_or_not_at_all() {
            assert_eq!(data("Name:\tapp\nVmData:\t    6488 kB\nVmStk:\t     132 kB\n"), Some(Bytes::new(6488 << 10)));
            for wrong in [
                "",
                "VmStk:\t132 kB\n",
                "VmData:\t6488\n",
                "VmData:\t-1 kB\n",
                "VmData:\t18446744073709551615 kB\n",
            ] {
                assert_eq!(data(wrong), None, "{wrong:?}");
            }
        }

        #[test]
        fn the_memory_in_use_is_told_anew_each_time() {
            const MORE: usize = 64 << 20;
            let status = File::open("/proc/self/status").expect("the status");
            let before = used(&status).expect("the memory in use").get();
            let more = std::hint::black_box(Vec::<u8>::with_capacity(MORE));
            let after = used(&status).expect("the memory in use").get();
            // other tests of this process may give some back meanwhile
            assert!(after > before + MORE as u64 / 2, "{before} and then {after}");
            drop(more);
        }
    }
}
