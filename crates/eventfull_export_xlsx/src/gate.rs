//! The output under the archive, shut once an export ends early.

use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// An output that takes everything and passes nothing on once it is shut, by its first error or by [ShutOnDrop].
///
/// A dropped [ZipWriter](zip::ZipWriter) still tries to end its archive and prints when that fails. An export that
/// was stopped has no use for an ended archive, so what is written after it goes nowhere.
pub(crate) struct Gate<W> {
    out: W,
    shut: Arc<AtomicBool>,
    /// Where a write goes and where the output ends, kept for the seeks of a shut gate.
    at: u64,
    end: u64,
}

/// Shuts a [Gate] when it is dropped.
pub(crate) struct ShutOnDrop(pub(crate) Arc<AtomicBool>);

impl Drop for ShutOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl<W> Gate<W> {
    pub(crate) fn new(out: W, shut: Arc<AtomicBool>) -> Self {
        Self { out, shut, at: 0, end: 0 }
    }

    fn is_shut(&self) -> bool {
        self.shut.load(Ordering::Relaxed)
    }

    /// `done`, and the gate shut where it is an error.
    fn told<T>(&self, done: std::io::Result<T>) -> std::io::Result<T> {
        // An interrupted write is tried again.
        if done.as_ref().is_err_and(|e| e.kind() != std::io::ErrorKind::Interrupted) {
            self.shut.store(true, Ordering::Relaxed);
        }
        done
    }
}

impl<W: Write> Write for Gate<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let taken = if self.is_shut() {
            bytes.len()
        } else {
            let done = self.out.write(bytes);
            self.told(done)?
        };
        self.at += taken as u64;
        self.end = self.end.max(self.at);
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.is_shut() {
            return Ok(());
        }
        let done = self.out.flush();
        self.told(done)
    }
}

impl<W: Seek> Seek for Gate<W> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = if self.is_shut() {
            match to {
                SeekFrom::Start(at) => at,
                SeekFrom::Current(by) => self.at.saturating_add_signed(by),
                SeekFrom::End(by) => self.end.saturating_add_signed(by),
            }
        } else {
            let done = self.out.seek(to);
            self.told(done)?
        };
        Ok(self.at)
    }
}
