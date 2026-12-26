//! A module that outlived its app, on Linux: named in its private folder at the start, ended by the next start of the app.
//!
//! A process id alone may belong to another program by then. So the time the process began is kept with it, and which
//! start of the system that time counts from. The process is held through a descriptor before it is compared, so what is
//! compared is what is ended.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

/// The file in a private folder that names its module.
const NOTE: &str = "process";
/// How long an ended module may take to be gone.
const GONE_MAX: Duration = Duration::from_secs(5);
/// The place of the time a process began in the kernel's line about it, counted after the name in parentheses.
const BEGAN: usize = 19;

/// Names the process `id`, started by this one, as the module of the private `folder`.
pub(crate) fn note(folder: &Path, id: u32) -> io::Result<()> {
    fs::write(folder.join(NOTE), named(id)?)
}

/// Ends the module of the private `folder` that no app holds, if it still runs. Whether it did.
///
/// # Errors
///
/// The system does not tell of the process or refuses its end, or it is not gone in time.
pub(crate) fn end(folder: &Path) -> io::Result<bool> {
    let noted = match fs::read_to_string(folder.join(NOTE)) {
        Ok(noted) => noted,
        // an app that ended before the start
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // one that was cut off when the PC lost its power names nobody
    let Some(id) = noted.split(' ').next().and_then(|id| id.parse::<u32>().ok()) else {
        return Ok(false);
    };
    let Some(pid) = i32::try_from(id).ok().and_then(Pid::from_raw) else {
        return Ok(false);
    };
    let process = match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(process) => process,
        Err(Errno::SRCH) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match named(id) {
        Ok(now) if now == noted => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    match pidfd_send_signal(&process, Signal::KILL) {
        Ok(()) => {}
        Err(Errno::SRCH) => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let limit = Timespec::try_from(GONE_MAX).map_err(io::Error::other)?;
    loop {
        // readable once it ended
        match poll(&mut [PollFd::new(&process, PollFlags::IN)], Some(&limit)) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::TimedOut, "a module that outlived its app does not end")),
            Ok(_) => return Ok(true),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// The process `id` as no other one is named: its id, the time it began, and this start of the system.
fn named(id: u32) -> io::Result<String> {
    let line = fs::read_to_string(format!("/proc/{id}/stat"))?;
    let system = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    // a name may hold spaces and parentheses
    let began = line.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(BEGAN));
    let began = began.ok_or_else(|| io::Error::other("the system does not say when the process began"))?;
    Ok(format!("{id} {began} {}", system.trim_end()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Command, Stdio};

    use super::*;

    /// A program that runs until its input closes.
    fn waiting() -> Child {
        Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().expect("it starts")
    }

    #[test]
    fn the_noted_process_is_ended_once() {
        let folder = tempfile::tempdir().expect("a folder");
        assert!(!end(folder.path()).expect("nothing noted"));
        let mut child = waiting();
        note(folder.path(), child.id()).expect("noted");
        assert!(end(folder.path()).expect("ended"));
        assert_eq!(child.wait().expect("it ended").signal(), Some(9));
        assert!(!end(folder.path()).expect("it is gone"));
    }

    #[test]
    fn another_process_with_the_same_id_goes_on() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut child = waiting();
        let noted = named(child.id()).expect("it runs");
        let [id, began, system] = noted.split(' ').collect::<Vec<_>>()[..] else {
            panic!("three words: {noted}")
        };
        for other in [
            format!("{id} {began}0 {system}"),
            format!("{id} {began} another"),
            id.to_owned(),
            String::new(),
            "-1 0 0".to_owned(),
        ] {
            fs::write(folder.path().join(NOTE), &other).expect("noted");
            assert!(!end(folder.path()).expect("no error"), "{other}");
        }
        drop(child.stdin.take());
        assert!(child.wait().expect("it ends").success(), "it ended by itself");
    }
}
