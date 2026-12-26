//! The files a format writes, held until the host takes their bytes.

use std::collections::VecDeque;
use std::io::{self, Error, ErrorKind, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_export_api::PieceOwned;

/// The most bytes of one export that may wait for the host. A writer that would pass it gets an error: it gives the end
/// of its files in parts with [End::More](crate::End).
pub const WAITING_MAX: usize = 64 << 20;
/// The most pieces of one step. Each has a head of its own, which the size of a step does not count.
const PIECES_MAX: usize = 1 << 16;

/// The files of one export, in the order of its verdict.
#[derive(Debug, Clone)]
pub struct Files(Arc<Mutex<Outputs>>);

/// What is known of the files, and the bytes that wait.
#[derive(Debug)]
struct Outputs {
    files: Vec<Output>,
    /// The most bytes of one piece.
    piece_max: usize,
    /// The bytes that wait, over all files.
    waiting: usize,
}

/// One file.
#[derive(Debug, Default)]
struct Output {
    /// Its length so far, with the bytes that wait.
    len: u64,
    /// The bytes that wait, in the order they were written.
    pieces: VecDeque<(u64, Vec<u8>)>,
}

impl Files {
    /// `count` files, their bytes in pieces of at most `piece_max`.
    pub(crate) fn new(count: usize, piece_max: usize) -> Self {
        Self(Arc::new(Mutex::new(Outputs {
            files: (0..count).map(|_| Output::default()).collect(),
            piece_max,
            waiting: 0,
        })))
    }

    /// File `n` of the verdict, to write from its start. Writing to a file the verdict did not name is an error.
    pub fn file(&self, n: u16) -> OutFile {
        OutFile { files: self.clone(), n, at: 0 }
    }

    /// Whether bytes wait for the host.
    pub(crate) fn is_waiting(&self) -> bool {
        self.lock().waiting > 0
    }

    /// How many bytes wait for the host.
    pub(crate) fn waiting(&self) -> usize {
        self.lock().waiting
    }

    /// The next bytes for the host, at most as many as a piece holds.
    pub(crate) fn take(&self) -> Vec<PieceOwned> {
        let mut outputs = self.lock();
        let Outputs { files, waiting, piece_max } = &mut *outputs;
        let (mut taken, mut room) = (Vec::new(), *piece_max);
        for (n, file) in (0_u16..).zip(files) {
            while room > 0 && taken.len() < PIECES_MAX {
                let Some((at, mut bytes)) = file.pieces.pop_front() else { break };
                if bytes.len() > room {
                    let rest = bytes.split_off(room);
                    file.pieces.push_front((at + room as u64, rest));
                }
                room -= bytes.len();
                *waiting -= bytes.len();
                taken.push(PieceOwned { file: n, at, bytes });
            }
        }
        taken
    }

    fn lock(&self) -> MutexGuard<'_, Outputs> {
        // what a panicking writer left is still whole pieces
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Outputs {
    fn write(&mut self, n: u16, at: u64, bytes: &[u8]) -> io::Result<()> {
        if self.waiting + bytes.len() > WAITING_MAX {
            let reason = format!("more than {} MiB of the files wait to be written", WAITING_MAX >> 20);
            return Err(Error::new(ErrorKind::OutOfMemory, reason));
        }
        let most = self.piece_max;
        let file = self.files.get_mut(usize::from(n)).ok_or_else(|| no_file(n))?;
        self.waiting += bytes.len();
        file.len = file.len.max(at + bytes.len() as u64);
        match file.pieces.back_mut() {
            Some((start, last)) if *start + last.len() as u64 == at && last.len() + bytes.len() <= most => {
                last.extend_from_slice(bytes);
            }
            _ => {
                // whole pieces, so that taking one copies nothing
                let parts = (at..).step_by(most).zip(bytes.chunks(most));
                file.pieces.extend(parts.map(|(at, part)| (at, part.to_vec())));
            }
        }
        Ok(())
    }
}

fn no_file(n: u16) -> Error {
    Error::new(ErrorKind::NotFound, format!("the verdict names no file {n}"))
}

/// A file being written. It takes writing and seeking within what is written so far, so a head can be filled in at the
/// end. It cannot be read.
#[derive(Debug)]
pub struct OutFile {
    files: Files,
    n: u16,
    at: u64,
}

impl Write for OutFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.files.lock().write(self.n, self.at, bytes)?;
        self.at += bytes.len() as u64;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for OutFile {
    /// Moves within the file. Past its end is an error: a file has no holes.
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = match self.files.lock().files.get(usize::from(self.n)) {
            Some(file) => file.len,
            None => return Err(no_file(self.n)),
        };
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at
            .filter(|at| *at <= len)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "a seek outside of what is written"))?;
        Ok(self.at)
    }
}
