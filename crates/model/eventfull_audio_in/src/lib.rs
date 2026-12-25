//! The audio input contract of eventfull: what a capture backend lists, probes, reads and delivers.
//!
//! Data comes as the hardware gives it. A stream runs at a [Format] the device takes exactly as asked, its samples
//! kept in their container with the device's valid bits; a format the device refuses is a [RefusalOwned::FormatRefused]
//! naming every format it takes, never a conversion. Each [Block] carries its device position, performance-counter time
//! and every flag the device set; a start offset of the positions, gaps, host overruns, a device going away and control changes arrive as [Event]s in
//! order with the blocks.
//!
//! The types are wire_weaver's, so a probe, a stream's format and its events can cross to another process and be saved
//! with a run. The crate does no I/O: backends (`eventfull_audio_wasapi`) implement [AudioInput] and [CaptureStream],
//! and share the [ring] from their capture thread and the [Continuity] tracker. Feature `fakes` adds `FakeInput`.

mod api;
mod clock_fit;
mod continuity;
mod endpoint;
#[cfg(feature = "fakes")]
mod fake;
mod format;
mod listen;
mod meter;
mod metering;
mod missing;
mod mode;
mod notice;
mod quirks;
mod recorded;
mod refusal;
mod remote;
pub mod ring;
#[cfg(feature = "serve")]
mod serve;
mod setup;
mod source;
mod stream;
mod take;
mod watch;

pub use api::AudioInputApi;
pub use clock_fit::{ClockEstimate, ClockFit, Line, TRUSTED_PPM};
pub use continuity::Continuity;
pub use endpoint::{
    Clock, ClockOwned, Consent, Controls, DeclaredRange, Direction, Driver, DriverOwned, Effect, EffectOwned, Effects, EffectsOwned,
    Endpoint, EndpointOwned, EngineLevels, Gain, Holder, HolderOwned, Periods, Presence, Probe, ProbeOwned, Quirk, QuirkOwned, SameDevice,
    SameDeviceOwned, Session, SessionOwned, SessionState, State, StateOwned, UsbDevice, UsbId, Volume, VolumeOwned, VolumeRange,
};
#[cfg(feature = "fakes")]
pub use fake::{FakeEndpoint, FakeInput, FakePace, FakeStep, FakeStream, UMC202HD_ID, fake_samples};
pub use format::{CHANNELS_MAX, ChannelMask, Container, Containers, Format, FormatError, Rate, SampleKind};
pub use listen::{Activity, Listening, ListeningOwned, User, UserOwned, users};
pub use meter::{
    CLOCK_POINTS_MAX, ChannelLevel, ClockFitted, ClockPoint, ClockReading, ClockReadingOwned, Counters, CountersOwned, LEVEL_WINDOW, Level,
    Levels, LevelsOwned, Live, LiveOwned, Meter, PEAK_HOLD, Ppm, SILENCE_DBFS,
};
pub use metering::{Metered, Metering};
pub use missing::{Missing, MissingOwned, NoBackend, NoStream};
pub use mode::{Mode, Modes, ModesOwned, Shared, SharedOwned};
pub use notice::{NOTICES_MAX, Notice, NoticeOwned, notices};
pub use quirks::quirks;
pub use recorded::{BlockMark, Source, SourceOwned};
pub use refusal::{Refusal, RefusalOwned};
pub use remote::Remote;
#[cfg(feature = "serve")]
pub use serve::{AudioInputServer, Following, LISTEN_LINGER, Listener, RecordStream};
pub use setup::{CHANNEL_NOTE_MAX, ChannelSetup, ChannelSetupOwned, InputKind, Setup, SetupError, SetupOwned};
pub use source::{AudioInput, CaptureStream};
pub use stream::{
    Block, BlockFlags, BlockOwned, Captured, Event, EventOwned, Period, StopCause, StopCauseOwned, StreamInfo, StreamInfoOwned,
};
pub use take::{TAKE_MARKS_MAX, Take, TakeMark, TakeMarkOwned, TakeOwned};
pub use watch::{ChangeKind, Due, ProbeCause, Probed, SETTLE, Settle, Tell, Watching};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

// SNAPSHOT_BUNDLE, this crate's API bundle from its saved snapshot, which a recording carries so a reader knows its items
// without this crate, and SNAPSHOT_API_HASH, its ApiHash
ww_api::own_snapshot!();

/// This crate and its version, as a type reference to its types names it.
pub const CRATE: ww_version::FullVersion<'static> = ww_api::full_version!();
