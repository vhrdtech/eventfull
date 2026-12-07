//! A cold page cache for the first-look benches, without root: each file of a folder is flushed, then its pages
//! are dropped with `posix_fadvise(DONTNEED)`. Clean pages of a file go; the kernel's dentry and inode caches stay.

use std::path::Path;

use rustix::fs::{Advice, fadvise, fsync};

/// Drop the cached pages of every file under `dir`.
pub(crate) fn drop_cache(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            drop_cache(&path)?;
        } else {
            let f = std::fs::File::open(&path)?;
            fsync(&f)?;
            fadvise(&f, 0, None, Advice::DontNeed)?;
        }
    }
    Ok(())
}
