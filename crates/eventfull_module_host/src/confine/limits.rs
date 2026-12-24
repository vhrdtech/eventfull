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
    let filters = super::calls::Filters::new(confinement.network, next)?;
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
    set("open files", Resource::Nofile, OPEN_FILES_MAX)?;
    let written = if confinement.write.is_empty() { 0 } else { WRITTEN_FILE_MAX.get() };
    set("written files", Resource::Fsize, written)
}

fn limit_memory(confinement: &Confinement) -> Result<(), ConfineError> {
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
