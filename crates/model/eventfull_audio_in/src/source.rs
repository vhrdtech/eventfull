//! The traits a capture backend implements.

use std::time::Duration;

use exact_units::Index;
use exact_units::units::Channel;

use crate::endpoint::{EndpointOwned, Gain, ProbeOwned, StateOwned};
use crate::format::Format;
use crate::refusal::RefusalOwned;
use crate::stream::{Captured, Period, StreamInfoOwned};
use crate::watch::{Tell, Watching};

/// A capture backend: lists endpoints, probes them, reads their state and opens streams.
///
/// Nothing an exclusive stream delivers is converted: it runs at a format the device takes as it is, or does not open.
/// A shared one gets what the system's sound engine makes of the samples ([crate::Mode]).
pub trait AudioInput {
    /// The stream [AudioInput::open] gives.
    type Stream: CaptureStream;

    /// The backend and its mode, as probes and streams name it.
    fn backend(&self) -> &'static str;

    /// Every capture endpoint, present or not.
    ///
    /// # Errors
    ///
    /// The backend's refusal.
    fn endpoints(&self) -> Result<Vec<EndpointOwned>, RefusalOwned>;

    /// Asks the device format by format what it takes, without opening it.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchEndpoint], or the backend's refusal.
    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned>;

    /// The endpoint's state now, read without changing anything.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchEndpoint], or the backend's refusal.
    fn state(&self, id: &str) -> Result<StateOwned, RefusalOwned>;

    /// Opens an exclusive stream at exactly `format`, stopped.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::FormatRefused] naming what the device takes, [RefusalOwned::InUse], or the backend's refusal.
    fn open(&self, id: &str, format: Format, period: Period) -> Result<Self::Stream, RefusalOwned>;

    /// Opens a shared stream, stopped, at the format the system runs the endpoint at: the device stays free for other
    /// programs. The system may round `period` to its engine's own.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::Unsupported] where the system does not share the endpoint now, [RefusalOwned::InUse] or
    /// [RefusalOwned::Held] while a program has it exclusively, or the backend's refusal.
    fn open_shared(&self, id: &str, period: Period) -> Result<Self::Stream, RefusalOwned> {
        let _ = (id, period);
        Err(RefusalOwned::Unsupported { what: "shared use of the endpoint".to_owned() })
    }

    /// Sets the device's own gain stage to `gain`: on `channel` alone, or the master gain for `None`. The gain lies
    /// within the stage's [crate::VolumeRange]; the device may round it to its step.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::GainOutOfRange], [RefusalOwned::NoSuchChannel], [RefusalOwned::Unsupported] without a gain
    /// stage, [RefusalOwned::WrongState] while a stream runs on a backend that cannot change it then, or the
    /// backend's refusal.
    fn set_gain(&self, id: &str, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        let _ = (id, gain, channel);
        Err(RefusalOwned::Unsupported { what: "setting the device's gain".to_owned() })
    }

    /// Mutes or unmutes the device itself.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::Unsupported] without a mute, [RefusalOwned::WrongState] while a stream runs on a backend that
    /// cannot change it then, or the backend's refusal.
    fn set_mute(&self, id: &str, mute: bool) -> Result<(), RefusalOwned> {
        let _ = (id, mute);
        Err(RefusalOwned::Unsupported { what: "muting the device".to_owned() })
    }

    /// Watches the system for changes of endpoint `id` and its device, calling `tell` for each while the [Watching]
    /// lives: plugged or unplugged, a property, the device or driver, programs on the same device's output.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::Unsupported] for a backend the system tells nothing, or the backend's refusal.
    fn watch(&self, id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
        drop((id, tell));
        Err(RefusalOwned::Unsupported { what: "watching the system for changes".to_owned() })
    }
}

/// An open capture stream: blocks and events in order, until [crate::StopCause] ends it.
pub trait CaptureStream {
    /// The format and period the stream runs at.
    fn info(&self) -> &StreamInfoOwned;

    /// Starts the device.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::WrongState] when it already ran, or the backend's refusal.
    fn start(&mut self) -> Result<(), RefusalOwned>;

    /// Stops the device; blocks already captured still come, then [crate::EventOwned::Stopped].
    ///
    /// # Errors
    ///
    /// The backend's refusal.
    fn stop(&mut self) -> Result<(), RefusalOwned>;

    /// The next block or event, waiting at most `wait`; `None` when nothing came in time.
    ///
    /// A block borrows the stream until the next call.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::WrongState] after [crate::EventOwned::Stopped] was delivered.
    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned>;
}
