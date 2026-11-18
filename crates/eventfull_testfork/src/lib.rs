//! Tests only: a child process forked from the test and held, holding a copy of every descriptor the test has open,
//! until it is let go. A child an application spawns does the same between its fork and its exec; holding it there
//! makes that race happen every time, with no sleep and no retry.
//!
//! The child only reads a pipe and exits with `_exit`: async-signal-safe calls only, nothing of the parent runs in it
//! (no destructors, no atexit handlers), and it leaves no core dump.
#![cfg(unix)]
#![deny(unsafe_code)]
#![warn(clippy::undocumented_unsafe_blocks)]

/// A forked child that holds the parent's descriptors as they were at the fork, until dropped: then it exits and is
/// reaped.
#[derive(Debug)]
pub struct HeldChild {
    pid: libc::pid_t,
    /// The pipe's write end: closed, the child's read returns
    release: libc::c_int,
}

impl HeldChild {
    /// Fork the child.
    ///
    /// # Panics
    ///
    /// When the pipe or the fork fails.
    #[expect(
        unsafe_code,
        reason = "pipe, fork, close, read and _exit have no safe binding that forks a bare child"
    )]
    pub fn fork() -> Self {
        let mut pipe: [libc::c_int; 2] = [0; 2];
        // SAFETY: `pipe` is an array of two descriptors the call writes
        assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0, "a pipe");
        // SAFETY: the child calls only close, read and _exit, each async-signal-safe, so a fork of a process with
        // other threads is sound
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let mut byte = 0u8;
            // SAFETY: the child's own copies of the pipe's ends; `byte` outlives the read; _exit runs nothing of the
            // parent and never returns
            unsafe {
                libc::close(pipe[1]);
                libc::read(pipe[0], (&raw mut byte).cast(), 1);
                libc::_exit(0);
            }
        }
        assert!(pid > 0, "forked");
        // SAFETY: the parent's read end, not used again
        unsafe { libc::close(pipe[0]) };
        HeldChild { pid, release: pipe[1] }
    }
}

impl Drop for HeldChild {
    #[expect(unsafe_code, reason = "close and waitpid of the child this value forked")]
    fn drop(&mut self) {
        let mut status = 0;
        // SAFETY: the write end this value owns, closed once, so the child's read returns and it exits; then the
        // child it forked is reaped
        unsafe {
            libc::close(self.release);
            libc::waitpid(self.pid, &mut status, 0);
        }
    }
}
