//! Packets a decoder refuses as invalid data: which packet it was, and that the read goes on past it.

use std::collections::VecDeque;

use eventfull_time::{Tick, TickSpan};
use ffmpeg_next::codec::threading;
use ffmpeg_next::decoder::Opened;
use ffmpeg_next::{Error, Frame, Packet, Rational};

use crate::error::{FfmpegCause, FfmpegError, ff};
use crate::pump::PacketKind;
use crate::source::{Clock, NS_PER_S};

/// A packet its decoder refused as invalid data, and the read went on past: half a frame where a capture stopped
/// inside one, or damaged bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedPacket {
    /// The index of its stream in the source.
    pub stream: usize,
    /// Which stream that is.
    pub kind: PacketKind,
    /// Where it lies, by its presentation time and duration; an instant where it gives no duration. `None` where it
    /// has no presentation time.
    ///
    /// A decoder on frame threads answers some packets late. Among the packets it still holds where the stream ends
    /// or its parameters change, the span may be that of a packet beside it.
    pub span: Option<TickSpan>,
    /// Why the decoder refused it.
    pub cause: FfmpegCause,
}

/// How many packets a read skipped, per kind of stream.
///
/// Each refusal counts: a packet decoded twice, for two ranges or after a step back, counts twice.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SkippedPackets {
    /// Packets of the video.
    pub video: u64,
    /// Packets of the sound.
    pub sound: u64,
}

impl SkippedPackets {
    /// One more, of a stream of `kind`.
    pub(crate) fn count(&mut self, kind: PacketKind) {
        match kind {
            PacketKind::Sound => self.sound += 1,
            PacketKind::Video | PacketKind::Other(_) => self.video += 1,
        }
    }
}

/// What a decoder answered when asked for a frame.
pub(crate) enum Received {
    /// A frame, in the frame given.
    Frame,
    /// It refused a packet; it may hold more.
    Skipped(SkippedPacket),
    /// No frame before the next packet, or none any more.
    Empty,
}

/// The packets a decoder was sent and has not answered for yet, to name the one it refuses, and whether it decoded
/// anything.
///
/// A decoder on `n` frame threads answers for a packet once it was sent `n - 1` more, in the packets' order; any
/// other at once. So the packets held here are at most its threads.
pub(crate) struct Sent {
    stream: usize,
    kind: PacketKind,
    /// Where each packet not answered for lies, the oldest first.
    spans: VecDeque<Option<TickSpan>>,
    /// The packets the decoder takes before it answers for the first.
    held_max: usize,
    /// The decoder was told its stream ended: it answers for what it holds.
    draining: bool,
    /// It gave a frame since the read began.
    decoded: bool,
    /// The first refusal since the read began.
    refused: Option<FfmpegCause>,
}

impl Sent {
    /// Nothing sent yet to `decoder`, of the stream `stream`.
    pub(crate) fn new(stream: usize, kind: PacketKind, decoder: &Opened) -> Self {
        Self {
            stream,
            kind,
            spans: VecDeque::new(),
            held_max: held_max(decoder),
            draining: false,
            decoded: false,
            refused: None,
        }
    }

    /// Another decoder takes the stream on, or this one was flushed: it holds no packet.
    pub(crate) fn restart(&mut self, decoder: &Opened) {
        self.spans.clear();
        self.held_max = held_max(decoder);
        self.draining = false;
    }

    /// A new read begins on `decoder`, flushed.
    pub(crate) fn begin(&mut self, decoder: &Opened) {
        self.restart(decoder);
        (self.decoded, self.refused) = (false, None);
    }

    /// Send `packet`, which lies at `span`: the packet the decoder refused, where it did. Any other error comes back.
    pub(crate) fn send(&mut self, decoder: &mut Opened, packet: &Packet, span: Option<TickSpan>) -> Result<Option<SkippedPacket>, Error> {
        self.spans.push_back(span);
        match decoder.send_packet(packet) {
            Ok(()) => Ok(None),
            Err(Error::InvalidData) => Ok(Some(self.refuse())),
            Err(e) => Err(e),
        }
    }

    /// Tell the decoder its stream ended.
    pub(crate) fn end(&mut self, decoder: &mut Opened) -> Result<(), Error> {
        self.draining = true;
        decoder.send_eof()
    }

    /// Ask for the next frame, into `frame`.
    pub(crate) fn receive(&mut self, decoder: &mut Opened, frame: &mut Frame) -> Received {
        match decoder.receive_frame(frame) {
            Ok(()) => {
                self.decoded = true;
                if self.draining {
                    self.spans.pop_front();
                }
                Received::Frame
            }
            Err(Error::InvalidData) => Received::Skipped(self.refuse()),
            Err(_) => {
                while self.spans.len() > self.held_max {
                    self.spans.pop_front();
                }
                Received::Empty
            }
        }
    }

    /// The decoder refused the oldest packet it had not answered for.
    fn refuse(&mut self) -> SkippedPacket {
        let cause = FfmpegCause(Error::InvalidData);
        self.refused.get_or_insert(cause);
        SkippedPacket {
            stream: self.stream,
            kind: self.kind,
            span: self.spans.pop_front().flatten(),
            cause,
        }
    }

    /// The error of a read of the whole stream that ended: where the decoder refused packets and decoded none.
    pub(crate) fn undecoded(&self) -> Result<(), FfmpegError> {
        match self.refused {
            Some(cause) if !self.decoded => Err(refused(self.kind, cause)),
            _ => Ok(()),
        }
    }
}

/// The error of a packet of `kind` refused for `cause`, where the read does not go on past it.
pub(crate) fn refused(kind: PacketKind, cause: FfmpegCause) -> FfmpegError {
    ff(step(kind))(cause.0)
}

/// The step that decodes a stream of `kind`, for errors.
fn step(kind: PacketKind) -> &'static str {
    match kind {
        PacketKind::Sound => "decode the audio",
        PacketKind::Video | PacketKind::Other(_) => "decode the video",
    }
}

/// The packets `decoder` takes before it answers for the first.
fn held_max(decoder: &Opened) -> usize {
    let threads = decoder.threading();
    match threads.kind {
        threading::Type::Frame => threads.count.saturating_sub(1),
        _ => 0,
    }
}

/// Where `packet` lies on the media clock: from its presentation time for its duration, else for a frame of `rate`,
/// else an instant. `None` where it has no presentation time.
pub(crate) fn span_of(packet: &Packet, tb: Rational, clock: Clock, rate: Option<Rational>) -> Option<TickSpan> {
    let pts = packet.pts()?;
    let start = clock.at(pts, tb);
    let end = match (packet.duration(), rate) {
        (d, _) if d > 0 => clock.at(pts.saturating_add(d), tb),
        (_, Some(r)) if r.numerator() > 0 && r.denominator() > 0 => {
            let frame = i128::from(r.denominator()) * NS_PER_S / i128::from(r.numerator());
            start.saturating_add(i64::try_from(frame).unwrap_or(i64::MAX))
        }
        _ => start,
    };
    TickSpan::new(Tick(start), Tick(end))
}

/// Whom a reader tells of the packets it skips.
pub(crate) type OnSkipped = Box<dyn FnMut(&SkippedPacket) + Send>;
