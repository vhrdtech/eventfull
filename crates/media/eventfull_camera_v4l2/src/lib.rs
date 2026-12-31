//! Video4Linux capture behind eventfull's camera input contract (64-bit Linux; elsewhere only the parts that read a
//! driver's answers).
//!
//! `V4l2Input` lists cameras from sysfs and udev's notes: no device is opened for that. Every other call opens the
//! camera. A probe asks its formats, sizes, intervals and controls and never starts it. A stream is set to exactly the
//! format asked, or refused with what the driver would set; it captures on its own thread from mapped buffers into
//! `eventfull_camera_in`'s bounded ring.
//!
//! All a driver answers is untrusted: every list has a named limit ([FORMATS_MAX], [SIZES_MAX], [OFFERS_MAX],
//! [INTERVALS_MAX], [CONTROLS_MAX], [CHOICES_MAX]), every size, length and time is checked, and what cannot be is left
//! out with a note, or refused. The unsafe code is `eventfull_v4l2_sys`'s; this crate has none.
//!
//! The parts above the kernel are generic over [Calls] and [Frames], so tests give them written answers (`Recorded`,
//! feature `fakes`) and never need a camera.

mod capture;
mod colour;
mod controls;
mod driver;
#[cfg(feature = "fakes")]
pub mod fuzz;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod linux;
mod notes;
mod offers;
mod open;
#[cfg(feature = "fakes")]
mod recorded;
mod reply;
mod system;

pub use capture::{capture, listen, stamps};
pub use controls::{CHOICES_MAX, CONTROLS_MAX, set_control};
pub use driver::{Calls, Errno, Frames, Took};
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub use linux::{V4l2Input, V4l2Stream};
pub use offers::{FORMATS_MAX, INTERVALS_MAX, OFFERS_MAX, SIZES_MAX};
pub use open::{Set, probe, set};
#[cfg(feature = "fakes")]
pub use recorded::Recorded;
pub use system::{Found, Roots, cameras, holders, listed};

/// The backend's name.
pub const BACKEND: &str = "v4l2";
