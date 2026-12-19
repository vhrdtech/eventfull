//! The traits a capture backend implements.

use std::time::Duration;

use crate::endpoint::{EndpointOwned, ProbeOwned, StateOwned};
use crate::format::Format;
use crate::refusal::RefusalOwned;
use crate::stream::{Captured, Period, StreamInfoOwned};

/// A capture backend: lists endpoints, probes them, reads their state and opens streams.
///
/// Nothing a backend delivers is converted: a stream runs at a format the device takes as it is, or does not open.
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

    /// Opens a stream at exactly `format`, stopped.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::FormatRefused] naming what the device takes, [RefusalOwned::InUse], or the backend's refusal.
    fn open(&self, id: &str, format: Format, period: Period) -> Result<Self::Stream, RefusalOwned>;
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
