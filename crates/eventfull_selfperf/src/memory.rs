//! The process's resident set size, read from `/proc/self/statm` through a file kept open and a buffer on the stack:
//! no allocation per reading.

/// Bytes of `/proc/self/statm` read: its seven numbers of pages fit many times over.
#[cfg(target_os = "linux")]
const STATM_BYTES_MAX: usize = 128;

/// Reads the resident set size; none where the system does not tell (not Linux, `/proc` not mounted).
#[derive(Debug)]
pub(crate) struct Resident {
    #[cfg(target_os = "linux")]
    statm: Option<std::fs::File>,
}

impl Resident {
    /// Opens `/proc/self/statm` where there is one.
    pub(crate) fn new() -> Resident {
        Resident {
            #[cfg(target_os = "linux")]
            statm: std::fs::File::open("/proc/self/statm").ok(),
        }
    }

    /// The resident set size in bytes now.
    #[cfg(target_os = "linux")]
    pub(crate) fn bytes(&self) -> Option<u64> {
        use std::os::unix::fs::FileExt;
        let mut buf = [0u8; STATM_BYTES_MAX];
        let n = self.statm.as_ref()?.read_at(&mut buf, 0).ok()?;
        let pages = resident_pages(buf.get(..n)?)?;
        pages.checked_mul(rustix::param::page_size() as u64)
    }

    /// The resident set size in bytes now.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn bytes(&self) -> Option<u64> {
        None
    }
}

/// The second number of a `statm` line: resident pages.
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "read only from Linux's statm"))]
fn resident_pages(statm: &[u8]) -> Option<u64> {
    let field = statm.split(|b| *b == b' ').nth(1)?;
    if field.is_empty() {
        return None;
    }
    field.iter().try_fold(0u64, |n, b| match b {
        b'0'..=b'9' => n.checked_mul(10)?.checked_add(u64::from(b - b'0')),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::resident_pages;

    /// The second number is taken; a line without it or with anything but digits there reads as none.
    #[test]
    fn statm_lines() {
        assert_eq!(resident_pages(b"1234 567 89 1 0 300 0\n"), Some(567));
        assert_eq!(resident_pages(b"1234"), None);
        assert_eq!(resident_pages(b"1234 5x7 0"), None);
        assert_eq!(resident_pages(b"1234  0"), None);
        assert_eq!(resident_pages(b"1 99999999999999999999999 0"), None);
    }

    /// On Linux the process has a resident set.
    #[cfg(target_os = "linux")]
    #[test]
    fn resident_set_reads() {
        let r = super::Resident::new();
        assert!(r.bytes().is_some_and(|b| b > 0), "{:?}", r.bytes());
    }
}
