//! One capture endpoint as a wire_weaver API: what a host mounts as a device, its generic view and its agents read and
//! set through the host's gate.
//!
//! The settings a recording takes (format, period, the hardware's setup) live with the served endpoint, so every
//! client sees the same. Feature `serve` adds [AudioInputServer](crate::AudioInputServer), which serves it over any
//! [AudioInput](crate::AudioInput).

use ww_api::prelude::*;

use exact_units::Index;
use exact_units::units::{Channel, Item};

use crate::endpoint::{Endpoint, Gain, Probe, State};
use crate::format::Format;
use crate::listen::{Activity, Listening, User};
use crate::meter::{ClockReading, Counters, Levels, Live};
use crate::mode::Mode;
use crate::notice::{NOTICES_MAX, Notice};
use crate::refusal::Refusal;
use crate::setup::Setup;
use crate::stream::Period;
use crate::take::Take;
use crate::watch::Probed;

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
    /// Sets the device's own gain stage: on `channel` alone (from 0), or the master gain for `None`. Refused outside
    /// the probe's volume range, or while a stream runs on a backend that cannot change it then.
    #[effect(actuate)]
    #[since = "w2.1"]
    fn set_device_gain(gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), Refusal<'i>>;
    /// Mutes or unmutes the device itself.
    #[effect(actuate)]
    #[since = "w2.1"]
    fn set_mute(mute: bool) -> Result<(), Refusal<'i>>;
    /// Probes the device again and keeps the new probe in place of the old: a driver updated, a card set to another
    /// mode. Refused while a stream of the endpoint is open.
    #[effect(actuate)]
    #[since = "w2.1"]
    fn reprobe() -> Result<Probe<'i>, Refusal<'i>>;
    /// Peak and RMS per channel over the last window and the peak held, computed from the samples as the stream is
    /// read; `None` before a window of the first stream ended.
    #[since = "w2.1"]
    fn levels() -> Result<Option<Levels<'i>>, Refusal<'i>>;
    /// What happened to the last stream (gaps, overruns, stalls, flags) and where it stands; `None` before one opened.
    #[since = "w2.1"]
    fn counters() -> Result<Option<Counters<'i>>, Refusal<'i>>;
    /// The device clock against the host's over the last stream, from the fit its recording maps by; `None` before
    /// one opened.
    #[since = "w2.1"]
    fn clock() -> Result<Option<ClockReading<'i>>, Refusal<'i>>;
    /// Levels, counters and the clock fit at each window while a stream runs.
    #[since = "w2.1"]
    stream!(live: Live<'i>);
    /// When and why the kept probe was taken: first read, asked again, or a change the system told; `None` before
    /// the first probe.
    #[since = "w2.1"]
    fn probed() -> Result<Option<Probed>, Refusal<'i>>;
    /// The recording of the endpoint that runs, or the last one: its number, length, size in the project and marks;
    /// `None` before the host recorded one.
    #[since = "w2.2"]
    fn take() -> Result<Option<Take<'i>>, Refusal<'i>>;
    /// Listens to the endpoint, with nothing recorded: opens its stream, or joins the one that runs, and sends the
    /// readings of each window with the listener's own held peaks and clipped samples. Ends when the client closes it
    /// or the stream ends by itself, whose cause the last reading's counters name.
    ///
    /// A stream that listens already is opened again at another `format`; a recording keeps its own, which the answer
    /// tells. The device is taken from another program only with `take_over`; without it the open is refused and the
    /// refusal names the programs.
    #[effect(actuate)]
    #[since = "w2.6"]
    #[stream(Live<'i>)]
    fn listen(format: Format, period: Period, take_over: bool) -> Result<Listening<'i>, Refusal<'i>>;
    /// Starts the held peaks and clipped samples of one listener anew; everyone else's and the recording's stay.
    #[effect(edit)]
    #[since = "w2.6"]
    fn clear(listener: Index<Item, u32>) -> Result<(), Refusal<'i>>;
    /// Whether the endpoint's stream is closed, runs for listeners alone or is recorded.
    #[since = "w2.6"]
    fn activity() -> Result<Activity, Refusal<'i>>;
    /// What the stream is open for: as it is now, then at each change.
    #[since = "w2.6"]
    stream!(activity_changes: Activity);
    /// The other programs that use the device now; empty when it is free.
    #[since = "w2.6"]
    fn in_use() -> Result<RefVec<'i, User<'i>>, Refusal<'i>>;
    /// How a recording uses the device: exclusive, with exact samples at the format set, or shared, at the format the
    /// system runs the endpoint at ([Mode::Shared] says what that costs).
    #[effect(edit)]
    #[since = "w2.7"]
    property!(rw mode: Mode);
    /// Listens to the endpoint through the system's sound engine, as [Self::listen] does with the device to itself:
    /// nothing is taken from another program. A recording that runs keeps its own mode, which the answer tells.
    #[effect(actuate)]
    #[since = "w2.7"]
    #[stream(Live<'i>)]
    fn listen_shared() -> Result<Listening<'i>, Refusal<'i>>;
}

ww_api::api_error!(Refusal<'i>);
