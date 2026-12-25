//! What the app has open and a module must not get: files, sockets and pipes pass to a program by `exec`.
//!
//! Rust opens everything closed on `exec`, a C library in the app may not. The rules on files and the filter look at
//! opening only, so what is open already would pass both.

use std::{fs, io};

use super::ConfineError;

/// The first number after the input, output and standard error, which the module gets.
const FIRST: i32 = 3;

/// Marks everything open besides the input, output and standard error as closed on `exec`. Call it before the rules on
/// files, which close the list it reads.
pub(super) fn close_on_exec() -> Result<(), ConfineError> {
    close_fds::set_fds_cloexec(FIRST, &[]);
    // it tells no error, so the system is asked
    check().map_err(ConfineError::Inherited)
}

/// Fails when something would stay open, or when the system does not tell.
#[cfg(target_os = "linux")]
fn check() -> io::Result<()> {
    for entry in fs::read_dir("/proc/self/fdinfo")? {
        let entry = entry?;
        let number: i32 = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            .ok_or_else(|| io::Error::other("an open file has no number"))?;
        if number >= FIRST && !closes_on_exec(&fs::read_to_string(entry.path())?) {
            return Err(io::Error::other(format!("the open file {number} can't be kept from it")));
        }
    }
    Ok(())
}

/// Fails when the system does not list what is open, which the marking relies on. A Mac does not tell the marks.
#[cfg(not(target_os = "linux"))]
fn check() -> io::Result<()> {
    for entry in fs::read_dir("/dev/fd")? {
        entry?;
    }
    Ok(())
}

/// Whether what the kernel says of an open file has the mark. No flags at all count as none.
#[cfg(target_os = "linux")]
fn closes_on_exec(info: &str) -> bool {
    info.lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
        .is_some_and(|flags| flags & libc::O_CLOEXEC != 0)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_read_from_the_flags() {
        assert!(closes_on_exec("pos:\t0\nflags:\t02100000\nmnt_id:\t25\n"));
        assert!(!closes_on_exec("pos:\t0\nflags:\t0100002\nmnt_id:\t25\n"));
        assert!(!closes_on_exec("pos:\t0\n"));
        assert!(!closes_on_exec("flags:\tnone\n"));
    }
}
