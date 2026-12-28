//! A build without the feature `trace`: no writer, so no trace ever starts.

use egui::Context;
use eventfull_time::Tick;
use eventfull_timeline::trace_panel::TracePanel;

use crate::Settings;

/// Whether this build can trace.
pub(super) const AVAILABLE: bool = false;

/// A trace this build has no writer for.
pub(super) enum Recording {}

impl Recording {
    pub(super) fn start(_settings: &Settings, _ctx: &Context) -> Result<(Self, TracePanel), String> {
        Err("this build has no trace writer".to_owned())
    }

    pub(super) fn failure(&self) -> Option<String> {
        match *self {}
    }

    pub(super) fn status(&self) -> String {
        match *self {}
    }

    pub(super) fn now(&self) -> Tick {
        match *self {}
    }

    pub(super) fn stop(self) -> Result<(), String> {
        match self {}
    }
}
