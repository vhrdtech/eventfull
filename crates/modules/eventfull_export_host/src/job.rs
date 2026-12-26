//! The job of an export: blocks carried from the sources to the module and its bytes to the files, told as they go, stopped
//! when asked.

use core::cell::Cell;
use core::ops::ControlFlow;
use std::io::SeekFrom;
use std::time::Duration;
use std::path::{Path, PathBuf};

use eventfull_export_api::{
    BLOCK_BYTES_MAX, BlockOwned, DataOwned, ExportErrorOwned, ExportModuleDyn, FactOwned, JobId, LossOwned, NextOwned, Place, RequestOwned,
    STEP_BYTES_MAX, StepOwned, TrackOwned, VerdictOwned,
};
use eventfull_module_api::GroupValueOwned;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::blocks::split_gap;
use crate::disk::Disk;
use crate::file::Part;
use crate::keep::{keep, refuse_others};
use crate::mark::mark_outside;
use crate::recorded::{BlockExporter, BlockModule};
use crate::{ExportError, Output, Source, answer, held, split_off};

/// The bytes a module may write for no row at all: heads, facts, tables of contents.
const ROOM_BYTES: u64 = 64 << 20;
/// The bytes it may write more for each value of a row. The longest honest one is a double without its exponent, 1.1 KB.
const ROOM_VALUE_BYTES: u64 = 2 << 10;
/// The bytes it may write more for each byte of a block, for text and bytes written escaped.
const ROOM_BYTE_BYTES: u64 = 64;

/// What to export, but for the tracks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Order {
    /// The id of the format.
    pub format: String,
    /// What the data is called.
    pub title: String,
    /// The program that asks and its version, for the file's origin.
    pub program: String,
    /// Where the data is from.
    pub facts: Vec<FactOwned>,
    /// Every settings group the format names, whole.
    pub settings: Vec<GroupValueOwned>,
}

/// How far an export got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Rows, frames or changes taken by the module, over all tracks. Frames not recorded are included.
    pub rows: u64,
    /// How many there are, where every source knows.
    pub total: Option<u64>,
    /// How much of the end of the files is done, once all rows are and the module knows it.
    pub end_permille: Option<u16>,
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    /// Rows, frames or changes, those not recorded included.
    pub rows: u64,
    /// The losses that only the data could show. Those known before are in the verdict.
    pub losses: Vec<LossOwned>,
}

/// What an export tells its progress to: it answers whether to go on.
pub type Pace<'a> = &'a dyn Fn(Progress) -> ControlFlow<()>;

/// Exports through one module.
#[derive(Clone, Copy)]
pub struct Exporter<'a> {
    module: &'a dyn ExportModuleDyn,
    pub(crate) cx: &'a CallContext,
    replace: &'a [PathBuf],
    is_origin_kept_back: bool,
    is_from_outside: bool,
}

impl Order {
    pub(crate) fn request(&self, sources: &[Box<dyn Source + '_>]) -> RequestOwned {
        self.request_of(sources.iter().map(|source| source.track()))
    }

    /// The request for `tracks`.
    pub(crate) fn request_of<'t>(&self, tracks: impl Iterator<Item = &'t TrackOwned>) -> RequestOwned {
        RequestOwned {
            format: self.format.clone(),
            title: self.title.clone(),
            program: self.program.clone(),
            facts: self.facts.clone(),
            tracks: tracks.cloned().collect(),
            settings: self.settings.clone(),
        }
    }
}

/// How long nothing may move before a program that takes blocks counts as stuck.
const IDLE_MAX: Duration = Duration::from_mins(1);

impl<'a> Exporter<'a> {
    /// Exports through `module`, called with `cx`.
    pub const fn new(module: &'a dyn ExportModuleDyn, cx: &'a CallContext) -> Self {
        Self {
            module,
            cx,
            replace: &[],
            is_origin_kept_back: false,
            is_from_outside: false,
        }
    }

    /// The same, writing over the files `replace` where they are targets. Any other file that is there ends the export.
    #[must_use]
    pub const fn replacing(self, replace: &'a [PathBuf]) -> Self {
        Self { replace, ..self }
    }

    /// The same, asking the module for its verdict without the title and the facts: it learns them once the export begins.
    /// What the format loses of them is then not in the verdict.
    #[must_use]
    pub const fn keeping_origin_back(self) -> Self {
        Self { is_origin_kept_back: true, ..self }
    }

    /// The same, marking the files on Windows as ones from outside, so that programs open them with care: for a module that is
    /// no part of the app. Other systems have no such mark.
    #[must_use]
    pub const fn from_outside(self) -> Self {
        Self { is_from_outside: true, ..self }
    }

    /// Exports of samples as recorded blocks through `module`, with what this exporter was told.
    pub fn over_blocks(self, module: &'a dyn BlockModule) -> BlockExporter<'a> {
        BlockExporter {
            exporter: Self { module: module.calls(), ..self },
            module,
            idle_max: IDLE_MAX,
        }
    }

    /// Whether `sources` can be exported as `order` says, what the files would not keep and which files there are; see
    /// [targets](crate::targets). Reads nothing from the sources but what they are.
    ///
    /// # Errors
    ///
    /// [ExportError::Module] with why the format does not take them; else what failed.
    pub async fn check(&self, order: &Order, sources: &[Box<dyn Source + '_>]) -> Result<VerdictOwned, ExportError> {
        self.verdict(order.request(sources), sources.iter().map(|source| source.losses())).await
    }

    /// The verdict on `request`, with what the source of each track loses itself.
    pub(crate) async fn verdict(
        &self,
        mut request: RequestOwned,
        losses: impl Iterator<Item = Vec<LossOwned>>,
    ) -> Result<VerdictOwned, ExportError> {
        if self.is_origin_kept_back {
            request.title.clear();
            request.facts.clear();
            request.tracks.iter_mut().for_each(|track| track.facts.clear());
        }
        let answered = self.module.check(self.cx, request.clone()).await;
        let mut verdict = answer::verdict(answered.map_err(|e| refused(e, &request))?, &request)?;
        let own = (0_u16..)
            .zip(losses)
            .flat_map(|(n, losses)| losses.into_iter().map(move |loss| of_track(loss, n)));
        verdict.losses.splice(0..0, own);
        Ok(verdict)
    }

    /// Writes `sources` as `order` says to the files `targets`, over those that are there only where
    /// [replacing](Self::replacing) names them. They are the ones [targets](crate::targets) made of a verdict and the person
    /// agreed to; the module can write no other.
    ///
    /// The files are written beside their targets and renamed over them at the end. An export that fails or stops leaves no
    /// file of its own and keeps the old ones, or names what it could not put back. It leaves a share of the disk free, and
    /// stops where it would not. `pace` is told the progress at each step and stops the export with `Break`.
    /// Await it to its end: dropped before, it leaves the export open in the module.
    ///
    /// # Errors
    ///
    /// [ExportError::Stopped] when `pace` stopped it; else what failed.
    pub async fn export(
        &self,
        order: &Order,
        sources: &mut [Box<dyn Source + '_>],
        targets: &[PathBuf],
        pace: Pace<'_>,
    ) -> Result<Done, ExportError> {
        let (request, told) = (order.request(sources), Told::new(total(sources), pace));
        let carry = async |running: &Running, files: &mut Files<'_>, told: &Told<'_>| self.carry(running, sources, files, told).await;
        self.to_targets(request, targets, &told, carry).await
    }

    /// Writes `request` to the files `targets`, its data brought by `carry`.
    pub(crate) async fn to_targets(
        &self,
        request: RequestOwned,
        targets: &[PathBuf],
        told: &Told<'_>,
        carry: impl AsyncFnOnce(&Running, &mut Files<'_>, &Told<'_>) -> Result<Done, ExportError>,
    ) -> Result<Done, ExportError> {
        refuse_others(targets, self.replace)?;
        let running = self.begin(request, told).await?;
        let written = match targets.iter().map(|target| self.part(target)).collect::<Result<Vec<_>, _>>() {
            Ok(parts) => {
                let outputs = parts.iter().map(|part| -> Box<dyn Output + '_> { Box::new(part.file()) });
                // the targets are in one folder, so on one disk
                let mut files = Files::new(outputs, targets.first().map(|target| Disk::of(target)));
                let done = carry(&running, &mut files, told).await;
                drop(files);
                done.map(|done| (parts, done))
            }
            Err(e) => Err(e),
        };
        let (parts, done) = self.ended(&running, written).await?;
        told.go_on()?;
        keep(&parts, targets, self.replace)?;
        Ok(done)
    }

    /// Writes `sources` as `order` says to `outputs`, one for each file of the verdict, such as buffers for a clipboard; else
    /// as [export](Self::export).
    ///
    /// # Errors
    ///
    /// As [export](Self::export).
    pub async fn export_to(
        &self,
        order: &Order,
        sources: &mut [Box<dyn Source + '_>],
        outputs: Vec<Box<dyn Output + '_>>,
        pace: Pace<'_>,
    ) -> Result<Done, ExportError> {
        let (request, told) = (order.request(sources), Told::new(total(sources), pace));
        let carry = async |running: &Running, files: &mut Files<'_>, told: &Told<'_>| self.carry(running, sources, files, told).await;
        self.to_outputs(request, outputs, &told, carry).await
    }

    /// Writes `request` to `outputs`, its data brought by `carry`.
    pub(crate) async fn to_outputs(
        &self,
        request: RequestOwned,
        outputs: Vec<Box<dyn Output + '_>>,
        told: &Told<'_>,
        carry: impl AsyncFnOnce(&Running, &mut Files<'_>, &Told<'_>) -> Result<Done, ExportError>,
    ) -> Result<Done, ExportError> {
        let running = self.begin(request, told).await?;
        let written = carry(&running, &mut Files::new(outputs.into_iter(), None), told).await;
        self.ended(&running, written).await
    }

    /// A new file beside `target`, with the mark the files get.
    fn part(&self, target: &Path) -> Result<Part, ExportError> {
        let part = Part::create(target)?;
        if self.is_from_outside {
            mark_outside(part.path());
        }
        Ok(part)
    }

    async fn begin(&self, request: RequestOwned, told: &Told<'_>) -> Result<Running, ExportError> {
        told.go_on()?;
        match self.module.begin(self.cx, request.clone()).await {
            Ok(job) => Ok(Running { job, request }),
            Err(e) => Err(refused(e, &request)),
        }
    }

    /// Carries every block of `sources` to the module and its bytes to `files`.
    async fn carry(
        &self,
        running: &Running,
        sources: &mut [Box<dyn Source + '_>],
        files: &mut Files<'_>,
        told: &Told<'_>,
    ) -> Result<Done, ExportError> {
        for (n, source) in (0_u16..).zip(sources) {
            loop {
                told.go_on()?;
                let Some(data) = source.next().map_err(ExportError::Source)? else {
                    break;
                };
                let shape = &source.track().shape;
                // the parts of a block that is too large, the next one last
                let mut waiting = vec![data];
                while let Some(mut data) = waiting.pop() {
                    let rows = held(shape, &data);
                    if data.size() > BLOCK_BYTES_MAX && rows > 1 {
                        waiting.push(split_off(shape, &mut data, rows / 2));
                        waiting.push(data);
                        continue;
                    }
                    let (gap, rest) = split_gap(shape, data);
                    data = gap;
                    waiting.extend(rest);
                    let rows = held(shape, &data);
                    let missing = if let DataOwned::Samples { missing, .. } = &data {
                        *missing
                    } else {
                        0
                    };
                    let rows = missing.saturating_add(rows as u64);
                    files.grant(rows.saturating_mul(shape.parts().max(1) as u64), data.size() as u64);
                    self.block(running, BlockOwned { track: n, data }, files, told).await?;
                    told.add(rows);
                }
            }
        }
        let losses = self.end(running, files, told).await?;
        Ok(Done {
            rows: told.rows.get(),
            losses: answer::losses(losses, &running.request)?,
        })
    }

    /// Gives `block` to the module and takes all bytes it makes of it.
    async fn block(&self, running: &Running, block: BlockOwned, files: &mut Files<'_>, told: &Told<'_>) -> Result<(), ExportError> {
        let mut step = self.module.write(self.cx, running.job, block).await;
        loop {
            let StepOwned { pieces, next } = running.step(step)?;
            files.write(pieces)?;
            match next {
                NextOwned::Block => return Ok(()),
                NextOwned::Take { .. } => told.go_on()?,
                _ => return Err(ExportError::Answer("it ends before its last block".into())),
            }
            step = self.module.take(self.cx, running.job).await;
        }
    }

    /// Takes the end of the files; the losses it names.
    async fn end(&self, running: &Running, files: &mut Files<'_>, told: &Told<'_>) -> Result<Vec<LossOwned>, ExportError> {
        let mut step = self.module.finish(self.cx, running.job).await;
        loop {
            let StepOwned { pieces, next } = running.step(step)?;
            files.write(pieces)?;
            match next {
                NextOwned::Done { losses } => {
                    files.flush()?;
                    return Ok(losses);
                }
                NextOwned::Take { done_permille } => told.end(done_permille)?,
                _ => return Err(ExportError::Answer("it asks for a block after the last one".into())),
            }
            step = self.module.take(self.cx, running.job).await;
        }
    }

    /// `result`; after an error the module drops the job.
    async fn ended<T>(&self, running: &Running, result: Result<T, ExportError>) -> Result<T, ExportError> {
        if result.is_err() {
            // the export already ends with the error that matters, and a job that is gone is no error
            drop(self.module.cancel(self.cx, running.job).await);
        }
        result
    }
}

/// An export the module has begun.
pub(crate) struct Running {
    pub(crate) job: JobId,
    pub(crate) request: RequestOwned,
}

impl Running {
    /// `step`, not larger than the contract allows.
    pub(crate) fn step(&self, step: Result<StepOwned, CallError<ExportErrorOwned>>) -> Result<StepOwned, ExportError> {
        let step = step.map_err(|e| refused(e, &self.request))?;
        if step.size() > STEP_BYTES_MAX {
            return Err(ExportError::Answer(format!("it gives {} bytes at once, more than {STEP_BYTES_MAX}", step.size())));
        }
        Ok(step)
    }
}

/// An error of a call, with texts that can be shown.
fn refused(error: CallError<ExportErrorOwned>, request: &RequestOwned) -> ExportError {
    match error.into_api() {
        Ok(error) => ExportError::Module(answer::error(error, request)),
        Err(error) => ExportError::Call(error),
    }
}

/// `loss` of the only track of a source as one of track `n`.
fn of_track(loss: LossOwned, n: u16) -> LossOwned {
    let place = match loss.place {
        Place::Part { part, .. } => Place::Part { track: n, part },
        _ => Place::Track(n),
    };
    LossOwned { place, ..loss }
}

/// Rows of all `sources`, where each knows.
fn total(sources: &[Box<dyn Source + '_>]) -> Option<u64> {
    sources.iter().try_fold(0_u64, |sum, source| sum.checked_add(source.track().shape.length()?))
}

/// The files being written.
pub(crate) struct Files<'a> {
    files: Vec<OutFile<'a>>,
    /// The bytes the module may still write. A faulty one that never ends would fill the disk.
    room: u64,
    /// The disk they are on; `None` for outputs that are none of the host's files.
    disk: Option<Disk<'a>>,
}

struct OutFile<'a> {
    out: Box<dyn Output + 'a>,
    /// Where the next byte goes without a seek.
    at: u64,
    len: u64,
}

impl<'a> Files<'a> {
    fn new(outputs: impl Iterator<Item = Box<dyn Output + 'a>>, disk: Option<Disk<'a>>) -> Self {
        Self {
            files: outputs.map(|out| OutFile { out, at: 0, len: 0 }).collect(),
            room: ROOM_BYTES,
            disk,
        }
    }

    /// Makes room for what `values` in a block of `bytes` can become.
    pub(crate) fn grant(&mut self, values: u64, bytes: u64) {
        let more = values.saturating_mul(ROOM_VALUE_BYTES).saturating_add(bytes.saturating_mul(ROOM_BYTE_BYTES));
        self.room = self.room.saturating_add(more);
    }

    pub(crate) fn write(&mut self, pieces: Vec<eventfull_export_api::PieceOwned>) -> Result<(), ExportError> {
        for piece in pieces {
            let Some(file) = self.files.get_mut(usize::from(piece.file)) else {
                return Err(ExportError::Answer(format!("it writes to file {}, which it did not name", piece.file)));
            };
            if piece.at > file.len {
                return Err(ExportError::Answer(format!("it leaves a hole in file {}", piece.file)));
            }
            let room = self.room.checked_sub(piece.bytes.len() as u64);
            self.room = room.ok_or_else(|| ExportError::Answer("it writes far more than its rows can need".into()))?;
            if let Some(disk) = &mut self.disk {
                disk.take(piece.bytes.len() as u64)?;
            }
            if piece.at != file.at {
                file.out.seek(SeekFrom::Start(piece.at))?;
            }
            file.out.write_all(&piece.bytes)?;
            file.at = piece.at.saturating_add(piece.bytes.len() as u64);
            file.len = file.len.max(file.at);
        }
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> Result<(), ExportError> {
        self.files.iter_mut().try_for_each(|file| Ok(file.out.flush()?))
    }
}

/// The progress of an export.
pub(crate) struct Told<'a> {
    rows: Cell<u64>,
    total: Option<u64>,
    end_permille: Cell<Option<u16>>,
    pace: Pace<'a>,
}

impl<'a> Told<'a> {
    pub(crate) const fn new(total: Option<u64>, pace: Pace<'a>) -> Self {
        Self { rows: Cell::new(0), total, end_permille: Cell::new(None), pace }
    }

    /// Sets the rows done, where they are counted elsewhere.
    pub(crate) fn set(&self, rows: u64) {
        self.rows.set(rows);
    }

    fn add(&self, rows: u64) {
        self.rows.set(self.rows.get().saturating_add(rows));
    }

    /// Tells how much of the end is done, as [go_on](Self::go_on) does.
    fn end(&self, done_permille: Option<u16>) -> Result<(), ExportError> {
        self.end_permille.set(done_permille.map(|done| done.min(1000)));
        self.go_on()
    }

    /// Tells the progress; an error once the export is to stop.
    pub(crate) fn go_on(&self) -> Result<(), ExportError> {
        let now = Progress {
            rows: self.rows.get(),
            total: self.total,
            end_permille: self.end_permille.get(),
        };
        if (self.pace)(now).is_break() {
            Err(ExportError::Stopped)
        } else {
            Ok(())
        }
    }
}
