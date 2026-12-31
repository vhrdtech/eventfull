//! The camera input contract of eventfull: what a capture backend lists, asks a camera and delivers.
//!
//! Frames come as the camera sends them. A stream runs at exactly the [Format] asked or does not open; nothing is scaled,
//! decoded or converted. Each frame carries a [FrameMark]: the driver's number and time, the arrival and what is wrong
//! with it. Frames lost, dropped or refused, a rate that falls in dim light, a control that changed and the camera going
//! away arrive as [Event]s in order with the frames.
//!
//! Everything a driver answers is untrusted. [follow] judges numbers, times and lengths once for every backend.
//!
//! The types are wire_weaver's: a recording keeps a [Source], the marks and the events, so they change only by the
//! rules of saved data. The crate does no I/O: backends (`eventfull_camera_v4l2`) implement [CameraInput] and
//! [CameraStream] and share the [ring] from their capture thread. Feature `fakes` adds `FakeInput`.

mod camera;
mod control;
#[cfg(feature = "fakes")]
mod fake;
pub mod follow;
mod format;
mod recorded;
mod refusal;
pub mod ring;
mod source;
mod stream;
mod whole;

pub use camera::{
    Access, Camera, CameraOwned, Driver, DriverOwned, Holder, HolderOwned, Listed, ListedOwned, Probe, ProbeOwned, UsbDevice, UsbId,
};
pub use control::{
    Choice, ChoiceOwned, Control, ControlKind, ControlLock, ControlOwned, ControlRange, ControlRangeOwned, ControlSetting,
    ControlSettingOwned, ControlValue, ControlValueOwned,
};
#[cfg(feature = "fakes")]
pub use fake::{EXPOSURE_ID, FakeCamera, FakeInput, FakePace, FakeStep, FakeStream, MAY_SLOW_ID, Reading, read_picture};
pub use format::{
    Ask, Colour, ColourMatrix, ColourRange, ColourSpace, ColourTransfer, Format, FourCc, Interval, IntervalRange, Offer, OfferOwned,
    SIDE_MAX, Side,
};
pub use recorded::{Delay, DelayMethod, FrameMark, Source, SourceOwned, Stored, StoredOwned};
pub use refusal::{Refusal, RefusalOwned};
pub use source::{CameraInput, CameraStream};
pub use stream::{
    Captured, Event, EventOwned, FRAME_MAX, FrameFlags, StampClock, StampPoint, StopCause, StopCauseOwned, StreamInfo, StreamInfoOwned,
};
pub use whole::is_cut;

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

// SNAPSHOT_BUNDLE, this crate's API bundle from its saved snapshot, which a recording carries so a reader knows its items
// without this crate, and SNAPSHOT_API_HASH, its ApiHash
ww_api::own_snapshot!();

/// This crate and its version, as a type reference to its types names it.
pub const CRATE: ww_version::FullVersion<'static> = ww_api::full_version!();
