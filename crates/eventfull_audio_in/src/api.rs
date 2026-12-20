//! One capture endpoint as a wire_weaver API: what a host mounts as a device, its generic view and its agents read and
//! set through the host's gate.
//!
//! The settings a recording takes (format, period, the hardware's setup) live with the served endpoint, so every
//! client sees the same. Feature `serve` adds [AudioInputServer](crate::AudioInputServer), which serves it over any
//! [AudioInput](crate::AudioInput).

use ww_api::prelude::*;

use crate::endpoint::{Endpoint, Probe, State};
use crate::format::Format;
use crate::notice::{NOTICES_MAX, Notice};
use crate::refusal::Refusal;
use crate::setup::Setup;
use crate::stream::Period;

/// One capture endpoint of a sound card: its probe, state and notices, and the settings a recording of it takes.
#[ww_api_root]
#[effect(read)]
pub trait AudioInputApi {
    /// The endpoint: its name, device, USB ids, driver and presence.
    fn endpoint() -> Result<Endpoint<'i>, Refusal<'i>>;
    /// What the device takes, each format asked as it is, and what it offers besides; opens no stream.
    fn probe() -> Result<Probe<'i>, Refusal<'i>>;
    /// The endpoint's state now: presence, level, mute, who holds it and the same device's other endpoints.
    fn state() -> Result<State<'i>, Refusal<'i>>;
    /// What the person must know before a recording at the format set: the level, mute, who holds it, privacy and the
    /// same device's rates; then what the recording told since it started: gaps, overruns, stalls, level changes.
    fn notices() -> Result<MaxLen<RefVec<'i, Notice<'i>>, NOTICES_MAX>, Refusal<'i>>;
    /// The format a recording asks for, exactly as the device is to deliver it; `None` until one is set.
    #[effect(edit)]
    property!(rw format: Option<Format>);
    /// The period a recording asks for.
    #[effect(edit)]
    property!(rw period: Period);
    /// How the person set up the inputs on the hardware, kept with each recording.
    #[effect(edit)]
    property!(rw setup: Setup<'i>);
}

ww_api::api_error!(Refusal<'i>);
