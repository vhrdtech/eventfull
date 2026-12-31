//! The backend on Linux: the kernel behind [Calls] and [Frames](crate::Frames), and the capture thread.

mod input;
mod kernel;
mod stream;

pub use input::V4l2Input;
pub use stream::V4l2Stream;
