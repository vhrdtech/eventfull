//! Frames of a video at a step, converted: every frame, or the frame on screen at each slot of a rate.

use eventfull_picture::{FrameShape, PixelFormat, Step};
use eventfull_time::Tick;
use ffmpeg_next::frame;

use super::DecodedVideo;
use crate::error::FfmpegError;
use crate::filter::Convert;
use crate::video::frames::convert_to;

/// The frames a video sink writes, converted to its shape.
///
/// At a rate the slots are a grid from tick 0 of the media clock: slot `i` shows the frame on screen at
/// [`FrameRate::slot`](eventfull_picture::FrameRate::slot)`(0, i)`, and slots before the first frame show the first
/// frame. A frame is on screen from its start to the next frame's start, also where its own length ends before
/// that, as the range reader takes it: timestamps rounded to a coarse time base leave such gaps. A frame no slot
/// falls in is not converted; over a jump in the timestamps the slots show the last frame converted.
///
/// In a span only the frames and slots from its start to its end are given out; slots keep their numbers from
/// tick 0, frames are counted from the first given.
pub(crate) struct Cadence {
    step: Step,
    convert: Convert,
    format: PixelFormat,
    /// The next slot of a rate, or the frames given out at every frame.
    next: u64,
    /// The conversion holds the frame on screen.
    have: bool,
    /// The last frame taken, not converted: a reference to its buffers, kept until the next frame's start shows
    /// whether a slot falls past its own length and before that start.
    held: Option<frame::Video>,
    /// The span given out, ns of the media clock: from its start to before its end.
    window: (i64, i64),
}

impl Cadence {
    pub(crate) fn new(shape: FrameShape, step: Step) -> Self {
        let (convert, format) = convert_to(shape);
        Self {
            step,
            convert,
            format,
            next: 0,
            have: false,
            held: None,
            window: (i64::MIN, i64::MAX),
        }
    }

    /// Give out only the frames and slots from `from` to before `end`: called before the first frame, and again
    /// where the end moves.
    pub(crate) fn span(&mut self, from: Tick, end: Tick) {
        if let (Step::Rate(rate), false) = (self.step, self.have) {
            // the first slot at or after `from`: slot `i` is at `i * den / num` s, rounded down to a tick
            let num = i128::from(from.0.max(0)) * i128::from(rate.num.get());
            let den = i128::from(rate.den.get()) * crate::source::NS_PER_S;
            self.next = u64::try_from(num.div_euclid(den) + i128::from(num.rem_euclid(den) != 0)).unwrap_or(u64::MAX);
        }
        self.window = (from.0, end.0);
    }

    /// The format frames come out in.
    pub(crate) fn format(&self) -> PixelFormat {
        self.format
    }

    /// Take `frame`: `emit` gets each frame due, converted, with its slot or frame number and its tick.
    pub(crate) fn frame(
        &mut self,
        frame: &DecodedVideo<'_>,
        mut emit: impl FnMut(&mut frame::Video, u64, Tick) -> Result<(), FfmpegError>,
    ) -> Result<(), FfmpegError> {
        let (from, end) = self.window;
        match self.step {
            Step::Every => {
                if frame.start().0 < from || frame.start().0 >= end {
                    return Ok(());
                }
                let out = self.convert.run(frame.frame)?;
                emit(out, self.next, frame.start())?;
                self.next += 1;
            }
            Step::Rate(_) => {
                let start = frame.start().0;
                self.take_held(start.min(end))?;
                self.fill(start.min(end), &mut emit)?;
                let due = self.slot(self.next).is_some_and(|s| s < frame.end().0 && s < end);
                if (!self.have && start < end) || due {
                    self.convert.run(frame.frame)?;
                    self.have = true;
                } else if start < end {
                    self.held = Some(reference(frame.frame)?);
                }
            }
        }
        Ok(())
    }

    /// The video ended at `end`: `emit` gets the slots before it not given out yet.
    pub(crate) fn finish(
        &mut self,
        end: Option<Tick>,
        mut emit: impl FnMut(&mut frame::Video, u64, Tick) -> Result<(), FfmpegError>,
    ) -> Result<(), FfmpegError> {
        match (self.step, end) {
            (Step::Rate(_), Some(end)) => {
                self.take_held(end.0.min(self.window.1))?;
                self.fill(end.0.min(self.window.1), &mut emit)
            }
            _ => Ok(()),
        }
    }

    /// Frames given out: frames at every frame, slots at a rate.
    pub(crate) fn count(&self) -> u64 {
        self.next
    }

    /// The tick of slot `i` of a rate.
    fn slot(&self, i: u64) -> Option<i64> {
        match self.step {
            Step::Rate(rate) => rate.slot(Tick(0), i).map(|t| t.0),
            Step::Every => None,
        }
    }

    /// Convert the held frame where the next slot falls before `before`, the next frame's start: it is still on screen
    /// there, past its own length.
    fn take_held(&mut self, before: i64) -> Result<(), FfmpegError> {
        if let Some(held) = self.held.take()
            && self.slot(self.next).is_some_and(|s| s < before)
        {
            self.convert.run(&held)?;
            self.have = true;
        }
        Ok(())
    }

    /// Give out the frame on screen for every slot before `before`.
    fn fill(
        &mut self,
        before: i64,
        emit: &mut impl FnMut(&mut frame::Video, u64, Tick) -> Result<(), FfmpegError>,
    ) -> Result<(), FfmpegError> {
        if !self.have {
            return Ok(());
        }
        while let Some(at) = self.slot(self.next).filter(|s| *s < before) {
            emit(self.convert.out_mut(), self.next, Tick(at))?;
            self.next += 1;
        }
        Ok(())
    }
}

/// A second reference to `frame`'s buffers, its pixels not copied.
#[expect(
    unsafe_code,
    reason = "FFmpeg's frame reference: the same buffers, counted once more, without a copy"
)]
fn reference(frame: &frame::Video) -> Result<frame::Video, FfmpegError> {
    let mut held = frame::Video::empty();
    // SAFETY: both frames are valid; `held` is empty, as av_frame_ref asks, and owns the new reference, which its drop
    // releases. A frame whose buffers are not counted is copied by the call.
    let ret = unsafe { ffmpeg_next::ffi::av_frame_ref(held.as_mut_ptr(), frame.as_ptr()) };
    if ret < 0 {
        return Err(FfmpegError::Ffmpeg {
            step: "keep a reference to a frame",
            source: crate::error::FfmpegCause(ffmpeg_next::Error::from(ret)),
        });
    }
    Ok(held)
}
