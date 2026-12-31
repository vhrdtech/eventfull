//! [LiveTape]: a stream that comes in segments of a container, demuxed and decoded by FFmpeg.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_ffmpeg as ff;
use eventfull_packets::{Arrived, LiveOptions, LiveReach, LiveSegment, PacketReader, PacketTrackError};
use eventfull_picture::FrameIndex;
use eventfull_store::Store;
use eventfull_time::{ClockKey, Tick};

use super::source::TapePackets;
use super::write::PacketIn;

/// A stream of video and sound that comes in segments of a container, kept in memory for its last minutes.
///
/// Each segment is a whole piece of a container, as a playlist lists them: a slice of a transport stream, an initialisation
/// segment followed by its fragment. [Self::segment] takes its packets apart from their container; the
/// [tape](eventfull_packets::LiveTape) puts them on one timeline and drops the oldest.
///
/// A [LiveReader] gives what a player reads: the packets, the frame index and the ticks held.
#[derive(Debug)]
pub struct LiveTape {
    tape: eventfull_packets::LiveTape,
}

impl LiveTape {
    /// A tape with nothing on it, in a store in memory of its own: its run is `record`, its timeline counts nanoseconds on the
    /// clock `clock`.
    ///
    /// # Errors
    ///
    /// The store refused, for one a [LiveOptions::bytes_max] under its least.
    pub fn new(record: &RunRecordOwned, clock: ClockKey, options: LiveOptions) -> Result<Self, PacketTrackError> {
        Ok(Self { tape: eventfull_packets::LiveTape::new(record, clock, options)? })
    }

    /// What reads the tape while it is written, on any thread.
    pub fn reader(&self) -> LiveReader {
        LiveReader { reader: self.tape.reader() }
    }

    /// Take the segment `source` in, read to its end on this thread. `at` is where its host has it on the timeline, by its date
    /// for instance: it tells a segment sent again from a clock that started anew, and how long a hole before it is. Its first
    /// video and its first sound are kept.
    ///
    /// # Errors
    ///
    /// The segment does not read, the store refused, or `cancel` was set. The packets before the error are kept, and the next
    /// segment goes on after them.
    pub fn segment(&mut self, source: ff::MediaSource, at: Option<Tick>, cancel: &AtomicBool) -> Result<Arrived, ff::FfmpegError> {
        self.tape.segment(at, |segment| {
            let pump = ff::Pump::open_source(source, ff::PumpOptions { video: None, sound: false })?;
            pump.run(&mut [&mut Sink { segment }], &mut [], cancel)?;
            Ok(())
        })
    }

    /// No more comes: play pauses at the end of what is held instead of waiting there.
    pub fn finish(&mut self) -> Result<(), PacketTrackError> {
        self.tape.finish()
    }
}

/// A segment's packets on their way from the demuxer onto the tape.
struct Sink<'s, 't> {
    segment: &'s mut LiveSegment<'t>,
}

impl ff::PacketSink for Sink<'_, '_> {
    fn stream(&mut self, _params: &ff::StreamParams) -> Result<(), ff::FfmpegError> {
        Ok(())
    }

    fn packet(&mut self, packet: &ff::SourcePacket<'_>) -> Result<(), ff::FfmpegError> {
        Ok(self.segment.packet(&PacketIn::source(packet))?)
    }

    fn finish(&mut self) -> Result<(), ff::FfmpegError> {
        Ok(())
    }
}

/// A [LiveTape] as its readers see it, while it is written and after.
#[derive(Debug, Clone)]
pub struct LiveReader {
    reader: eventfull_packets::LiveReader,
}

impl LiveReader {
    /// What is held now; None until a segment with a picture came, or with sound for a stream without video.
    pub fn reach(&self) -> Option<LiveReach> {
        self.reader.reach()
    }

    /// The video's packets, for a [`VideoReader`](ff::VideoReader); None while no video came.
    pub fn video(&self) -> Result<Option<ff::MediaSource>, PacketTrackError> {
        self.reader.video()?.map(source).transpose()
    }

    /// The sound's packets, for a [`SoundReader`](ff::SoundReader); None while no sound came.
    pub fn sound(&self) -> Result<Option<ff::MediaSource>, PacketTrackError> {
        self.reader.sound()?.map(source).transpose()
    }

    /// The video's frame index: empty without video.
    pub fn frames(&self) -> Arc<dyn FrameIndex> {
        self.reader.frames()
    }

    /// The clock the timeline counts on.
    pub fn clock(&self) -> ClockKey {
        self.reader.clock()
    }

    /// The store that holds the tape, for what else it gives: a subscription to its changes, the bytes held, a spill into a
    /// file ([Store::spill]).
    pub fn store(&self) -> &Arc<Store> {
        self.reader.store()
    }

    /// The run the stream is written to.
    pub fn run(&self) -> RunId {
        self.reader.run()
    }
}

/// The packets of `reader` as a media source.
fn source(reader: PacketReader) -> Result<ff::MediaSource, PacketTrackError> {
    Ok(ff::MediaSource::Packets(Box::new(TapePackets::over(reader)?)))
}
