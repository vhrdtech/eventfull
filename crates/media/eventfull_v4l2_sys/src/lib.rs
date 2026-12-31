//! The unsafe part of eventfull's Video4Linux backend, as small as it can be: calls of a driver over plain bytes, and
//! its frame buffers mapped and lent.
//!
//! [Device] makes the calls of [Call], none of which takes a pointer from its bytes. [Queue] asks the driver for
//! buffers, maps them and lends a filled one at a time as a [Filled], which borrows the queue: its bytes cannot be read
//! after the buffer went back to the driver or was unmapped. A lent buffer is as long as what was mapped, whatever the
//! driver says of the bytes it used.
//!
//! The crate checks only what memory safety needs. What the answers mean, and whether they can be, is
//! `eventfull_camera_v4l2`'s, which has no unsafe code. [layout] has the places of the numbers in the bytes.
//!
//! Empty but for the layouts and numbers outside 64-bit Linux.

mod call;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[expect(unsafe_code, reason = "rustix makes a driver's own calls through an unsafe trait")]
mod device;
#[expect(missing_docs, reason = "the fields are the kernel's, described in linux/videodev2.h")]
pub mod layout;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[expect(unsafe_code, reason = "a driver's buffers are mapped, read in place and unmapped")]
mod queue;

pub use call::{CALL_BYTES_MAX, Call, VIDEO_CAPTURE};
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub use device::Device;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub use queue::{BUFFER_BYTES_MAX, BUFFERS_MAX, BufferBytes, Filled, Queue, Taken};

/// What a wait on a device found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(clippy::exhaustive_structs, reason = "the four answers of a poll")]
pub struct Ready {
    /// A frame can be taken.
    pub frame: bool,
    /// An event can be taken.
    pub event: bool,
    /// The driver has nothing more to give: the device went away, or no buffer is with it.
    pub error: bool,
    /// The other descriptor waited on can be read.
    pub woken: bool,
}
