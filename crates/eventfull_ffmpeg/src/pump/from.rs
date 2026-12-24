//! A read from a keyframe: a span of the file from a tick to an end that may move while it runs.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use eventfull_time::{Tick, Ticks};
use ffmpeg_next::Packet;

use super::{FrameSink, Pump, Pumped, State};
use crate::error::FfmpegError;
use crate::held::share;
use crate::params::StreamParams;
use crate::source::{Follow, Read, seek_target};

/// Sound a read from a keyframe decodes before its span, ns: a resampler's period (at most a second), its filter,
/// and the audio decoder's priming. Its samples are the same there as in a read of the whole file.
const SOUND_PREROLL: Ticks = Ticks(1_250_000_000);

/// Sound a read from a keyframe decodes past its span's end, ns: the resampler's filter reaches this far ahead.
const SOUND_POSTROLL: Ticks = Ticks(250_000_000);

/// Packets a read from a keyframe holds while it finds its start, at most: a group of pictures and its sound.
const START_PACKETS_MAX: usize = 1 << 16;

/// What a read from a keyframe decodes first, in the file's order.
enum Gathered {
    Packet(Packet),
    /// A change of a stream's parameters: the packets after it decode on them.
    Params(Box<StreamParams>),
}

/// The end of a read from a keyframe: another thread may move it while the read runs.
#[derive(Debug)]
pub struct SpanEnd(AtomicI64);

impl SpanEnd {
    /// An end at `end`.
    pub fn new(end: Tick) -> Self {
        Self(AtomicI64::new(end.0))
    }

    /// Move the end to `end`. A read takes it before its next packet; an end behind what it gave out already
    /// becomes the end of what it gave.
    pub fn set(&self, end: Tick) {
        self.0.store(end.0, Ordering::Release);
    }

    /// The end as last set.
    pub fn get(&self) -> Tick {
        Tick(self.0.load(Ordering::Acquire))
    }
}

/// A read from a keyframe while it decodes.
pub(super) struct Reading {
    /// The span's start, ns of the media clock.
    pub(super) from: i64,
    /// The span's end as the sinks last took it.
    end: i64,
    /// Where the sinks need video until: the end, or later for a stretch a sink writes whole.
    reach: i64,
    /// The start of the last video frame decoded.
    pub(super) video_at: Option<i64>,
    /// The start of the last sound decoded.
    pub(super) sound_at: Option<i64>,
    /// The latest end of a frame or a sound given to the sinks.
    pub(super) given: i64,
}

impl Pump {
    /// Read the span from `from` to `end` and give the frame sinks what falls in it, then finish every sink.
    ///
    /// The read starts at the IDR picture at or before `from` (seeking further back where the container's index
    /// points past it) and decodes on. Each sink takes the span first ([`FrameSink::span`]) and writes only what
    /// falls in it. Video frames come from the one on screen at `from`; sound from 1.25 s before it to 0.25 s past
    /// the end, so a resampler gives the samples of the span as a read of the whole file does. Spans joined at any
    /// ticks write what [`run`](Self::run) writes.
    ///
    /// The end may move while the read runs: it is taken before each packet and handed to the sinks again; an end
    /// behind what was given already becomes that. The read stops where the video passed the end (or a sink's
    /// later need) and the sound passed it, or at the file's end. [`Pumped::until`] says where it stopped.
    /// `cancel` stops the read between two packets with [`FfmpegError::Cancelled`].
    ///
    /// A packet a decoder refuses as invalid data is skipped and told to every sink ([`FrameSink::skipped`]). A span of
    /// which nothing decodes is no error, for it may hold only such a packet; the whole file read is.
    pub fn run_from(
        mut self,
        from: Tick,
        end: &SpanEnd,
        frames: &mut [&mut dyn FrameSink],
        cancel: &AtomicBool,
    ) -> Result<Pumped, FfmpegError> {
        let (start, whole) = self.start_at(from.0, cancel)?;
        let mut state = State::new();
        let first_end = end.get().0.max(from.0);
        let reach = announce(frames, from.0, first_end)?;
        state.span = Some(Reading {
            from: from.0,
            end: first_end,
            reach,
            video_at: None,
            sound_at: None,
            given: from.0,
        });
        for item in start {
            match item {
                Gathered::Packet(packet) => self.decode(&packet, &mut state, frames)?,
                Gathered::Params(plain) => self.input.take(*plain)?,
            }
        }
        let mut packet = Packet::empty();
        let file_ended = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            follow(end, &mut state, frames)?;
            if self.span_done(&state) {
                break false;
            }
            if !self.input.read(&mut packet, Follow::Until(cancel))? {
                break true;
            }
            self.decode(&packet, &mut state, frames)?;
        };
        if file_ended {
            self.decode_end(&mut state, frames)?;
            if whole {
                self.undecoded()?;
            }
        }
        let reading = state.span.take();
        let mut pumped = state.pumped(self.video.as_ref());
        if let Some(r) = reading.filter(|_| !file_ended) {
            pumped.until = Some(Tick(r.end));
            pumped.video_end = pumped.video_end.map(|_| Tick(r.reach));
            pumped.sound_end = pumped.sound_end.map(|_| Tick(r.end));
        }
        for sink in frames.iter_mut() {
            sink.finish(&pumped)?;
        }
        Ok(pumped)
    }

    /// Whether the read passed its span: the video past where the sinks need it, the sound past the end and its
    /// postroll.
    fn span_done(&self, state: &State) -> bool {
        let Some(r) = state.span.as_ref() else {
            return true;
        };
        let video = self.video.is_none() || r.video_at.is_some_and(|t| t >= r.reach);
        let sound = self.sound.is_none() || r.sound_at.is_some_and(|t| t >= r.end.saturating_add(SOUND_POSTROLL.0));
        video && sound
    }

    /// Seek for a read from `from` and read the packets it decodes first, with the changes of the streams'
    /// parameters among them, and whether they are the file's first; the file is left after them, its parameters as
    /// before the first.
    fn start_at(&mut self, from: i64, cancel: &AtomicBool) -> Result<(Vec<Gathered>, bool), FfmpegError> {
        let back = if self.sound.is_some() { SOUND_PREROLL.0 } else { 0 };
        let mut tries = 0;
        loop {
            let target = seek_target(from, back, tries);
            self.input.seek(target)?;
            if let Some(packets) = self.gather(from, target, cancel)? {
                return Ok((packets, target <= 0));
            }
            tries += 1;
        }
    }

    /// The packets read from the seek to `target` that a read from `from` decodes first, in the file's order:
    /// the video from the last IDR at or before `from` up to the first packet decoded after `from`, the sound
    /// from its preroll. `None` where the seek landed too late for either and `target` can go further back.
    ///
    /// Each packet's time is on its stream's parameters as they are where it comes. Every change of a stream's
    /// parameters read comes among the packets, and the input goes back to the parameters it had before: the
    /// packets before a change decode on the old ones, and the decoders reopen at the change.
    fn gather(&mut self, from: i64, target: i64, cancel: &AtomicBool) -> Result<Option<Vec<Gathered>>, FfmpegError> {
        let clock = self.input.clock;
        let video = self.video.as_ref().map(|v| v.index);
        let sound = self.sound.as_ref().map(|s| s.index);
        let sound_from = from.saturating_sub(SOUND_PREROLL.0);
        let mark = self.input.mark();
        let mut kept: Vec<Gathered> = Vec::new();
        let mut started = false;
        let mut first_sound = None;
        let mut packet = Packet::empty();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            match self.input.next(&mut packet, Follow::Until(cancel))? {
                Read::Packet => {}
                Read::Params(plain) => {
                    kept.push(Gathered::Params(plain));
                    continue;
                }
                Read::End => break,
            }
            let index = packet.stream();
            let tb = self.input.time_base(index);
            if let Some(vi) = video.filter(|i| *i == index) {
                let pts = packet.pts().map(|p| clock.at(p, tb));
                let dts = packet.dts().map(|d| clock.at(d, tb)).or(pts);
                if dts.is_some_and(|d| d > from) {
                    if started {
                        kept.push(Gathered::Packet(share(&packet)?));
                        break;
                    }
                    if target > 0 {
                        return Ok(None);
                    }
                }
                // at the file's start a stream without an IDR starts at its first keyframe
                let starts =
                    (pts.is_some_and(|p| p <= from) && self.streams.starts_decode(&packet)) || (target <= 0 && !started && packet.is_key());
                if starts {
                    kept.retain(|g| !matches!(g, Gathered::Packet(p) if p.stream() == vi));
                    started = true;
                }
                if started {
                    kept.push(Gathered::Packet(share(&packet)?));
                }
            } else if sound == Some(index) {
                let Some(pts) = packet.pts() else {
                    continue;
                };
                let at = clock.at(pts, tb);
                first_sound.get_or_insert(at);
                if clock.at(pts.saturating_add(packet.duration()), tb) >= sound_from {
                    kept.push(Gathered::Packet(share(&packet)?));
                }
                if video.is_none() && at > from {
                    break;
                }
            }
            if kept.len() > START_PACKETS_MAX {
                return Err(FfmpegError::Range { at: from });
            }
        }
        let late_video = video.is_some() && !started;
        let late_sound = sound.is_some() && first_sound.is_some_and(|s| s > sound_from);
        if target > 0 && (late_video || late_sound) {
            return Ok(None);
        }
        self.input.rewind(mark);
        Ok(Some(kept))
    }
}

/// Hand the span to every sink: where they need video until, the latest of their answers and `end`.
fn announce(frames: &mut [&mut dyn FrameSink], from: i64, end: i64) -> Result<i64, FfmpegError> {
    let mut reach = end;
    for sink in frames.iter_mut() {
        reach = reach.max(sink.span(Tick(from), Tick(end))?.0);
    }
    Ok(reach)
}

/// Take a moved end and hand it to the sinks: never behind what was given already, nor before the span's start.
fn follow(end: &SpanEnd, state: &mut State, frames: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    let Some(r) = state.span.as_mut() else {
        return Ok(());
    };
    let asked = end.get().0;
    if asked == r.end {
        return Ok(());
    }
    let moved = asked.max(r.given.min(r.end)).max(r.from);
    if moved != r.end {
        r.end = moved;
        r.reach = announce(frames, r.from, moved)?;
    }
    Ok(())
}
