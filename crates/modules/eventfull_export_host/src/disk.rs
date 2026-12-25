//! The room an export leaves on the disk it writes to.

use std::io::Error;
use std::path::{Path, PathBuf};

use crate::ExportError;

/// The share of a disk an export leaves free: one part of so many. A disk that is full stops the recordings that run and
/// the system itself; both can live on a hundredth until the person acts.
const FREE_PARTS: u64 = 100;
/// The most bytes an export leaves free: on a large disk a hundredth is more than anybody needs.
const FREE_MAX: u64 = 2 << 30;
/// The most bytes written between two looks at the disk: others write to it too.
const LOOK_EVERY: u64 = 16 << 20;

/// How full a disk is, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Space {
    pub(crate) free: u64,
    /// 0 where the file system does not say.
    pub(crate) total: u64,
}

impl Space {
    /// Of the disk that holds `folder`.
    #[cfg(not(target_arch = "wasm32"))]
    fn of(folder: &Path) -> Result<Self, Error> {
        let stats = fs4::statvfs(folder)?;
        Ok(Self { free: stats.available_space(), total: stats.total_space() })
    }

    /// A browser has no disk to ask.
    #[cfg(target_arch = "wasm32")]
    #[expect(clippy::unnecessary_wraps, reason = "the same signature as on a PC")]
    fn of(_folder: &Path) -> Result<Self, Error> {
        Ok(Self { free: 0, total: 0 })
    }
}

/// Asks how full the disk of a folder is.
type Ask<'a> = Box<dyn Fn(&Path) -> Result<Space, Error> + 'a>;

/// The disk an export writes to.
pub(crate) struct Disk<'a> {
    folder: PathBuf,
    ask: Ask<'a>,
    /// The bytes that may be written before the next look.
    room: u64,
}

impl<'a> Disk<'a> {
    /// The one that holds the folder of `target`.
    pub(crate) fn of(target: &Path) -> Self {
        let folder = target.parent().filter(|folder| !folder.as_os_str().is_empty());
        Self::asking(folder.unwrap_or(Path::new(".")), Space::of)
    }

    fn asking(folder: &Path, ask: impl Fn(&Path) -> Result<Space, Error> + 'a) -> Self {
        Self { folder: folder.to_owned(), ask: Box::new(ask), room: 0 }
    }

    /// Takes room for `bytes`; an error where the disk would be too full with them.
    pub(crate) fn take(&mut self, bytes: u64) -> Result<(), ExportError> {
        if bytes > self.room {
            self.room = self.look(bytes)?;
        }
        self.room = self.room.saturating_sub(bytes);
        Ok(())
    }

    /// The room until the next look, enough for `bytes`.
    fn look(&self, bytes: u64) -> Result<u64, ExportError> {
        let space = (self.ask)(&self.folder)?;
        let kept = (space.total / FREE_PARTS).min(FREE_MAX);
        let room = if space.total == 0 {
            u64::MAX
        } else {
            space.free.saturating_sub(kept)
        };
        if room < bytes {
            return Err(ExportError::DiskFull { folder: self.folder.clone(), kept });
        }
        Ok(room.min(LOOK_EVERY.max(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Disk, LOOK_EVERY, Space};
    use crate::ExportError;
    use std::cell::Cell;
    use std::path::Path;

    const GIB: u64 = 1 << 30;

    #[test]
    fn a_hundredth_of_the_disk_stays_free() {
        let free = Cell::new(GIB + LOOK_EVERY + 5);
        let mut disk = Disk::asking(Path::new("out"), |_| Ok(Space { free: free.get(), total: 100 * GIB }));
        disk.take(5).expect("there is room");
        disk.take(LOOK_EVERY - 5).expect("there is still room");
        free.set(GIB + 5);
        disk.take(5).expect("exactly to the limit");
        free.set(GIB);
        let error = disk.take(1).expect_err("one byte too many");
        assert!(matches!(error, ExportError::DiskFull { kept: GIB, .. }), "{error:?}");
        assert_eq!(
            error.to_string(),
            "the disk of out is nearly full: an export leaves 1.00 GiB of it free. Free some space or choose another disk"
        );
    }

    #[test]
    fn a_large_disk_keeps_two_gibibytes_free() {
        let mut disk = Disk::asking(Path::new("out"), |_| Ok(Space { free: 35 * GIB, total: 4000 * GIB }));
        disk.take(1 << 10).expect("less than a hundredth is free, and enough");
        let mut disk = Disk::asking(Path::new("out"), |_| Ok(Space { free: 2 * GIB, total: 4000 * GIB }));
        let error = disk.take(1).expect_err("one byte too many");
        assert!(matches!(error, ExportError::DiskFull { kept, .. } if kept == 2 * GIB), "{error:?}");
    }

    #[test]
    fn what_others_write_is_seen() {
        let free = Cell::new(50 * GIB);
        let mut disk = Disk::asking(Path::new("out"), |_| Ok(Space { free: free.get(), total: 100 * GIB }));
        disk.take(1).expect("there is room");
        free.set(0);
        let taken = (0..=LOOK_EVERY >> 10).find(|_| disk.take(1 << 10).is_err());
        assert!(taken.is_some(), "it looks again after {LOOK_EVERY} bytes at the latest");
    }

    #[test]
    fn a_file_system_that_does_not_say_has_room() {
        let mut disk = Disk::asking(Path::new("out"), |_| Ok(Space { free: 0, total: 0 }));
        disk.take(GIB).expect("nothing is known against it");
    }
}
