//! What a person must know about a source before and while it records: anything that makes the samples other than the
//! hardware gives them, or keeps a recording from starting. Never silent: each check and each such event gives one.

use core::fmt;

use shrink_wrap::prelude::*;

use crate::endpoint::{
    Consent, EngineLevels, Gain, Holder, HolderOwned, Presence, ProbeOwned, SameDevice, SameDeviceOwned, Session, SessionOwned,
    SessionState, StateOwned,
};
use crate::format::{Format, Rate};
use crate::mode::{Mode, Shared, SharedOwned};
use crate::stream::{Event, EventOwned, StopCauseOwned};
use crate::watch::ChangeKind;

/// Most notices one check gives: one per kind, and one per other endpoint of the same device up to the rest.
pub const NOTICES_MAX: usize = 32;

/// Something about a source the person must know.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Notice<'i> {
    /// The endpoint is not there or not usable.
    Absent {
        /// What it is instead.
        presence: Presence,
    },
    /// The device's gain stage is not at 0 dB: the samples are scaled.
    Gain {
        /// Its master gain.
        master: Gain,
        /// Whether the device does the gain itself; else the system scales in software, which an exclusive stream
        /// bypasses.
        hardware: bool,
    },
    /// The device is muted: the samples may be zeros.
    Muted,
    /// Other programs hold the endpoint: an exclusive stream is refused until they let go. A stream of this process
    /// does not count.
    Held {
        /// Their sessions.
        sessions: RefVec<'i, Session<'i>>,
    },
    /// The system's privacy setting denies desktop programs the microphone: streams fail or deliver silence.
    ConsentDenied,
    /// The backend cannot read the privacy setting.
    ConsentUnreadable,
    /// Another endpoint of the same device is held at another rate, which can keep the device from taking `rate`.
    SameDevice {
        /// The other endpoint.
        other: SameDevice<'i>,
        /// The rate asked.
        rate: Rate,
    },
    /// The device did not take the format when probed: a stream at it is refused.
    NotTaken {
        /// The format asked.
        format: Format,
    },
    /// Something happened to a running stream that the person must know: a gap, an overrun, a stall, a change of the
    /// gain stage or mute, lost events, or a stop the caller did not ask for.
    Stream {
        /// What happened.
        event: Event<'i>,
    },
    /// The system changed the endpoint while a stream of it is open: it is probed again once the stream closes.
    #[since = "w2.1"]
    Changed {
        /// What the system told.
        kind: ChangeKind,
    },
    /// Another program holds the device's reservation: a recording asks it to let go, and gives the device back after.
    #[since = "w2.4"]
    Reserved {
        /// Who holds it.
        holder: Holder<'i>,
    },
    /// The recording is set to share the device with other programs: its samples are not exact.
    #[since = "w2.7"]
    Shared {
        /// The engine that shares it, and the format it runs at.
        engine: Shared<'i>,
    },
    /// The system's sound engine changes the samples of a shared recording: it applies a gain, or mutes them.
    #[since = "w2.7"]
    Engine {
        /// Its gain and mute.
        levels: EngineLevels,
    },
    /// The endpoint does not offer the mode the recording is set to: it is refused.
    #[since = "w2.7"]
    NotOffered {
        /// The mode asked.
        mode: Mode,
    },
}

impl NoticeOwned {
    /// Whether a recording cannot start while it holds.
    pub fn blocks(&self) -> bool {
        matches!(
            self,
            Self::Absent { .. } | Self::Held { .. } | Self::ConsentDenied | Self::NotTaken { .. } | Self::NotOffered { .. }
        )
    }

    /// The notice an event of a running stream gives; `None` for an event that changes nothing for the person (the
    /// start, the start offset, a stop the caller asked for).
    pub fn of_event(event: &EventOwned) -> Option<Self> {
        let tells = match event {
            EventOwned::Started { .. } | EventOwned::StartOffset { .. } | EventOwned::Unknown(_) => false,
            EventOwned::Stopped { cause } => *cause != StopCauseOwned::Caller,
            EventOwned::Discontinuity { .. }
            | EventOwned::Overrun { .. }
            | EventOwned::Stalled { .. }
            | EventOwned::StateChanged { .. }
            | EventOwned::EventsLost { .. }
            | EventOwned::Padding { .. } => true,
        };
        tells.then(|| Self::Stream { event: event.clone() })
    }
}

/// What the person must know before a recording of the endpoint `probe` describes, in `state`.
///
/// The recording runs in `mode` at `format`; `None` asks for no format, so the rate checks are left out. A shared recording runs at the system's format, so
/// `format` and who else uses the device do not matter to it. At most [NOTICES_MAX].
pub fn notices(probe: &ProbeOwned, state: &StateOwned, mode: Mode, format: Option<&Format>) -> Vec<NoticeOwned> {
    let mut found = Vec::new();
    levels(Some(probe), state, &mut found);
    consent(state, &mut found);
    if !probe.endpoint.offers(mode) {
        found.push(NoticeOwned::NotOffered { mode });
    }
    if mode == Mode::Shared {
        shared(probe.endpoint.shared(), state, &mut found);
    } else {
        exclusive(probe, state, format, &mut found);
    }
    found.truncate(NOTICES_MAX);
    found
}

/// [notices] of a shared recording of `endpoint` whose device was not probed: the system's engine opens the device, so
/// nothing of a probe is needed. The device's own gain is left out, as only a probe tells whether it is hardware.
#[cfg(feature = "serve")]
pub(crate) fn unprobed(endpoint: &crate::endpoint::EndpointOwned, state: &StateOwned) -> Vec<NoticeOwned> {
    let mut found = Vec::new();
    levels(None, state, &mut found);
    consent(state, &mut found);
    if !endpoint.offers(Mode::Shared) {
        found.push(NoticeOwned::NotOffered { mode: Mode::Shared });
    }
    shared(endpoint.shared(), state, &mut found);
    found.truncate(NOTICES_MAX);
    found
}

/// The notice of the user's consent, where it is not given or cannot be read.
fn consent(state: &StateOwned, found: &mut Vec<NoticeOwned>) {
    match state.consent {
        Consent::Allowed => {}
        Consent::Denied => found.push(NoticeOwned::ConsentDenied),
        Consent::Unreadable | Consent::Unknown(_) => found.push(NoticeOwned::ConsentUnreadable),
    }
}

/// The notices of the device's presence, gain stage and mute, which hold in every mode.
fn levels(probe: Option<&ProbeOwned>, state: &StateOwned, found: &mut Vec<NoticeOwned>) {
    if state.presence != Presence::Active {
        found.push(NoticeOwned::Absent { presence: state.presence });
    }
    if let (Some(volume), Some(probe)) = (&state.volume, probe)
        && volume.master.get() != 0.0
    {
        let hardware = probe.controls.volume.is_some_and(|range| range.hardware);
        found.push(NoticeOwned::Gain { master: volume.master, hardware });
    }
    if state.mute == Some(true) {
        found.push(NoticeOwned::Muted);
    }
}

/// The notices of a shared recording: what the engine does to the samples.
fn shared(engine: Option<&SharedOwned>, state: &StateOwned, found: &mut Vec<NoticeOwned>) {
    if let Some(engine) = engine {
        found.push(NoticeOwned::Shared { engine: engine.clone() });
    }
    if let Some(levels) = state.engine.filter(|levels| levels.mute || levels.gain.get() != 0.0) {
        found.push(NoticeOwned::Engine { levels });
    }
}

/// The notices of an exclusive recording: who else has the device, and whether it takes the format.
fn exclusive(probe: &ProbeOwned, state: &StateOwned, format: Option<&Format>, found: &mut Vec<NoticeOwned>) {
    let own = own_process();
    if let Some(holder) = state.reserved.as_ref().filter(|holder| own.is_none() || holder.process != own) {
        found.push(NoticeOwned::Reserved { holder: holder.clone() });
    }
    // The reservation's holder lets go when a stream opens; only other programs keep it from opening.
    let yields = |s: &SessionOwned| state.reserved.as_ref().is_some_and(|holder| holder.process == Some(s.process));
    let others = state.sessions.iter().filter(|s| Some(s.process) != own);
    let holding: Vec<SessionOwned> = others.filter(|s| holds(s) && !yields(s)).cloned().collect();
    if !holding.is_empty() {
        found.push(NoticeOwned::Held { sessions: holding });
    }
    if let Some(format) = format {
        if !probe.formats.contains(format) {
            found.push(NoticeOwned::NotTaken { format: *format });
        }
        let blocking = state.same_device.iter().filter(|other| other.blocks(format.rate));
        found.extend(blocking.map(|other| NoticeOwned::SameDevice { other: other.clone(), rate: format.rate }));
    }
}

/// This process, whose own stream of the endpoint is no other program's; `None` in the browser, which has none.
fn own_process() -> Option<u32> {
    (!cfg!(target_arch = "wasm32")).then(std::process::id)
}

/// Whether a session of another program holds the endpoint: it streams, or keeps a stream open. The system's own
/// session, always open, does not count until it streams.
fn holds(session: &SessionOwned) -> bool {
    session.state == SessionState::Active || (session.state == SessionState::Inactive && session.process != 0)
}

impl fmt::Display for NoticeOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent { presence } => absent(f, *presence),
            Self::Gain { master, hardware } => {
                let by = if *hardware { "the device" } else { "the system, in software" };
                write!(f, "the device's gain is {} dB, not 0 dB: {by} scales the samples", master.get())
            }
            Self::Muted => write!(f, "the device is muted"),
            Self::Held { sessions } => held(f, sessions),
            Self::ConsentDenied => {
                write!(f, "the system denies this program the microphone: a privacy setting or the device's permissions")
            }
            Self::ConsentUnreadable => write!(f, "the privacy setting for the microphone cannot be read"),
            Self::SameDevice { other, rate } => {
                write!(f, "{other}, so the device may refuse {} Hz until it stops", rate.get())
            }
            Self::NotTaken { format } => write!(f, "the device does not take {format}"),
            Self::Stream { event } => stream(f, event),
            Self::Changed { kind } => write!(f, "the system told that {kind} while the stream runs; it is probed again once it stops"),
            Self::Reserved { holder } => {
                write!(f, "{holder} holds the device; a recording asks it to let go and gives the device back after")
            }
            Self::Shared { engine } => write!(
                f,
                "the recording shares the device through {}, which runs it at {} Hz and may resample and mix gain: the samples are not exact",
                engine.engine,
                engine.format.rate.get()
            ),
            Self::Engine { levels } if levels.mute => {
                write!(f, "the device is muted in the system's sound settings: a shared stream of it is silent")
            }
            Self::Engine { levels } => {
                write!(f, "the system's sound engine applies a gain of {:.1} dB to the shared samples", levels.gain.get())
            }
            Self::NotOffered { mode: Mode::Shared } => {
                write!(f, "the system does not share the device now, so a shared recording cannot start")
            }
            Self::NotOffered { mode } => write!(f, "the endpoint offers no {mode} use"),
            Self::Unknown(_) => write!(f, "a notice of a newer wire revision than this build knows"),
        }
    }
}

fn absent(f: &mut fmt::Formatter<'_>, presence: Presence) -> fmt::Result {
    f.write_str(match presence {
        Presence::Active => "the endpoint is present",
        Presence::Disabled => "the endpoint is turned off in the sound settings",
        Presence::NotPresent => "the device is not connected",
        Presence::Unplugged => "nothing is plugged into the endpoint's jack",
        Presence::Unknown(_) => "the endpoint is in a state of a newer wire revision",
    })
}

fn held(f: &mut fmt::Formatter<'_>, sessions: &[SessionOwned]) -> fmt::Result {
    write!(f, "other programs hold the endpoint, so it cannot be opened exclusively:")?;
    for (i, session) in sessions.iter().enumerate() {
        let name = if session.name.is_empty() {
            "a program"
        } else {
            session.name.as_str()
        };
        write!(f, "{} {name} (process {})", if i == 0 { "" } else { "," }, session.process)?;
    }
    Ok(())
}

fn stream(f: &mut fmt::Formatter<'_>, event: &EventOwned) -> fmt::Result {
    match event {
        EventOwned::Discontinuity { at, lost, flagged } => {
            let by = if *flagged { ", flagged by the device" } else { "" };
            match lost {
                Some(lost) => write!(f, "{} frames lost before frame {}{by}", lost.get(), at.get()),
                None => write!(f, "frames lost before frame {}, how many unknown{by}", at.get()),
            }
        }
        EventOwned::Overrun { at, frames } => {
            write!(f, "the host fell behind and dropped {} frames from frame {}", frames.get(), at.get())
        }
        EventOwned::Stalled { waited } => write!(f, "the device delivered nothing for {} ms", waited.get() / 1_000_000),
        EventOwned::StateChanged { volume, mute } => {
            let mute = if *mute { ", muted" } else { "" };
            write!(f, "the device's gain changed to {} dB{mute}", volume.master.get())
        }
        EventOwned::EventsLost { count } => write!(f, "{} events of the stream were lost", count.get()),
        EventOwned::Padding { at, samples } => write!(
            f,
            "{} samples of the block at frame {} had bits set below their valid ones; they are stored without them",
            samples.get(),
            at.get()
        ),
        EventOwned::Stopped { cause } => stopped(f, cause),
        EventOwned::Started { .. } | EventOwned::StartOffset { .. } => write!(f, "the stream started"),
        EventOwned::Unknown(_) => write!(f, "an event of a newer wire revision than this build knows"),
    }
}

fn stopped(f: &mut fmt::Formatter<'_>, cause: &StopCauseOwned) -> fmt::Result {
    match cause {
        StopCauseOwned::Caller => write!(f, "the stream stopped"),
        StopCauseOwned::DeviceGone => write!(f, "the stream stopped: the device went away"),
        StopCauseOwned::Invalidated { code } => write!(f, "the stream stopped: the system took it away ({code:#010x})"),
        StopCauseOwned::Failed { call, code } => write!(f, "the stream stopped: {call} failed ({code:#010x})"),
        StopCauseOwned::Unknown(_) => write!(f, "the stream stopped for a cause of a newer wire revision"),
    }
}
