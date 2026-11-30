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
/// frame. A frame no slot falls in is not converted; over a jump in the timestamps the slots show the last frame
/// converted.
pub(crate) struct Cadence {
    step: Step,
    convert: Convert,
    format: PixelFormat,
    /// The next slot of a rate, or the frames given out at every frame.
    next: u64,
    /// The conversion holds the frame on screen.
    have: bool,
}

impl Cadence {
    pub(crate) fn new(shape: FrameShape, step: Step) -> Self {
        let (convert, format) = convert_to(shape);
        Self { step, convert, format, next: 0, have: false }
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
        match self.step {
            Step::Every => {
                let out = self.convert.run(frame.frame)?;
                emit(out, self.next, frame.start())?;
                self.next += 1;
            }
            Step::Rate(_) => {
                self.fill(frame.start().0, &mut emit)?;
                if !self.have || self.slot(self.next).is_some_and(|s| s < frame.end().0) {
                    self.convert.run(frame.frame)?;
                    self.have = true;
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
            (Step::Rate(_), Some(end)) => self.fill(end.0, &mut emit),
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
