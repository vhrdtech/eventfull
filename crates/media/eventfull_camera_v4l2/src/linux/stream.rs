//! [V4l2Stream]: an open camera and its capture thread, which has the device and its buffers.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use eventfull_camera_in::follow::Sink;
use eventfull_camera_in::ring::{Next, RING_MAX, RingReader, RingWriter, ring};
use eventfull_camera_in::{
    CameraStream, Captured, ControlOwned, ControlValueOwned, EventOwned, Format, RefusalOwned, StampClock, StampPoint, StreamInfoOwned,
};
use eventfull_v4l2_sys::{Device, Queue};
use exact_units::Count;
use exact_units::units::Item;
use rustix::pipe::{PipeFlags, pipe_with};

use super::kernel::{Streaming, now};
use crate::BACKEND;
use crate::capture::{capture, listen, stamps};
use crate::driver::Errno;
use crate::open::Set;

/// Buffers asked of the driver: a third of a second at 24 a second for a program that is held up. A driver may give
/// another number.
const BUFFERS: u32 = 8;

/// What the thread found once it had the buffers.
struct Mapped {
    buffers: Count<Item, u32>,
    clock: StampClock,
    point: StampPoint,
}

/// How far a stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Opened,
    Started,
    Stopped,
    Ended,
}

/// An open camera. Dropping it stops and closes the camera.
pub struct V4l2Stream {
    info: StreamInfoOwned,
    controls: Vec<ControlValueOwned>,
    reader: RingReader,
    /// Told to start; dropping it ends a thread that waits for it.
    start: Option<SyncSender<()>>,
    started: Receiver<Result<(), RefusalOwned>>,
    /// Dropping it wakes the thread, which then stops the camera.
    wake: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
    state: State,
}

/// What the thread is handed.
struct Thread {
    device: Device,
    format: Format,
    controls: Vec<ControlOwned>,
    wake: OwnedFd,
    writer: RingWriter,
    mapped: SyncSender<Result<Mapped, RefusalOwned>>,
    start: Receiver<()>,
    started: SyncSender<Result<(), RefusalOwned>>,
}

/// An error of the buffer calls as a refusal: an answer that cannot be, or a code.
fn refusal(call: &str, error: io::Error) -> RefusalOwned {
    if error.kind() == io::ErrorKind::InvalidData {
        return RefusalOwned::BadReply { call: call.to_owned(), what: error.to_string() };
    }
    Errno::from(error).refusal(call)
}

impl Thread {
    /// Maps the buffers, waits to be started, captures until the end. Nobody listening any more ends it too.
    fn run(self) {
        let Self {
            device,
            format,
            controls,
            wake,
            mut writer,
            mapped,
            start,
            started,
        } = self;
        let queue = match Queue::new(&device, BUFFERS) {
            Ok(queue) => queue,
            Err(error) => {
                // a stream that is gone needs no answer
                drop(mapped.send(Err(refusal("VIDIOC_REQBUFS", error))));
                return;
            }
        };
        let (clock, point) = stamps(queue.first());
        let mut driver = Streaming { device: &device, queue, wake };
        if mapped.send(Ok(Mapped { buffers: Count::new(driver.queue.len()), clock, point })).is_err() || start.recv().is_err() {
            return;
        }
        let at = now();
        let start = listen(&device, &controls).and_then(|()| Ok(driver.queue.start()?));
        let running = start.is_ok();
        if started.send(start.map_err(|errno| errno.refusal("VIDIOC_STREAMON"))).is_err() || !running {
            return;
        }
        writer.event(EventOwned::Started { at });
        capture(&mut driver, format, controls, &mut writer);
    }
}

/// The refusal of a thread that ended without an answer.
fn lost() -> RefusalOwned {
    RefusalOwned::Failed {
        call: "the capture thread".to_owned(),
        code: 0,
        text: "it ended without an answer".to_owned(),
    }
}

impl V4l2Stream {
    /// Opens a stream on `device`, set to `set`: its buffers mapped, the camera not started.
    pub(super) fn open(id: &str, device: Device, set: Set) -> Result<Self, RefusalOwned> {
        let failed = |call: &str, error: io::Error| Errno::from(error).refusal(call);
        let (woken, wake) = pipe_with(PipeFlags::CLOEXEC).map_err(|errno| failed("pipe2", errno.into()))?;
        let (writer, reader) = ring(RING_MAX);
        let (mapped, was_mapped) = sync_channel(1);
        let (start, starts) = sync_channel(1);
        let (started, was_started) = sync_channel(1);
        let format = set.format;
        let values = set.controls.iter().map(|control| control.value.clone()).collect();
        let thread = Thread {
            device,
            format,
            controls: set.controls,
            wake: woken,
            writer,
            mapped,
            start: starts,
            started,
        };
        let thread = std::thread::Builder::new().name("camera".to_owned()).spawn(move || thread.run());
        let thread = thread.map_err(|error| failed("a thread", error))?;
        // an error ends the thread by itself, and closes the camera
        let mapped = was_mapped.recv().unwrap_or_else(|_closed| Err(lost()))?;
        let info = StreamInfoOwned {
            camera: id.to_owned(),
            backend: BACKEND.to_owned(),
            format,
            buffers: mapped.buffers,
            clock: mapped.clock,
            point: mapped.point,
        };
        Ok(Self {
            info,
            controls: values,
            reader,
            start: Some(start),
            started: was_started,
            wake: Some(wake),
            thread: Some(thread),
            state: State::Opened,
        })
    }
}

impl CameraStream for V4l2Stream {
    fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    fn controls(&self) -> &[ControlValueOwned] {
        &self.controls
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        let Some(start) = self.start.take().filter(|_| self.state == State::Opened) else {
            return Err(RefusalOwned::WrongState { what: "the stream ran already".to_owned() });
        };
        // a refusal leaves the stream as one that ran: its thread is gone
        self.state = State::Ended;
        if start.send(()).is_err() {
            return Err(lost());
        }
        self.started.recv().unwrap_or_else(|_closed| Err(lost()))?;
        self.state = State::Started;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        self.wake = None;
        if self.state == State::Opened {
            // never started: its end is told all the same
            self.start = None;
            self.state = State::Stopped;
        }
        Ok(())
    }

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        let ended = || RefusalOwned::WrongState {
            what: "the stream stopped and its last event was delivered".to_owned(),
        };
        match self.state {
            State::Opened => return Ok(None),
            State::Ended => return Err(ended()),
            State::Stopped => {
                self.state = State::Ended;
                let cause = eventfull_camera_in::StopCauseOwned::Caller;
                return Ok(Some(Captured::Event(EventOwned::Stopped { cause })));
            }
            State::Started => {}
        }
        match self.reader.next(wait) {
            Next::Empty => Ok(None),
            Next::Closed => {
                self.state = State::Ended;
                Err(lost())
            }
            Next::Captured(captured) => {
                if matches!(captured, Captured::Event(EventOwned::Stopped { .. })) {
                    self.state = State::Ended;
                }
                Ok(Some(captured))
            }
        }
    }
}

impl Drop for V4l2Stream {
    fn drop(&mut self) {
        self.start = None;
        self.wake = None;
        if let Some(thread) = self.thread.take() {
            // a panic of the thread was told as the stream's end
            drop(thread.join());
        }
    }
}
