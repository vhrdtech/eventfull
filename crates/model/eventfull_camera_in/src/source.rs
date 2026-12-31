//! The traits a camera backend implements.

use std::time::Duration;

use crate::camera::{ListedOwned, ProbeOwned};
use crate::control::{ControlSettingOwned, ControlValueOwned};
use crate::format::Ask;
use crate::refusal::RefusalOwned;
use crate::stream::{Captured, StreamInfoOwned};

/// A camera backend: lists cameras, asks one what it offers, sets its controls and opens streams.
///
/// A camera on a desk may see a face or a letter, so what opens one says so: [Self::cameras] never does, every other
/// call may.
pub trait CameraInput {
    /// The stream [CameraInput::open] gives.
    type Stream: CameraStream;

    /// The backend, as probes and streams name it.
    fn backend(&self) -> &'static str;

    /// Every camera, listed from what the system says about it. Opens none.
    ///
    /// # Errors
    ///
    /// The backend's refusal.
    fn cameras(&self) -> Result<Vec<ListedOwned>, RefusalOwned>;

    /// Opens the camera and asks its formats and controls, without starting it: no picture is taken.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchCamera], [RefusalOwned::Denied], or the backend's refusal.
    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned>;

    /// Opens a stream at exactly what `ask` names, stopped.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::FormatRefused] naming what the camera offers, [RefusalOwned::Busy], [RefusalOwned::Denied], or the
    /// backend's refusal.
    fn open(&self, id: &str, ask: Ask) -> Result<Self::Stream, RefusalOwned>;

    /// Opens the camera and sets control `control`; returns what the driver made of it. An open stream of the camera
    /// tells the change as an [crate::EventOwned::ControlChanged].
    ///
    /// # Errors
    ///
    /// [RefusalOwned::ControlRefused], or the backend's refusal.
    fn set_control(&self, id: &str, control: u32, setting: &ControlSettingOwned) -> Result<ControlValueOwned, RefusalOwned>;
}

/// An open camera: frames and events in order, until [crate::StopCause] ends it. Dropping it closes the camera.
pub trait CameraStream {
    /// The format and clock the stream runs at.
    fn info(&self) -> &StreamInfoOwned;

    /// Every control and its setting when the stream was opened.
    fn controls(&self) -> &[ControlValueOwned];

    /// Starts the camera.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoBandwidth], [RefusalOwned::Busy], [RefusalOwned::WrongState] when it already ran, or the
    /// backend's refusal.
    fn start(&mut self) -> Result<(), RefusalOwned>;

    /// Stops the camera; frames already captured still come, then [crate::EventOwned::Stopped].
    ///
    /// # Errors
    ///
    /// The backend's refusal.
    fn stop(&mut self) -> Result<(), RefusalOwned>;

    /// The next frame or event, waiting at most `wait`; `None` when nothing came in time.
    ///
    /// A frame's bytes borrow the stream until the next call.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::WrongState] after [crate::EventOwned::Stopped] was delivered.
    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned>;
}
