//! Writes that fail as on a full disk, made by the limit the system sets on the size of the files a process writes.

/// The largest file this process may write, until dropped: a write past it fails in the process and is not fatal to it.
///
/// Of the whole process: a test that sets it runs in a process of its own, as nextest runs each.
#[derive(Debug)]
pub struct FileSizeMax {
    before: libc::rlimit,
}

impl FileSizeMax {
    /// Let no file grow past `bytes`.
    ///
    /// # Panics
    ///
    /// When the system refuses the limit.
    #[expect(
        unsafe_code,
        reason = "the signal of a write past the limit is ignored, which no safe binding offers"
    )]
    pub fn set(bytes: u64) -> Self {
        let mut before = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `before` outlives the call, which writes it
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &raw mut before) }, 0, "the limit now");
        // SAFETY: SIG_IGN installs no handler, so no code runs on the signal
        assert_ne!(unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) }, libc::SIG_ERR, "the signal ignored");
        let now = libc::rlimit { rlim_cur: bytes, ..before };
        // SAFETY: `now` outlives the call, which reads it
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &raw const now) }, 0, "the limit set");
        Self { before }
    }
}

impl Drop for FileSizeMax {
    #[expect(unsafe_code, reason = "the limit this value found is set again")]
    fn drop(&mut self) {
        // SAFETY: `before` outlives the call, which reads it; only the soft limit was lowered, so it may rise again
        unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &raw const self.before) };
    }
}
