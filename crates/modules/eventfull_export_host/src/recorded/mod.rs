//! Exports whose samples go to the module as recorded blocks (MOD-24).

mod carry;
mod counted;

use core::pin::Pin;
use core::task::{Context, Poll};
use std::path::PathBuf;
use std::time::Duration;

use eventfull_export_api::{ExportModuleDyn, JobId, LossOwned, RecordedInput, ShapeOwned, TrackOwned, VerdictOwned};
use eventfull_export_module::{Items, Module};
use eventfull_feed::{Begin, Source as FeedSource, Supply};
use eventfull_feed_api::{Input, Next};
use wire_weaver::CallContext;

use crate::job::{Files, Running, Told};
use crate::{Done, ExportError, Exporter, Order, Output, Pace, SourceError};

use carry::carry;
use counted::{CountedBlocks, CountedItems, Moved};

/// A recorded track read input by input. An input is a part of a run, as the track's
/// [`Recorded`](eventfull_export_api::Recorded) names it.
///
/// A module that is a program of its own gets the [blocks](Self::blocks) of the store as they are; one in the same program
/// reads the [items](Self::items).
pub trait BlockSource {
    /// What the track is: of the shape [`SampleBlocks`](eventfull_export_api::Shape::SampleBlocks) or
    /// [`SignalBlocks`](eventfull_export_api::Shape::SignalBlocks). It does not change while it is read. The input of a bank
    /// ends: that of a run closed, aborted or cut is taken whole with an end item of `u64::MAX`, that of a run still written names the change
    /// it ends before.
    fn track(&self) -> &TrackOwned;

    /// What the source itself does not keep exactly, such as a scale it had to round. Their places name track 0.
    fn losses(&self) -> Vec<LossOwned> {
        Vec::new()
    }

    /// Input `input` of the track as blocks, from its first item on. What comes after its last one is left out here.
    ///
    /// # Errors
    ///
    /// Whatever stops the source from reading.
    fn blocks(&mut self, input: usize) -> Result<Recording, SourceError>;

    /// The same as items.
    ///
    /// # Errors
    ///
    /// Whatever stops the source from reading.
    fn items(&mut self, input: usize) -> Result<Items, SourceError>;
}

/// An input as a feed sends it.
pub struct Recording {
    /// What the feed attaches: its number, its run and its first item.
    pub input: Input,
    /// Its blocks.
    pub source: Blocks,
}

/// The blocks of any [Source](eventfull_feed::Source), such as those of a store.
pub struct Blocks(Box<dyn FeedSource<Error = SourceError> + Send>);

impl Blocks {
    /// The blocks of `source`.
    pub fn new<S>(source: S) -> Self
    where
        S: FeedSource<Error: core::error::Error + Send + Sync> + Send + 'static,
    {
        Self(Box::new(counted::Boxed(source)))
    }
}

impl FeedSource for Blocks {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.0.begin(begin)
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        self.0.poll_next(cx, now)
    }

    fn wake_at(&self) -> Option<Duration> {
        self.0.wake_at()
    }

    fn taken(&mut self, next: Next) {
        self.0.taken(next);
    }
}

/// A module that takes recorded blocks: one in the app, or a program of its own.
pub trait BlockModule {
    /// Its calls.
    fn calls(&self) -> &dyn ExportModuleDyn;

    /// The time since some moment that stays the same, to notice a program that stands still. None for a module in the app,
    /// which is trusted as the app is.
    fn now(&self) -> Option<Duration> {
        None
    }

    /// Brings one input to the module. It ends once the module has taken all of it.
    fn feed<'a>(&'a self, cx: &'a CallContext, feeding: Feeding<'a>) -> Pin<Box<dyn Future<Output = Result<(), ExportError>> + 'a>>;
}

/// One input on its way to a module.
pub struct Feeding<'a> {
    /// The export.
    pub job: JobId,
    /// The input, counted over all tracks of the export.
    pub input: u32,
    source: &'a mut dyn BlockSource,
    /// The input, counted in its track.
    at: usize,
    wanted: RecordedInput,
    moved: Moved,
}

impl Feeding<'_> {
    /// The input as blocks, up to the first block that holds its last item.
    ///
    /// # Errors
    ///
    /// The source does not read.
    pub fn blocks(self) -> Result<Recording, ExportError> {
        let Recording { input, source } = self.source.blocks(self.at).map_err(ExportError::Source)?;
        let source = Blocks(Box::new(CountedBlocks::new(source, input.track, self.wanted, self.moved)));
        Ok(Recording { input, source })
    }

    /// The input as items, and what waits until the module has read them.
    ///
    /// # Errors
    ///
    /// The source does not read.
    pub fn items(self) -> Result<(Items, FeedingItems), ExportError> {
        let items = self.source.items(self.at).map_err(ExportError::Source)?;
        let (items, end) = CountedItems::new(items, self.wanted, self.moved);
        Ok((Box::new(items), end))
    }
}

pub use counted::FeedingItems;

impl BlockModule for Module {
    fn calls(&self) -> &dyn ExportModuleDyn {
        self
    }

    fn feed<'a>(&'a self, _: &'a CallContext, feeding: Feeding<'a>) -> Pin<Box<dyn Future<Output = Result<(), ExportError>> + 'a>> {
        Box::pin(async move {
            let (job, input) = (feeding.job, feeding.input);
            let (items, end) = feeding.items()?;
            Self::feed(self, job, input, items).map_err(ExportError::Module)?;
            end.await.map_err(ExportError::Source)
        })
    }
}

/// Exports samples as recorded blocks through one module: [`Exporter::over_blocks`] makes it.
#[derive(Clone, Copy)]
pub struct BlockExporter<'a> {
    pub(crate) exporter: Exporter<'a>,
    pub(crate) module: &'a dyn BlockModule,
    /// How long nothing may move before the module counts as stuck.
    pub(crate) idle_max: Duration,
}

impl BlockExporter<'_> {
    /// The same, taking a program for stuck when for `idle_max` it neither takes a block that waits for it nor gives a byte.
    /// It is a minute otherwise.
    #[must_use]
    pub const fn with_idle_max(self, idle_max: Duration) -> Self {
        Self { idle_max, ..self }
    }

    /// As [`Exporter::check`].
    ///
    /// # Errors
    ///
    /// As [`Exporter::check`].
    pub async fn check(&self, order: &Order, sources: &[Box<dyn BlockSource + '_>]) -> Result<VerdictOwned, ExportError> {
        let request = order.request_of(sources.iter().map(|source| source.track()));
        self.exporter.verdict(request, sources.iter().map(|source| source.losses())).await
    }

    /// As [`Exporter::export`]. A program that neither takes a block nor gives a byte for a minute, though blocks wait for it,
    /// ends the export too.
    ///
    /// # Errors
    ///
    /// As [`Exporter::export`].
    pub async fn export(
        &self,
        order: &Order,
        sources: &mut [Box<dyn BlockSource + '_>],
        targets: &[PathBuf],
        pace: Pace<'_>,
    ) -> Result<Done, ExportError> {
        let request = order.request_of(sources.iter().map(|source| source.track()));
        let told = Told::new(total(sources), pace);
        let carry = async |running: &Running, files: &mut Files<'_>, told: &Told<'_>| carry(self, running, sources, files, told).await;
        self.exporter.write_targets(request, targets, &told, carry).await
    }

    /// As [`Exporter::export_to`].
    ///
    /// # Errors
    ///
    /// As [`Exporter::export_to`].
    pub async fn export_to(
        &self,
        order: &Order,
        sources: &mut [Box<dyn BlockSource + '_>],
        outputs: Vec<Box<dyn Output + '_>>,
        pace: Pace<'_>,
    ) -> Result<Done, ExportError> {
        let request = order.request_of(sources.iter().map(|source| source.track()));
        let told = Told::new(total(sources), pace);
        let carry = async |running: &Running, files: &mut Files<'_>, told: &Told<'_>| carry(self, running, sources, files, told).await;
        self.exporter.write_outputs(request, outputs, &told, carry).await
    }
}

/// Frames of all `sources`, where each knows.
fn total(sources: &[Box<dyn BlockSource + '_>]) -> Option<u64> {
    sources.iter().try_fold(0_u64, |sum, source| sum.checked_add(source.track().shape.length()?))
}

/// The inputs of a track; none for one of another shape.
fn inputs(track: &TrackOwned) -> &[RecordedInput] {
    match &track.shape {
        ShapeOwned::SampleBlocks { recorded, .. } => &recorded.inputs,
        ShapeOwned::SignalBlocks { inputs, .. } => inputs,
        _ => &[],
    }
}
