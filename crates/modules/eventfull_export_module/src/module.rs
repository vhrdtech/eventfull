//! Formats served as the contract.

use core::future::{pending, poll_fn};
use core::pin::pin;
use core::task::Poll;

use eventfull_export_api::{
    BlockOwned, CONTRACT, ExportErrorOwned, ExportModule, FILES_MAX, FormatInfoOwned, FormatsOwned, JobId, LOSSES_MAX, LossKind, LossOwned,
    NextOwned, Place, RequestOwned, STEP_BYTES_MAX, ShapeKind, StepOwned, TrackOwned, VerdictOwned, sentence,
};
use eventfull_module_api::{EntryOwned, NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Describes, JOBS_MAX, Jobs, Level};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

use crate::block::Blocks;
use crate::recorded::{BlockFormat, BlockWork, Items, NoFeed};
use crate::settings::{self, Group};
use crate::{End, Files, Format, Result, Writer, bad_block, failed, request};

/// The formats of a module, served as the contract.
///
/// An app calls it as it is. Every call answers at once, so the futures never wait, but for `give`: it waits for the recording.
pub struct Module {
    about: About,
    formats: Vec<Box<dyn Format>>,
    block_formats: Vec<Box<dyn BlockFormat>>,
    jobs: Jobs<Running>,
}

/// A format of either kind.
#[derive(Clone, Copy)]
enum Any<'a> {
    Columns(&'a dyn Format),
    Blocks(&'a dyn BlockFormat),
}

impl Any<'_> {
    fn info(&self) -> FormatInfoOwned {
        match self {
            Self::Columns(format) => format.info(),
            Self::Blocks(format) => format.info(),
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        match self {
            Self::Columns(format) => format.check(request),
            Self::Blocks(format) => format.check(request),
        }
    }
}

/// An export of either kind.
enum Running {
    Columns(Job),
    Blocks(BlockWork),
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
            about: About::new(id, label, version, licence),
            formats: Vec::new(),
            block_formats: Vec::new(),
            jobs: Jobs::default(),
        }
    }

    /// The module with `format`. Its id must be unique in the module.
    pub fn format(mut self, format: impl Format) -> Self {
        self.formats.push(Box::new(format));
        self
    }

    /// The module with `format`, which takes its samples as recorded blocks. Its id must be unique in the module.
    pub fn block_format(mut self, format: impl BlockFormat) -> Self {
        self.block_formats.push(Box::new(format));
        self
    }

    /// The module with a settings group of its own. The shared groups its formats name are there without this.
    pub fn group<G: Group>(mut self) -> Self {
        self.about = self.about.group::<G>();
        self
    }

    /// The module with what it needs from the PC.
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.about = self.about.needs(needs);
        self
    }

    /// The module with `entry` in the menus of the app. Its id must be unique in the module.
    pub fn entry(mut self, entry: EntryOwned) -> Self {
        self.about = self.about.entry(entry);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.about.granted()
    }

    /// What its formats are.
    pub fn formats(&self) -> FormatsOwned {
        FormatsOwned {
            formats: self.every_format().map(|format| format.info()).collect(),
        }
    }

    /// What the module says about itself, its formats and their settings groups included.
    ///
    /// # Errors
    ///
    /// Formats or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        let formats = self.formats();
        let named = formats.formats.iter().flat_map(|format| &format.settings);
        self.about.shape(&CONTRACT, &formats, named, settings::shared)
    }

    fn every_format(&self) -> impl Iterator<Item = Any<'_>> {
        let columns = self.formats.iter().map(|format| Any::Columns(format.as_ref()));
        columns.chain(self.block_formats.iter().map(|format| Any::Blocks(format.as_ref())))
    }

    /// Gives `items` as input `input` to an export over recorded blocks, counted over all its tracks from 0: the next one, or
    /// an error that ends the export. A host in the same program brings each input so, straight from its store.
    ///
    /// # Errors
    ///
    /// There is no such export, or it is another input's turn.
    pub fn feed(&self, job: JobId, input: u32, items: Items) -> Result<()> {
        let fed = self.jobs.step(job.0, |running| {
            let fed = match running {
                Running::Blocks(work) => work.feed(input, items),
                Running::Columns(_) => Err(other_way()),
            };
            let goes_on = fed.is_ok();
            (fed, goes_on)
        });
        fed.unwrap_or(Err(ExportErrorOwned::NoJob))
    }

    /// The signals that input `input` of the export `job` takes of its bank, for [Attached::wanted] of a feed that brings
    /// it. None where it takes all: also where more are picked than one attach can name, and the format picks then.
    ///
    /// [Attached::wanted]: eventfull_feed_api::Attached
    pub fn wanted(&self, job: JobId, input: u32) -> Option<Vec<u32>> {
        let wanted = self.jobs.step(job.0, |running| {
            let wanted = match running {
                Running::Blocks(work) => work.wanted(input),
                Running::Columns(_) => None,
            };
            (wanted, true)
        });
        wanted.flatten()
    }

    /// The next bytes of an export over recorded blocks, as `give` of the contract, which waits for as long as they take.
    /// This one answers without them once `patience` is over; it is asked for its end only when it is this call's turn.
    ///
    /// # Errors
    ///
    /// Whatever ended the export.
    pub async fn give_within(&self, job: JobId, nth: u32, patience: impl Future<Output = ()>) -> Result<StepOwned> {
        let mut patience = pin!(patience);
        poll_fn(|cx| {
            let given = self.jobs.step(job.0, |running| {
                let given = match running {
                    Running::Blocks(work) => work.poll_give(cx, nth, |cx| patience.as_mut().poll(cx)),
                    Running::Columns(_) => Poll::Ready(Err(other_way())),
                };
                let goes_on = !matches!(given, Poll::Ready(Err(_) | Ok(StepOwned { next: NextOwned::Done { .. }, .. })));
                (given, goes_on)
            });
            given.unwrap_or(Poll::Ready(Err(ExportErrorOwned::NoJob)))
        })
        .await
    }

    fn checked(&self, request: &RequestOwned) -> Result<(Any<'_>, VerdictOwned)> {
        let format = self
            .every_format()
            .find(|format| format.info().id == request.format)
            .ok_or(ExportErrorOwned::NoFormat)?;
        request::check(&format.info(), request)?;
        let is_block = |track: &TrackOwned| matches!(track.shape.kind(), Some(ShapeKind::SampleBlocks | ShapeKind::SignalBlocks));
        if request.tracks.iter().any(|track| is_block(track) != matches!(format, Any::Blocks(_))) {
            return Err(failed("The format lists a kind of track that it was not made for."));
        }
        let mut verdict = format.check(request)?;
        if verdict.files.is_empty() || verdict.files.len() > FILES_MAX {
            return Err(failed(format!("The format names {} files, not 1 to {FILES_MAX}.", verdict.files.len())));
        }
        showable(&mut verdict.losses);
        Ok((format, verdict))
    }

    fn start(&self, request: RequestOwned) -> Result<JobId> {
        let (format, verdict) = self.checked(&request)?;
        let busy = ExportErrorOwned::Busy { jobs_max: JOBS_MAX };
        if self.jobs.is_full() {
            return Err(busy);
        }
        let files = verdict.files.len();
        let job = match format {
            Any::Columns(format) => {
                let (blocks, files) = (Blocks::new(&request), Files::new(files, STEP_BYTES_MAX));
                let writer = format.begin(request, files.clone())?;
                Running::Columns(Job { writer, files, blocks, at: At::Blocks { taken: true } })
            }
            Any::Blocks(format) => Running::Blocks(BlockWork::new(format, request, files)),
        };
        self.jobs.start(job).map(JobId).ok_or(busy)
    }

    /// Lets `job` go on by `act`. An error or its end takes it off the list.
    fn step(&self, job: JobId, act: impl FnOnce(&mut Job) -> Result<StepOwned>) -> Result<StepOwned> {
        let step = self.jobs.step(job.0, |running| {
            let step = match running {
                Running::Columns(job) => act(job),
                Running::Blocks(_) => Err(other_way()),
            };
            let goes_on = matches!(step, Ok(StepOwned { next: NextOwned::Block | NextOwned::Take { .. }, .. }));
            (step, goes_on)
        });
        step.unwrap_or(Err(ExportErrorOwned::NoJob))
    }
}

impl Describes for Module {
    fn about(&self) -> &About {
        &self.about
    }

    fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.shape()
    }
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

/// A call for the other kind of export.
fn other_way() -> ExportErrorOwned {
    bad_block("A call that is not for this export: recorded blocks come over the feed, and their files by `give`.")
}

/// Cuts `losses` to what an answer holds, and says so. Names in their texts come from outside, so the texts are made to show.
pub(crate) fn showable(losses: &mut Vec<LossOwned>) {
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

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; all but `give` answer at once")]
impl ExportModule for Module {
    type Module<'a> = Level<'a, Self>;
    type Feed<'a> = NoFeed;

    fn module(&self) -> Level<'_, Self> {
        Level(self)
    }

    fn feed(&self) -> NoFeed {
        NoFeed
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

    async fn give(&self, _: &CallContext, job: JobId, nth: u32) -> Answer<StepOwned> {
        self.give_within(job, nth, pending()).await.map_err(answered)
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        self.jobs.cancel(job.0);
        Ok(())
    }
}
