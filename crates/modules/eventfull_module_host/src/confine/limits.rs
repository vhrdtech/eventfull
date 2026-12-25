//! The limits a Unix process sets on itself.
//!
//! macOS makes the same calls as Linux, without the rules on files and network. None of it was run on a Mac.

use std::io;

use exact_units::Bytes;
use rustix::process::{Pid, Resource, Rlimit, getrlimit, setrlimit};

use super::open::parts;
use super::{ConfineError, Confined, Confinement};

/// Address space beyond the memory limit: programs, libraries and reserved ranges take addresses, not memory.
const ADDRESSES_OVER_MEMORY_MAX: Bytes<u64> = Bytes::new(1 << 30);
/// Files, pipes and sockets open at once.
const OPEN_FILES_MAX: u64 = 256;
/// The same with the GPU: a driver opens its nodes many times and shares memory as files.
const OPEN_FILES_WITH_GPU_MAX: u64 = 1024;

/// What a process does after it confined itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    /// It stays the program it is.
    Stays,
    /// It becomes another program: the module.
    Becomes,
}

/// Limits this process as `confinement` says. `parent` is the process it must end with.
///
/// What takes memory comes before the limit on it, so a small limit is an error of the program and not an abort here.
pub(super) fn confine(confinement: &Confinement, parent: Pid, next: Next) -> Result<Confined, ConfineError> {
    end_with(parent)?;
    // a program with more rights than the person started from here gets none of them; Landlock needs it too
    #[cfg(target_os = "linux")]
    rustix::thread::set_no_new_privs(true).map_err(|cause| ConfineError::Limit { limit: "privileges", cause: cause.into() })?;
    #[cfg(target_os = "linux")]
    let rules = super::rules::rules(confinement)?;
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    let filters = super::calls::Filters::new(confinement, next)?;
    // before the limits, as one of these rights is to raise them, and after the files were opened
    #[cfg(target_os = "linux")]
    drop_capabilities().map_err(|cause| ConfineError::Limit { limit: "privileges", cause: cause.into() })?;
    limit_files(confinement)?;
    #[cfg(target_os = "linux")]
    let mut closes = super::open::Closes::on_linux(super::rules::enforce(rules)?);
    #[cfg(not(target_os = "linux"))]
    let mut closes = super::open::Closes::here();
    // only by becoming another program could it lose the signal that ends it with the app
    closes.outlives_app = closes.by_calls && next == Next::Stays;
    let confined = Confined { open: parts(&closes, confinement) };
    limit_memory(confinement)?;
    // last: setting the rules needs calls no confined program does
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    filters.apply()?;
    Ok(confined)
}

/// Gives up the rights a program of root has, such as raising its limits, for this thread and what it becomes.
///
/// The bounding set, what a later program could get at most, needs one of these rights to be made smaller. A process
/// without it keeps the set and gains nothing from it: no new privileges are given to it any more.
#[cfg(target_os = "linux")]
fn drop_capabilities() -> rustix::io::Result<()> {
    use rustix::io::Errno;
    use rustix::thread::{
        CapabilitySet, CapabilitySets, capabilities, capability_is_in_bounding_set, remove_capability_from_bounding_set, set_capabilities,
    };

    if capabilities(None)?.effective.contains(CapabilitySet::SETPCAP) {
        for number in 0..u64::BITS {
            let capability = CapabilitySet::from_bits_retain(1 << number);
            match capability_is_in_bounding_set(capability) {
                Ok(true) => remove_capability_from_bounding_set(capability)?,
                Ok(false) => {}
                // past the newest one this kernel has
                Err(Errno::INVAL) => break,
                Err(error) => return Err(error),
            }
        }
    }
    // the ambient set goes with these
    let none = CapabilitySet::empty();
    set_capabilities(None, CapabilitySets { effective: none, permitted: none, inheritable: none })
}

/// The process with the number `id`. 0 and what the system never gives are none.
pub(super) fn pid(id: u32) -> Option<Pid> {
    Pid::from_raw(i32::try_from(id).ok()?)
}

/// The kernel kills this process when the thread that started it ends. A parent that ended before that was set up
/// sends no signal any more, so it is looked at afterwards.
fn end_with(parent: Pid) -> Result<(), ConfineError> {
    #[cfg(target_os = "linux")]
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL))
        .map_err(|cause| ConfineError::Limit { limit: "the module's life", cause: cause.into() })?;
    if rustix::process::getppid() == Some(parent) {
        Ok(())
    } else {
        Err(ConfineError::ParentEnded)
    }
}

fn limit_files(confinement: &Confinement) -> Result<(), ConfineError> {
    // the memory of a process must not land in a file the person did not ask for
    set("core dumps", Resource::Core, 0)?;
    let open = if confinement.gpu { OPEN_FILES_WITH_GPU_MAX } else { OPEN_FILES_MAX };
    set("open files", Resource::Nofile, open)?;
    set("written files", Resource::Fsize, file_max(confinement))
}

/// The most bytes in one file. With the GPU also in one piece of memory the program has as a file, which the system
/// limits as one: a driver that asks for a byte too much would end the program.
fn file_max(confinement: &Confinement) -> u64 {
    let written = confinement.writable().map_or(0, |written| written.get());
    if confinement.gpu {
        written.max(confinement.memory.map_or(u64::MAX, |memory| memory.get()))
    } else {
        written
    }
}

fn limit_memory(confinement: &Confinement) -> Result<(), ConfineError> {
    if let Some(memory) = confinement.memory {
        let memory = memory.get();
        // a GPU's driver keeps addresses for all memory of the PC and the GPU, many times what it uses
        if !confinement.gpu {
            set("address space", Resource::As, memory.saturating_add(ADDRESSES_OVER_MEMORY_MAX.get()))?;
        }
        set("memory", Resource::Data, memory)?;
    }
    Ok(())
}

/// Sets a limit for good: `max`, or the limit this process already has where that is lower.
pub(super) fn set(limit: &'static str, resource: Resource, max: u64) -> Result<(), ConfineError> {
    let max = getrlimit(resource).maximum.map_or(max, |held| held.min(max));
    let limits = Rlimit { current: Some(max), maximum: Some(max) };
    setrlimit(resource, limits).map_err(|cause| ConfineError::Limit { limit, cause: io::Error::from(cause) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_the_bytes_granted_and_with_the_gpu_as_many_as_memory() {
        let mut confinement = Confinement {
            memory: Some(Bytes::new(100)),
            read: Vec::new(),
            write: vec!["/work".into()],
            written: Some(Bytes::new(7)),
            network: false,
            gpu: false,
            devices: Vec::new(),
        };
        assert_eq!(file_max(&confinement), 7);
        confinement.gpu = true;
        assert_eq!(file_max(&confinement), 100);
        confinement.written = Some(Bytes::new(1000));
        assert_eq!(file_max(&confinement), 1000);
        confinement.memory = None;
        assert_eq!(file_max(&confinement), u64::MAX);
        confinement.gpu = false;
        confinement.written = None;
        assert_eq!(file_max(&confinement), 0);
        // bytes granted and no folder for them
        confinement.written = Some(Bytes::new(7));
        confinement.write.clear();
        assert_eq!(file_max(&confinement), 0);
    }
}
