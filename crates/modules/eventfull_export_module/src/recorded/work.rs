//! An export over recorded blocks, which goes on inside the calls that take its bytes.

use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;

use eventfull_export_api::{GIVE_BYTES, GIVES_MAX, LossOwned, NextOwned, RequestOwned, ShapeOwned, StepOwned};
use eventfull_feed_api::WANTED_MAX;

use super::{BlockFormat, BlockJob, BlockWriting, Desk, Items};
use crate::module::showable;
use crate::{Files, Result, bad_block};

/// An export being written by a [BlockFormat].
pub(crate) struct BlockWork {
    writing: BlockWriting,
    files: Files,
    desk: Desk,
    /// The losses, once the format is done.
    done: Option<Vec<LossOwned>>,
    /// The call answered next.
    next: u32,
    /// The calls that came before their turn.
    early: BTreeMap<u32, Waker>,
    /// The signals picked of the bank of each input, where an attach can name them; empty for an export without banks.
    wanted: Vec<Option<Vec<u32>>>,
}

impl BlockWork {
    pub(crate) fn new(format: &dyn BlockFormat, request: RequestOwned, files: usize) -> Self {
        let (files, desk) = (Files::new(files, GIVE_BYTES), Desk::default());
        let wanted = wanted_of(&request);
        let writing = format.write(BlockJob::new(request, files.clone(), desk.clone()));
        Self {
            writing,
            files,
            desk,
            done: None,
            next: 0,
            early: BTreeMap::new(),
            wanted,
        }
    }

    /// The signals that input `input` takes of its bank; none where it takes all.
    pub(crate) fn wanted(&self, input: u32) -> Option<Vec<u32>> {
        self.wanted.get(usize::try_from(input).ok()?)?.clone()
    }

    /// Takes in the reader of input `input`.
    pub(crate) fn feed(&self, input: u32, items: Items) -> Result<()> {
        self.desk.put(input, items)
    }

    /// The answer to call `nth`, once there are enough bytes for it, or once its `patience` is over.
    pub(crate) fn poll_give(
        &mut self,
        cx: &mut Context<'_>,
        nth: u32,
        patience: impl FnOnce(&mut Context<'_>) -> Poll<()>,
    ) -> Poll<Result<StepOwned>> {
        match nth.checked_sub(self.next) {
            Some(0) => {}
            Some(ahead) if ahead < GIVES_MAX => {
                self.early.insert(nth, cx.waker().clone());
                return Poll::Pending;
            }
            _ => return Poll::Ready(Err(bad_block(format!("Call {nth} for the bytes where {} is next.", self.next)))),
        }
        if self.done.is_none() && self.files.waiting() < GIVE_BYTES {
            match self.writing.as_mut().poll(cx) {
                Poll::Ready(Ok(mut losses)) => {
                    showable(&mut losses);
                    self.done = Some(losses);
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {}
            }
        }
        if self.done.is_none() && self.files.waiting() < GIVE_BYTES && patience(cx).is_pending() {
            return Poll::Pending;
        }
        let pieces = self.files.take();
        let next = match &mut self.done {
            Some(losses) if !self.files.is_waiting() => NextOwned::Done { losses: core::mem::take(losses) },
            _ => NextOwned::Take { done_permille: None },
        };
        self.next = self.next.wrapping_add(1);
        self.wake(self.next);
        Poll::Ready(Ok(StepOwned { pieces, next }))
    }

    fn wake(&mut self, nth: u32) {
        if let Some(waker) = self.early.remove(&nth) {
            waker.wake();
        }
    }
}

/// The signals picked for each input of `request`, in the order of the inputs.
fn wanted_of(request: &RequestOwned) -> Vec<Option<Vec<u32>>> {
    let mut wanted = Vec::new();
    for track in &request.tracks {
        match &track.shape {
            ShapeOwned::SampleBlocks { recorded, .. } => wanted.extend(recorded.inputs.iter().map(|_| None)),
            ShapeOwned::SignalBlocks { picked, inputs, .. } => {
                let named = (!picked.is_empty() && picked.len() <= WANTED_MAX).then(|| picked.clone());
                wanted.extend(inputs.iter().map(|_| named.clone()));
            }
            _ => {}
        }
    }
    wanted
}

/// The calls that still wait learn that the export is gone.
impl Drop for BlockWork {
    fn drop(&mut self) {
        for waker in core::mem::take(&mut self.early).into_values() {
            waker.wake();
        }
    }
}
