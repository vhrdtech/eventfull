//! Blocks into the module and bytes out of it, side by side.

use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::collections::VecDeque;

use eventfull_export_api::{ExportErrorOwned, GIVES_MAX, JobId, NextOwned, ShapeOwned, StepOwned};
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use super::counted::Moved;
use super::{BlockExporter, BlockModule, BlockSource, Feeding, inputs};
use crate::job::{Files, Running, Told};
use crate::{Done, ExportError, answer};

type Given = Result<StepOwned, CallError<ExportErrorOwned>>;

/// A call of `give` on its way, or its answer.
enum Giving<'a> {
    Asked(Pin<Box<dyn Future<Output = Given> + 'a>>),
    Given(Given),
}

type FeedWork<'a> = Pin<Box<dyn Future<Output = Result<(), ExportError>> + 'a>>;

/// Carries the inputs of `sources` to the module and its bytes to `files`.
pub(super) async fn carry(
    exporter: &BlockExporter<'_>,
    running: &Running,
    sources: &mut [Box<dyn BlockSource + '_>],
    files: &mut Files<'_>,
    told: &Told<'_>,
) -> Result<Done, ExportError> {
    let (module, cx) = (exporter.module, exporter.exporter.cx);
    let shapes: Vec<ShapeOwned> = sources.iter().map(|source| source.track().shape.clone()).collect();
    let all_inputs = sources.iter().map(|source| inputs(source.track()).len()).sum::<usize>();
    // the numbers of a frame, of the widest track
    let lanes = shapes.iter().map(lanes).max().unwrap_or(1);
    let missing = shapes.iter().map(missing).fold(0, u64::saturating_add);
    // a format may write a number for each that is missing
    files.grant(missing.saturating_mul(lanes), 0);

    let moved = Moved::default();
    let mut work = Work {
        feed: Some(Box::pin(feed(module, cx, running.job, sources, moved.clone()))),
        broken: None,
        giving: VecDeque::new(),
    };
    let (mut nth, mut taken, mut moved_at) = (0_u32, 0, module.now());
    loop {
        told.go_on()?;
        while work.giving.len() < GIVES_MAX as usize {
            work.giving.push_back(Giving::Asked(Box::pin(module.calls().give(cx, running.job, nth))));
            nth = nth.wrapping_add(1);
        }
        let given = poll_fn(|cx| work.poll(cx)).await?;
        let StepOwned { pieces, next } = match running.step(given) {
            Ok(step) => step,
            // an error of the source reaches the module first, which then tells it less well
            Err(e) => return Err(poll_fn(|cx| Poll::Ready(work.source_error(cx))).await.unwrap_or(e)),
        };
        let now = moved.taken();
        files.grant((now - taken).saturating_mul(lanes), 0);
        let is_moving = now > taken || pieces.iter().any(|piece| !piece.bytes.is_empty()) || moved.waits();
        let time = module.now();
        if is_moving {
            moved_at = time;
        }
        taken = now;
        files.write(pieces)?;
        told.set(taken.saturating_add(if moved.ended() == all_inputs { missing } else { 0 }));
        match next {
            NextOwned::Done { losses } if moved.ended() == all_inputs => {
                files.flush()?;
                return Ok(Done {
                    rows: taken.saturating_add(missing),
                    losses: answer::losses(losses, &running.request)?,
                });
            }
            NextOwned::Done { .. } => {
                // the feed may have failed too, as it finds no export any more
                return Err(ExportError::Answer("it ends before its last block".into()));
            }
            NextOwned::Take { .. } => {}
            _ => return Err(ExportError::Answer("it asks for blocks of columns".into())),
        }
        if !is_moving && let Some(broken) = work.broken.take() {
            return Err(broken);
        }
        let idle = time.zip(moved_at).map(|(time, moved_at)| time.saturating_sub(moved_at));
        if idle.is_some_and(|idle| idle >= exporter.idle_max) {
            return Err(ExportError::Answer("it stopped to take blocks and to give bytes".into()));
        }
    }
}

/// Brings every input to the module, one after the other.
async fn feed(
    module: &dyn BlockModule,
    cx: &CallContext,
    job: JobId,
    sources: &mut [Box<dyn BlockSource + '_>],
    moved: Moved,
) -> Result<(), ExportError> {
    let mut input = 0;
    for source in sources {
        let wanted = inputs(source.track()).to_vec();
        for (at, wanted) in wanted.into_iter().enumerate() {
            moved.begin();
            let feeding = Feeding {
                job,
                input,
                source: source.as_mut(),
                at,
                wanted,
                moved: moved.clone(),
            };
            module.feed(cx, feeding).await?;
            input += 1;
        }
    }
    Ok(())
}

/// What goes on at once.
struct Work<'a> {
    /// None once all of it is over.
    feed: Option<FeedWork<'a>>,
    /// Why the feed ended early. The module may tell better, so its answer is waited for.
    broken: Option<ExportError>,
    /// The calls under way, the next one first.
    giving: VecDeque<Giving<'a>>,
}

impl Work<'_> {
    /// The next answer, in the order of the calls; an error where the source failed.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<Given, ExportError>> {
        if let Some(e) = self.source_error(cx) {
            return Poll::Ready(Err(e));
        }
        for giving in &mut self.giving {
            if let Giving::Asked(call) = giving
                && let Poll::Ready(given) = call.as_mut().poll(cx)
            {
                *giving = Giving::Given(given);
            }
        }
        match self.giving.pop_front() {
            Some(Giving::Given(given)) => Poll::Ready(Ok(given)),
            Some(asked) => {
                self.giving.push_front(asked);
                Poll::Pending
            }
            None => Poll::Pending,
        }
    }

    /// Lets the feed go on, and gives its error where the source failed.
    fn source_error(&mut self, cx: &mut Context<'_>) -> Option<ExportError> {
        let feed = self.feed.as_mut()?;
        let Poll::Ready(ended) = feed.as_mut().poll(cx) else { return None };
        self.feed = None;
        match ended {
            Ok(()) => None,
            Err(e @ ExportError::Source(_)) => Some(e),
            Err(e) => {
                self.broken = Some(e);
                None
            }
        }
    }
}

/// The numbers written of each frame.
fn lanes(shape: &ShapeOwned) -> u64 {
    match shape {
        ShapeOwned::SampleBlocks { channels, recorded, .. } => channels.len().saturating_mul(recorded.parts.count().unwrap_or(1)) as u64,
        _ => 1,
    }
}

/// The frames that are known to be missing.
fn missing(shape: &ShapeOwned) -> u64 {
    match shape {
        ShapeOwned::SampleBlocks { missing, .. } => missing.unwrap_or(0),
        _ => 0,
    }
}
