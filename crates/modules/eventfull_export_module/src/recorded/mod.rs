//! Formats that take samples as they were recorded, block by block.

mod frames;
mod no_feed;
mod values;
mod work;

use core::fmt;
use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_export_api::{FormatInfoOwned, LossOwned, RecordedInput, RequestOwned, ShapeOwned, VerdictOwned};
use eventfull_feed::{News, ReadItems, SampleValues};

use crate::{Files, OutFile, Result, failed};

use frames::Frames;
pub use no_feed::NoFeed;
pub(crate) use work::BlockWork;

/// The bytes of files that may wait for the host before the samples stop coming.
const ROOM: usize = 1 << 20;

/// A file format that takes its data as recorded blocks: one whose files hold about as many bytes as the recording.
///
/// It lists [`ShapeKind::SampleBlocks`](eventfull_export_api::ShapeKind::SampleBlocks) or
/// [`ShapeKind::SignalBlocks`](eventfull_export_api::ShapeKind::SignalBlocks) in its [info](Self::info) and takes no track
/// of another shape. Signals of a bank are read with [`BlockJob::next_input`], samples with [`BlockJob::samples`]. Any other format is a [Format](crate::Format).
pub trait BlockFormat: Send + Sync + 'static {
    /// What it is and which tracks it takes. The same answer each time.
    fn info(&self) -> FormatInfoOwned;

    /// What the files would not keep, and which files there are, as [`Format::check`](crate::Format::check).
    ///
    /// # Errors
    ///
    /// Why the format does not take this, or which setting it cannot use.
    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned>;

    /// Writes a request that [check](Self::check) has just taken, and ends with the losses that only the data could show.
    ///
    /// It waits for nothing but `job`: no timer, no thread, no file of its own. The samples come as fast as the host takes the
    /// bytes, so the format holds no more of them than it needs.
    ///
    /// # Errors
    ///
    /// Whatever stops it. The export has ended then.
    fn write(&self, job: BlockJob) -> BlockWriting;
}

/// An export being written, as one async function: `Box::pin(async move { .. })`.
pub type BlockWriting = Pin<Box<dyn Future<Output = Result<Vec<LossOwned>>> + Send>>;

/// Why recorded items cannot be read on.
pub type ReadFault = Box<dyn core::error::Error + Send + Sync>;

/// The items of one input, from a feed or from a store in the same program.
pub type Items = Box<dyn ReadItems<Error = ReadFault> + Send>;

/// `reader` as [Items].
pub fn items<R>(reader: R) -> Items
where
    R: ReadItems<Error: core::error::Error + Send + Sync> + Send + 'static,
{
    Box::new(Boxed(reader))
}

/// A reader whose error is boxed.
struct Boxed<R>(R);

impl<R: ReadItems<Error: core::error::Error + Send + Sync + 'static>> ReadItems for Boxed<R> {
    type Error = ReadFault;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<core::result::Result<Option<News>, ReadFault>> {
        self.0.poll_next(cx).map_err(Into::into)
    }
}

/// Samples of a track that follow each other without a gap.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    /// The track of the request.
    pub track: u16,
    /// The frames before these that were not recorded.
    pub missing: u64,
    /// The frame of the first of [values](Self::values), counted from the first of the track, those missing included.
    pub first_frame: u64,
    /// The numbers in the type the request names, frame by frame: of each channel written one number, or an I/Q pair. Empty
    /// only where the track ends with frames that were not recorded.
    pub values: SampleValues,
}

/// What a [BlockFormat] writes: its samples and its files.
#[derive(Debug)]
pub struct BlockJob {
    request: Arc<RequestOwned>,
    files: Files,
    desk: Desk,
    /// The inputs of all tracks that have not been read yet: the track and the input.
    inputs: VecDeque<(u16, RecordedInput)>,
    /// What [samples](Self::samples) reads now.
    reading: Option<Reading>,
}

/// A track being read by [`BlockJob::samples`].
#[derive(Debug)]
struct Reading {
    frames: Frames,
    items: Option<InputItems>,
}

impl BlockJob {
    pub(crate) fn new(request: RequestOwned, files: Files, desk: Desk) -> Self {
        let mut inputs = VecDeque::new();
        for (n, track) in (0_u16..).zip(&request.tracks) {
            let of = match &track.shape {
                ShapeOwned::SampleBlocks { recorded, .. } => &recorded.inputs,
                ShapeOwned::SignalBlocks { inputs, .. } => inputs,
                _ => continue,
            };
            inputs.extend(of.iter().map(|input| (n, *input)));
        }
        Self { request: Arc::new(request), files, desk, inputs, reading: None }
    }

    /// What is exported.
    pub fn request(&self) -> &RequestOwned {
        &self.request
    }

    /// File `n` of the verdict, to write from its start. Writing to a file the verdict did not name is an error.
    pub fn file(&self, n: u16) -> OutFile {
        self.files.file(n)
    }

    /// Waits while many bytes of the files wait for the host. A format that writes much for one piece of input calls it
    /// between the parts it writes, as at most [WAITING_MAX](crate::WAITING_MAX) bytes may wait.
    pub async fn room(&mut self) {
        let files = &self.files;
        // the host's next call takes some of them and polls again
        poll_fn(|_| if files.waiting() > ROOM { Poll::Pending } else { Poll::Ready(()) }).await;
    }

    /// The next samples, ready to write; none after the last track. Tracks come in the order of the request.
    ///
    /// Only the chosen channels and the chosen span come, runs one after the other, each stretch at its place on the grid of
    /// the track. Numbers are scaled where the request says so.
    ///
    /// # Errors
    ///
    /// The recording does not read, is not what the request said, or lacks frames that the request did not count as missing.
    pub async fn samples(&mut self) -> Result<Option<Stretch>> {
        loop {
            let Some(reading) = &mut self.reading else {
                let Some((track, _)) = self.inputs.front() else { return Ok(None) };
                let frames = Frames::new(&self.request, *track)?;
                self.reading = Some(Reading { frames, items: None });
                continue;
            };
            let track = reading.frames.track();
            let Some(items) = &mut reading.items else {
                if self.inputs.front().is_some_and(|(of, _)| *of == track) {
                    // not taken as a place in `reading`: the next input is of the whole job
                    let Some(next) = self.next_input().await? else { continue };
                    if let Some(reading) = &mut self.reading {
                        reading.frames.begin(next.input);
                        reading.items = Some(next);
                    }
                    continue;
                }
                let rest = reading.frames.end()?;
                self.reading = None;
                if rest.is_some() {
                    return Ok(rest);
                }
                continue;
            };
            match poll_fn(|cx| items.poll_next(cx)).await {
                Ok(Some(news)) => {
                    if let Some(stretch) = reading.frames.take(news)? {
                        return Ok(Some(stretch));
                    }
                }
                Ok(None) => reading.items = None,
                Err(e) => return Err(unread(&e)),
            }
        }
    }

    /// The items of the next input as they were recorded; none after the last. It is for a format that needs more of them than
    /// [samples](Self::samples) gives, such as their flags or their ticks. Read each to its end before the next.
    ///
    /// All of the input's items come from the first one asked for on, also some after the last: [`InputItems::input`] says
    /// which are wanted.
    ///
    /// # Errors
    ///
    /// The host brings something else.
    pub async fn next_input(&mut self) -> Result<Option<InputItems>> {
        let Some((track, input)) = self.inputs.pop_front() else {
            return Ok(None);
        };
        let items = poll_fn(|cx| self.desk.poll_take(cx)).await;
        Ok(Some(InputItems { track, input, items, files: self.files.clone() }))
    }
}

/// The recorded items of one input. None come while many bytes of the files wait for the host.
pub struct InputItems {
    track: u16,
    input: RecordedInput,
    items: Items,
    files: Files,
}

impl fmt::Debug for InputItems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InputItems")
            .field("track", &self.track)
            .field("input", &self.input)
            .finish_non_exhaustive()
    }
}

impl InputItems {
    /// The track of the request it belongs to.
    pub const fn track(&self) -> u16 {
        self.track
    }

    /// Which of the items are wanted, and what stands them on the clock of the track.
    pub const fn input(&self) -> RecordedInput {
        self.input
    }
}

impl ReadItems for InputItems {
    type Error = ReadFault;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<core::result::Result<Option<News>, ReadFault>> {
        if self.files.waiting() > ROOM {
            // the host's next call takes some of them and polls again
            return Poll::Pending;
        }
        self.items.poll_next(cx)
    }
}

/// `fault` as the export's error, with what caused it.
fn unread(fault: &ReadFault) -> eventfull_export_api::ExportErrorOwned {
    let mut text = fault.to_string();
    let mut cause = fault.source();
    while let Some(e) = cause {
        text = format!("{text}: {e}");
        cause = e.source();
    }
    failed(format!("the recording does not read: {text}"))
}

/// Where the inputs wait for the format, in the order of the request.
#[derive(Debug, Clone, Default)]
pub(crate) struct Desk(Arc<Mutex<Inputs>>);

#[derive(Default)]
struct Inputs {
    /// How many came so far.
    came: u32,
    waiting: VecDeque<Items>,
    waker: Option<Waker>,
}

impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inputs").field("came", &self.came).finish_non_exhaustive()
    }
}

impl Desk {
    /// Takes in the reader of input `input`, which is the next one or an error.
    pub(crate) fn put(&self, input: u32, items: Items) -> Result<()> {
        let mut inputs = self.lock();
        if input != inputs.came {
            return Err(crate::bad_block(format!("Input {input} of the recording where {} is next.", inputs.came)));
        }
        inputs.came += 1;
        inputs.waiting.push_back(items);
        let waker = inputs.waker.take();
        drop(inputs);
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }

    fn poll_take(&self, cx: &Context<'_>) -> Poll<Items> {
        let mut inputs = self.lock();
        if let Some(items) = inputs.waiting.pop_front() {
            return Poll::Ready(items);
        }
        inputs.waker = Some(cx.waker().clone());
        Poll::Pending
    }

    fn lock(&self) -> MutexGuard<'_, Inputs> {
        // only whole readers are moved in and out under it
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
