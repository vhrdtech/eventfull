//! A sink on a thread of its own: the pump hands it each frame through a bounded queue and decodes on.

use std::num::NonZeroUsize;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eventfull_picture::FrameRate;
use eventfull_time::Tick;
use ffmpeg_next::frame;

use crate::error::FfmpegError;
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::share;
use crate::skip::SkippedPacket;

/// What the pump hands the sink's thread.
enum Message {
    Video {
        frame: frame::Video,
        start: i64,
        end: i64,
        frame_rate: Option<FrameRate>,
    },
    Sound {
        frame: frame::Audio,
        start: i64,
    },
    Skipped(SkippedPacket),
    /// A span, the sink's answer to `reply`.
    Span {
        from: Tick,
        end: Tick,
        reply: SyncSender<Result<Tick, FfmpegError>>,
    },
    Finish(Pumped),
}

/// What the sink's thread gives back when it ends.
struct Ended<S> {
    sink: S,
    /// The time the sink spent in its own calls.
    busy: Duration,
    result: Result<(), FfmpegError>,
}

/// A frame sink run on a thread of its own, behind a bounded queue of frames.
///
/// The pump's thread hands each frame on and goes back to decoding while the sink converts, encodes or writes it.
/// A frame is shared, not copied: the queue holds references to the decoder's buffers, so a queue of `n` frames
/// holds at most `n` pictures alive besides the decoder's own. When the queue is full the pump waits. The sink
/// gets the same frames and sound in the same order as on the pump's thread, so it writes the same output.
///
/// An error of the sink comes back from the next frame handed to it, or from [`finish`](FrameSink::finish). After
/// `finish`, [`sink`](Self::sink) lends the sink back, to read what it wrote.
pub struct Threaded<S> {
    queue: Option<SyncSender<Message>>,
    thread: Option<JoinHandle<Ended<S>>>,
    ended: Option<Ended<S>>,
    /// The time the pump waited on a full queue.
    waited: Duration,
}

impl<S: FrameSink + Send + 'static> Threaded<S> {
    /// Run `sink` on a new thread named `name`, behind a queue of `queue` frames.
    pub fn spawn(name: &str, sink: S, queue: NonZeroUsize) -> Result<Self, FfmpegError> {
        let (tx, rx) = sync_channel(queue.get());
        let thread = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || run(sink, &rx))
            .map_err(|source| FfmpegError::Thread { source })?;
        Ok(Self {
            queue: Some(tx),
            thread: Some(thread),
            ended: None,
            waited: Duration::ZERO,
        })
    }
}

impl<S> Threaded<S> {
    /// The sink, once it is finished; `None` before.
    pub fn sink(&self) -> Option<&S> {
        self.ended.as_ref().map(|e| &e.sink)
    }

    /// The time the sink spent in its own calls, once it is finished; zero before.
    pub fn busy(&self) -> Duration {
        self.ended.as_ref().map_or(Duration::ZERO, |e| e.busy)
    }

    /// The time the pump waited for room in the queue: where it is long, the sink is slower than the decode.
    pub fn waited(&self) -> Duration {
        self.waited
    }

    /// Hand `message` to the thread, waiting while the queue is full; the sink's error where it stopped.
    fn send(&mut self, message: Message) -> Result<(), FfmpegError> {
        let Some(queue) = self.queue.as_ref() else {
            return Err(self.ended_with());
        };
        let message = match queue.try_send(message) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Full(m)) => m,
            Err(TrySendError::Disconnected(_)) => return Err(self.ended_with()),
        };
        let waiting = Instant::now();
        let sent = queue.send(message);
        self.waited += waiting.elapsed();
        sent.map_err(|_stopped| self.ended_with())
    }

    /// Wait for the thread to end and keep what it gave back; its error, or a stand-in where it ended without one.
    fn ended_with(&mut self) -> FfmpegError {
        self.join();
        match self.ended.as_mut().map(|e| std::mem::replace(&mut e.result, Ok(()))) {
            Some(Err(e)) => e,
            _ => FfmpegError::SinkStopped,
        }
    }

    /// Close the queue and wait for the thread; a panic of the sink goes on in this thread.
    fn join(&mut self) {
        self.queue = None;
        if let Some(thread) = self.thread.take() {
            match thread.join() {
                Ok(ended) => self.ended = Some(ended),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    }
}

impl<S> FrameSink for Threaded<S> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let message = Message::Video {
            frame: share::video(frame.frame)?,
            start: frame.start().0,
            end: frame.end().0,
            frame_rate: frame.frame_rate(),
        };
        self.send(message)
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let message = Message::Sound { frame: share::sound(sound.frame)?, start: sound.start().0 };
        self.send(message)
    }

    /// Hands the span on and waits for the sink's answer: after the frames queued before it.
    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        let (reply, answer) = sync_channel(1);
        self.send(Message::Span { from, end, reply })?;
        match answer.recv() {
            Ok(result) => result,
            Err(_stopped) => Err(self.ended_with()),
        }
    }

    fn skipped(&mut self, packet: &SkippedPacket) -> Result<(), FfmpegError> {
        self.send(Message::Skipped(*packet))
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if self.thread.is_none() {
            return match self.ended.as_mut().map(|e| std::mem::replace(&mut e.result, Ok(()))) {
                Some(result) => result,
                None => Err(FfmpegError::SinkStopped),
            };
        }
        self.send(Message::Finish(*pumped))?;
        self.join();
        match self.ended.as_mut().map(|e| std::mem::replace(&mut e.result, Ok(()))) {
            Some(result) => result,
            None => Err(FfmpegError::SinkStopped),
        }
    }
}

impl<S> Drop for Threaded<S> {
    fn drop(&mut self) {
        self.queue = None;
        if let Some(thread) = self.thread.take() {
            // a sink dropped on an error elsewhere stops without finishing; its own panic is not raised in a drop
            drop(thread.join());
        }
    }
}

/// The sink's thread: every message to the sink until the pump finishes it or goes away.
fn run<S: FrameSink>(mut sink: S, queue: &Receiver<Message>) -> Ended<S> {
    let mut busy = Duration::ZERO;
    let mut result = Ok(());
    while let Ok(message) = queue.recv() {
        let started = Instant::now();
        let (step, last) = match message {
            Message::Video { frame, start, end, frame_rate } => (sink.video(&DecodedVideo::new(&frame, start, end, frame_rate)), false),
            Message::Sound { frame, start } => (sink.sound(&DecodedSound::new(&frame, start)), false),
            Message::Skipped(packet) => (sink.skipped(&packet), false),
            Message::Span { from, end, reply } => {
                // an error goes back to the pump, which stops; a pump gone takes no answer
                drop(reply.send(sink.span(from, end)));
                (Ok(()), false)
            }
            Message::Finish(pumped) => (sink.finish(&pumped), true),
        };
        busy += started.elapsed();
        if step.is_err() || last {
            result = step;
            break;
        }
    }
    Ended { sink, busy, result }
}
