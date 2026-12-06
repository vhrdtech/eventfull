//! [NoVideo]: the video type of a player with sound only.

use core::convert::Infallible;

use eventfull_picture::{FrameShape, Step, VideoFrame, VideoInfo, VideoRead};
use eventfull_time::TickSpan;

/// The video type of a player without video: it has no value, so `PlayerInput::<NoVideo, _>` names a player with
/// sound only and its `video` is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoVideo {}

impl VideoRead for NoVideo {
    type Error = Infallible;
    type Frames<'r> = core::iter::Empty<Result<VideoFrame, Infallible>>;

    fn info(&self) -> &VideoInfo {
        match *self {}
    }

    fn frames(&mut self, _span: TickSpan, _shape: FrameShape, _step: Step) -> Result<Self::Frames<'_>, Infallible> {
        match *self {}
    }
}
