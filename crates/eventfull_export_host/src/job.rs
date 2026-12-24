//! The job of an export: the pieces carried from the source to the file, told as they go, stopped when asked.

use core::ops::ControlFlow;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::{ExportError, Format, Options, Output, Rows, SampleFormat, Samples, Source};

/// Names tried for the file beside the target before giving up.
const PART_TRIES_MAX: u32 = 64;
/// Bytes gathered before a write to the file.
const BUFFER: usize = 1 << 16;

/// How far an export got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Rows written; for samples the frames, those missing included.
    pub rows: u64,
    /// Rows or frames in all, where the source knows.
    pub total: Option<u64>,
}

/// What an export wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// Rows written; for samples the frames, those missing included.
    pub rows: u64,
}

/// What an export tells its progress to: it answers whether to go on.
type Pace<'a> = &'a (dyn Fn(Progress) -> ControlFlow<()> + Sync);

/// Writes `source` as `format` to the file at `path`, over one that is there.
///
/// The file is written beside its target and renamed over it at the end. An export that fails or stops leaves no
/// file of its own and keeps the old one. `pace` is told the progress at each piece and each write to the disk, and
/// stops the export with `Break`.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it; else what failed.
pub fn export(source: &mut dyn Source, format: &dyn Format, options: Options, path: &Path, pace: Pace<'_>) -> Result<Done, ExportError> {
    options.check()?;
    let told = Told::new(source.head().rows(), pace);
    let mut done = Done { rows: 0 };
    beside(path, &told, |out| {
        done = pump(source, format, options, out, &told)?;
        Ok(())
    })?;
    Ok(done)
}

/// Writes `source` as `format` to `out`, such as a buffer for a clipboard, with `pace` as [export()] has it.
///
/// # Errors
///
/// As [export()].
pub fn export_to(
    source: &mut dyn Source,
    format: &dyn Format,
    options: Options,
    out: impl Output,
    pace: Pace<'_>,
) -> Result<Done, ExportError> {
    options.check()?;
    let told = Told::new(source.head().rows(), pace);
    let written = pump(source, format, options, Box::new(Paced { out, told: &told }), &told);
    told.named(written)
}

/// Writes `samples` as `format` to the file at `path`, over one that is there, as [export()] does. The progress counts
/// frames.
///
/// # Errors
///
/// [ExportError::Unfit] before any file is made, for samples the format does not take; else as [export()].
pub fn export_samples(samples: &mut dyn Samples, format: &dyn SampleFormat, path: &Path, pace: Pace<'_>) -> Result<Done, ExportError> {
    format.fits(samples.head())?;
    let told = Told::new(samples.head().frames, pace);
    let mut done = Done { rows: 0 };
    beside(path, &told, |out| {
        done = pump_samples(samples, format, out, &told)?;
        Ok(())
    })?;
    Ok(done)
}

/// Writes `samples` as `format` to `out`, such as a buffer, with `pace` as [export_samples] has it.
///
/// # Errors
///
/// As [export_samples].
pub fn export_samples_to(
    samples: &mut dyn Samples,
    format: &dyn SampleFormat,
    out: impl Output,
    pace: Pace<'_>,
) -> Result<Done, ExportError> {
    format.fits(samples.head())?;
    let told = Told::new(samples.head().frames, pace);
    let written = pump_samples(samples, format, Box::new(Paced { out, told: &told }), &told);
    told.named(written)
}

/// Writes a file at `path` through `write` as [export()] does: beside, then renamed. For a format of its own shape,
/// such as a picture, which is neither a table nor samples.
///
/// # Errors
///
/// As [export()].
pub fn to_file(
    path: &Path,
    pace: Pace<'_>,
    write: impl FnOnce(Box<dyn Output + '_>) -> Result<(), ExportError>,
) -> Result<(), ExportError> {
    beside(path, &Told::new(None, pace), write)
}

/// Carries the pieces of `source` to `out`.
fn pump(
    source: &mut dyn Source,
    format: &dyn Format,
    options: Options,
    out: Box<dyn Output + '_>,
    told: &Told<'_>,
) -> Result<Done, ExportError> {
    // The writer borrows the head while the source reads on.
    let head = source.head().clone();
    let mut writer = format.begin(&head, options, out)?;
    let mut rows = Rows::of(&head);
    loop {
        told.go_on()?;
        rows.clear();
        source.next(&mut rows).map_err(ExportError::Source)?;
        if rows.is_empty() {
            break;
        }
        writer.rows(&rows)?;
        told.add(rows.len() as u64);
    }
    writer.finish()?;
    Ok(Done { rows: told.rows.load(Ordering::Relaxed) })
}

/// Carries the blocks of `samples` to `out`, each checked against the head, so that a format need not.
fn pump_samples(
    samples: &mut dyn Samples,
    format: &dyn SampleFormat,
    out: Box<dyn Output + '_>,
    told: &Told<'_>,
) -> Result<Done, ExportError> {
    // The writer borrows the head while the source reads on.
    let head = samples.head().clone();
    let mut writer = format.begin(&head, out)?;
    loop {
        told.go_on()?;
        let Some(block) = samples.next().map_err(ExportError::Source)? else {
            break;
        };
        let frames = block.frames(&head)?;
        writer.block(&block)?;
        told.add(block.missing.saturating_add(frames));
    }
    writer.finish()?;
    Ok(Done { rows: told.rows.load(Ordering::Relaxed) })
}

/// Runs `write` on a file beside `path`, then renames it over `path`.
fn beside(path: &Path, told: &Told<'_>, write: impl FnOnce(Box<dyn Output + '_>) -> Result<(), ExportError>) -> Result<(), ExportError> {
    told.go_on()?;
    let part = Part::create(path)?;
    let out = BufWriter::with_capacity(BUFFER, Paced { out: &part.file, told });
    told.named(write(Box::new(out)))?;
    told.go_on()?;
    part.keep(path)
}

/// The progress of an export and whether it was stopped, shared by the loop and the output.
struct Told<'a> {
    rows: AtomicU64,
    total: Option<u64>,
    stopped: AtomicBool,
    pace: Pace<'a>,
}

impl<'a> Told<'a> {
    fn new(total: Option<u64>, pace: Pace<'a>) -> Self {
        Self {
            rows: AtomicU64::new(0),
            total,
            stopped: AtomicBool::new(false),
            pace,
        }
    }

    fn add(&self, rows: u64) {
        self.rows.fetch_add(rows, Ordering::Relaxed);
    }

    /// Tells the progress; an error once the export is to stop.
    fn go_on(&self) -> Result<(), ExportError> {
        let now = Progress { rows: self.rows.load(Ordering::Relaxed), total: self.total };
        if (self.pace)(now).is_break() {
            self.stopped.store(true, Ordering::Relaxed);
        }
        if self.stopped.load(Ordering::Relaxed) {
            Err(ExportError::Stopped)
        } else {
            Ok(())
        }
    }

    /// `written`, or that it was stopped, when a stop is why a write failed.
    fn named<T>(&self, written: Result<T, ExportError>) -> Result<T, ExportError> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err(ExportError::Stopped);
        }
        written
    }
}

/// An output that tells the progress at each write, so that a long end of a file can be stopped too.
struct Paced<'a, W> {
    out: W,
    told: &'a Told<'a>,
}

impl<W: Write> Write for Paced<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.told.go_on().map_err(std::io::Error::other)?;
        self.out.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl<W: Seek> Seek for Paced<'_, W> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.out.seek(to)
    }
}

/// A file beside its target, removed when it is dropped before [Part::keep].
struct Part {
    file: File,
    path: PathBuf,
    kept: bool,
}

impl Part {
    /// A new file beside `target`, hidden, with a name no file has.
    fn create(target: &Path) -> Result<Self, ExportError> {
        let name = target.file_name().ok_or_else(|| ExportError::NoFileName(target.to_owned()))?;
        let mut tried = 0;
        loop {
            let mut part = OsString::from(".");
            part.push(name);
            part.push(format!(".part-{}-{tried}", std::process::id()));
            let path = target.with_file_name(part);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { file, path, kept: false }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && tried < PART_TRIES_MAX => tried += 1,
                Err(error) => return Err(ExportError::File { doing: "created", path, error }),
            }
        }
    }

    /// Puts the file in the place of `target` once the disk has it.
    fn keep(mut self, target: &Path) -> Result<(), ExportError> {
        self.file.sync_all()?;
        std::fs::rename(&self.path, target).map_err(|error| ExportError::File { doing: "put in place", path: target.to_owned(), error })?;
        self.kept = true;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.kept {
            // The export already ends with the error that matters; a file that cannot be removed is hidden and named a part.
            drop(std::fs::remove_file(&self.path));
        }
    }
}
