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
/// One file it writes. How many it writes is not limited.
const WRITTEN_FILE_MAX: Bytes<u64> = Bytes::new(4 << 30);

/// Limits this process as `confinement` says. `parent` is the process it must end with.
pub(super) fn confine(confinement: &Confinement, parent: Option<Pid>) -> Result<Confined, ConfineError> {
    end_with(parent)?;
    // a program with more rights than the person started from here gets none of them; Landlock needs it too
    #[cfg(target_os = "linux")]
    rustix::thread::set_no_new_privs(true).map_err(|cause| ConfineError::Limit { limit: "privileges", cause: cause.into() })?;
    set_limits(confinement)?;
    #[cfg(target_os = "linux")]
    let closes = super::open::Closes::on_linux(super::rules::enforce(confinement)?);
    // last: setting the rules needs calls no confined program does
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    super::calls::refuse(confinement.network)?;
    #[cfg(not(target_os = "linux"))]
    let closes = super::open::Closes::here();
    Ok(Confined { open: parts(&closes, confinement) })
}

/// The kernel kills this process when the thread that started it ends. A parent that ended before that was set up
/// sends no signal any more, so it is looked at afterwards.
fn end_with(parent: Option<Pid>) -> Result<(), ConfineError> {
    #[cfg(target_os = "linux")]
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL))
        .map_err(|cause| ConfineError::Limit { limit: "the module's life", cause: cause.into() })?;
    if rustix::process::getppid() == parent {
        Ok(())
    } else {
        Err(ConfineError::ParentEnded)
    }
}

fn set_limits(confinement: &Confinement) -> Result<(), ConfineError> {
    // the memory of a process must not land in a file the person did not ask for
    set("core dumps", Resource::Core, 0)?;
    set("open files", Resource::Nofile, OPEN_FILES_MAX)?;
    let written = if confinement.write.is_empty() { 0 } else { WRITTEN_FILE_MAX.get() };
    set("written files", Resource::Fsize, written)?;
    if let Some(memory) = confinement.memory {
        let memory = memory.get();
        set("address space", Resource::As, memory.saturating_add(ADDRESSES_OVER_MEMORY_MAX.get()))?;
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
