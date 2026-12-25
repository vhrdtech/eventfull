//! Formats served as the contract.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use eventfull_export_api::{
    BlockOwned, CONTRACT, ExportErrorOwned, ExportModule, FILES_MAX, FormatsOwned, JobId, LOSSES_MAX, LossKind, LossOwned, NextOwned,
    Place, RequestOwned, StepOwned, VERSION, VerdictOwned, sentence,
};
use eventfull_module_api::{
    GrantedOwned, Module as ModuleLevel, NeedsOwned, PermissionKindOwned, ReportOwned, ServedOwned, SettingsGroupOwned, ShapeOwned,
};
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ErrorKind, ItemStream};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::block::Blocks;
use crate::settings::{self, Group};
use crate::{End, Files, Format, Result, Writer, bad_block, failed, request};

/// The most exports one module writes at once.
pub const JOBS_MAX: u16 = 16;

/// The formats of a module, served as the contract.
///
/// An app calls it as it is. Every call answers at once, so the futures never wait.
pub struct Module {
    shape: ShapeOwned,
    /// Settings groups of its own.
    groups: Vec<core::result::Result<SettingsGroupOwned, shrink_wrap::Error>>,
    formats: Vec<Box<dyn Format>>,
    jobs: Mutex<Jobs>,
    /// What the host said the person granted, once.
    granted: OnceLock<GrantedOwned>,
}

/// The exports being written.
#[derive(Default)]
struct Jobs {
    /// The number of the next one.
    next: u32,
    running: BTreeMap<u32, Arc<Mutex<Job>>>,
}

/// An export being written.
struct Job {
    writer: Box<dyn Writer>,
    files: Files,
    blocks: Blocks,
    at: At,
}

/// Where an export is.
enum At {
    /// Blocks come, once the bytes of the last one are `taken`.
    Blocks { taken: bool },
    /// The end is being written.
    End { done_permille: Option<u16> },
    /// Only the last bytes wait.
    Done { losses: Vec<LossOwned> },
}

impl Module {
    /// A module without formats. `id` is unique, as a reverse domain: `tech.vhrd.mf4`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            shape: ShapeOwned {
                module: id.to_owned(),
                label: label.to_owned(),
                version: version.to_owned(),
                licence: licence.to_owned(),
                serves: Vec::new(),
                groups: Vec::new(),
                needs: NeedsOwned::default(),
            },
            groups: Vec::new(),
            formats: Vec::new(),
            jobs: Mutex::default(),
            granted: OnceLock::new(),
        }
    }

    /// The module with `format`. Its id must be unique in the module.
    pub fn format(mut self, format: impl Format) -> Self {
        self.formats.push(Box::new(format));
        self
    }

    /// The module with a settings group of its own. The shared groups its formats name are there without this.
    pub fn group<G: Group>(mut self) -> Self {
        self.groups.push(settings::describe::<G>());
        self
    }

    /// The module with what it needs from the PC.
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.shape.needs = needs;
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.granted.get().map_or(&[], |granted| &granted.permissions)
    }

    /// What its formats are.
    pub fn formats(&self) -> FormatsOwned {
        FormatsOwned {
            formats: self.formats.iter().map(|format| format.info()).collect(),
        }
    }

    /// What the module says about itself, its formats and their settings groups included.
    ///
    /// # Errors
    ///
    /// Formats or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        let formats = self.formats();
        let mut groups = self.groups.iter().cloned().collect::<core::result::Result<Vec<_>, _>>()?;
        for id in formats.formats.iter().flat_map(|format| &format.settings) {
            if !groups.iter().any(|group| group.id == *id)
                && let Some(group) = settings::shared(id)
            {
                groups.push(group?);
            }
        }
        let served = ServedOwned {
            contract: FullVersionOwned { crate_id: CONTRACT.id.to_owned(), version: contract_version() },
            wire: VERSION,
            about: formats.to_ww_bytes_owned()?,
        };
        Ok(ShapeOwned { serves: vec![served], groups, ..self.shape.clone() })
    }

    fn checked(&self, request: &RequestOwned) -> Result<(&dyn Format, VerdictOwned)> {
        let mut formats = self.formats.iter().map(Box::as_ref);
        let format = formats.find(|format| format.info().id == request.format).ok_or(ExportErrorOwned::NoFormat)?;
        request::check(&format.info(), request)?;
        let mut verdict = format.check(request)?;
        if verdict.files.is_empty() || verdict.files.len() > FILES_MAX {
            return Err(failed(format!("The format names {} files, not 1 to {FILES_MAX}.", verdict.files.len())));
        }
        showable(&mut verdict.losses);
        Ok((format, verdict))
    }

    fn start(&self, request: RequestOwned) -> Result<JobId> {
        let (format, verdict) = self.checked(&request)?;
        if self.jobs().running.len() >= usize::from(JOBS_MAX) {
            return Err(ExportErrorOwned::Busy { jobs_max: JOBS_MAX });
        }
        let blocks = Blocks::new(&request);
        let files = Files::new(verdict.files.len());
        let writer = format.begin(request, files.clone())?;
        let job = Job { writer, files, blocks, at: At::Blocks { taken: true } };
        let mut jobs = self.jobs();
        let mut id = jobs.next;
        while jobs.running.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        jobs.next = id.wrapping_add(1);
        jobs.running.insert(id, Arc::new(Mutex::new(job)));
        Ok(JobId(id))
    }

    /// Lets `job` go on by `act`. An error or its end takes it off the list.
    fn step(&self, job: JobId, act: impl FnOnce(&mut Job) -> Result<StepOwned>) -> Result<StepOwned> {
        let running = self.jobs().running.get(&job.0).cloned().ok_or(ExportErrorOwned::NoJob)?;
        let step = act(&mut running.lock().unwrap_or_else(PoisonError::into_inner));
        if !matches!(step, Ok(StepOwned { next: NextOwned::Block | NextOwned::Take { .. }, .. })) {
            self.jobs().running.remove(&job.0);
        }
        step
    }

    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        // no code of a format runs under this lock, so a panic of one leaves the list whole
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The version of the contract's crate, which is that of this one: they are released together. It is only shown.
fn contract_version() -> VersionOwned {
    let part = |text: &str| text.parse().unwrap_or_default();
    VersionOwned::new(
        part(env!("CARGO_PKG_VERSION_MAJOR")),
        part(env!("CARGO_PKG_VERSION_MINOR")),
        part(env!("CARGO_PKG_VERSION_PATCH")),
    )
}

impl Job {
    fn write(&mut self, block: BlockOwned) -> Result<StepOwned> {
        if !matches!(self.at, At::Blocks { taken: true }) {
            return Err(bad_block("A block before the bytes of the last one were taken."));
        }
        self.blocks.check(&block)?;
        self.writer.block(block)?;
        Ok(self.give())
    }

    fn finish(&mut self) -> Result<StepOwned> {
        if !matches!(self.at, At::Blocks { taken: true }) {
            return Err(bad_block("The end before the bytes of the last block were taken."));
        }
        self.blocks.end()?;
        self.end()
    }

    fn take(&mut self) -> Result<StepOwned> {
        match self.at {
            At::End { .. } if !self.files.is_waiting() => self.end(),
            _ => Ok(self.give()),
        }
    }

    /// Lets the writer write the next part of the end.
    fn end(&mut self) -> Result<StepOwned> {
        self.at = match self.writer.end()? {
            End::More { done_permille } => At::End { done_permille },
            End::Done { mut losses } => {
                showable(&mut losses);
                At::Done { losses }
            }
        };
        Ok(self.give())
    }

    /// The next bytes, and what follows them.
    fn give(&mut self) -> StepOwned {
        let pieces = self.files.take();
        let waiting = self.files.is_waiting();
        let next = match &mut self.at {
            At::Blocks { taken } => {
                *taken = !waiting;
                if waiting {
                    NextOwned::Take { done_permille: None }
                } else {
                    NextOwned::Block
                }
            }
            At::End { done_permille } => NextOwned::Take { done_permille: *done_permille },
            At::Done { .. } if waiting => NextOwned::Take { done_permille: None },
            At::Done { losses } => NextOwned::Done { losses: core::mem::take(losses) },
        };
        StepOwned { pieces, next }
    }
}

/// Cuts `losses` to what an answer holds, and says so. Names in their texts come from outside, so the texts are made to show.
fn showable(losses: &mut Vec<LossOwned>) {
    if losses.len() > LOSSES_MAX {
        let more = losses.len() - LOSSES_MAX + 1;
        losses.truncate(LOSSES_MAX - 1);
        losses.push(LossOwned {
            place: Place::Export,
            kind: LossKind::NotHeld,
            text: format!("{more} more losses are not listed."),
        });
    }
    for loss in losses {
        loss.text = sentence(&loss.text);
    }
}

type Answer<T> = core::result::Result<T, CallError<ExportErrorOwned>>;

/// The answer of a call that `error` ended.
fn answered(error: ExportErrorOwned) -> CallError<ExportErrorOwned> {
    CallError::Api(error.with_sentences())
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ExportModule for Module {
    type Module<'a> = &'a Self;

    fn module(&self) -> &Self {
        self
    }

    async fn check(&self, _: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        self.checked(&request).map(|(_, verdict)| verdict).map_err(answered)
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.start(request).map_err(answered)
    }

    async fn write(&self, _: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.step(job, |job| job.write(block)).map_err(answered)
    }

    async fn finish(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.step(job, Job::finish).map_err(answered)
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.step(job, Job::take).map_err(answered)
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        self.jobs().running.remove(&job.0);
        Ok(())
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ModuleLevel for Module {
    async fn shape(&self, _: &CallContext) -> core::result::Result<ShapeOwned, Error> {
        self.shape()
            .map_err(|e| Error::new(ErrorKind::Internal, format!("the shape cannot be written: {e:?}")))
    }

    async fn granted(&self, _: &CallContext, granted: GrantedOwned) -> core::result::Result<(), Error> {
        self.granted.set(granted).map_err(|_twice| Error::denied("the permissions were told before"))
    }

    /// No report: an export is many short calls, each with its own answer on how far it is.
    async fn progress(&self, _: &CallContext) -> core::result::Result<ItemStream<ReportOwned>, Error> {
        Ok(Box::pin(futures_lite::stream::pending()))
    }

    async fn settled(&self, _: &CallContext) -> core::result::Result<(), Error> {
        Ok(())
    }
}
