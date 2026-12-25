//! Listening to an endpoint before anything is recorded: what its stream serves at the moment ([Activity]), what a listener
//! gets ([Listening]) and which other programs use the device ([User], [users]).

use core::fmt;

use exact_units::Index;
use exact_units::units::Item;
use shrink_wrap::prelude::*;

use crate::endpoint::{Direction, SessionOwned, SessionState, StateOwned};
use crate::mode::Mode;
use crate::stream::{StreamInfo, StreamInfoOwned};

/// What the host has the endpoint's stream open for.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum Activity {
    /// No stream is open.
    #[default]
    Closed,
    /// A stream runs for its levels alone; its samples are read and dropped.
    Listening,
    /// A recording has the stream; listeners read its levels.
    Recording,
}

/// What a listener is told as its stream of readings opens.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Listening<'i> {
    /// The listener's number, for clearing its own held peaks and clipped samples.
    pub listener: Index<Item, u32>,
    /// The stream it listens to: a recording that runs keeps its own format, whatever the listener asked.
    pub stream: StreamInfo<'i>,
}

/// Another program that uses the device now.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct User<'i> {
    /// Its process, or the sound server's; 0 for the system's.
    pub process: u32,
    /// Its name; `None` when it is not known.
    pub name: Option<&'i str>,
    /// The sound server that holds the device for it; `None` for a program that holds the device itself.
    pub through: Option<&'i str>,
    /// Whether it plays through the device or captures from it.
    pub direction: Direction,
}

/// `Audacity`, or `Another program (through pipewire)`.
impl fmt::Display for UserOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name.as_deref().unwrap_or("Another program"))?;
        match &self.through {
            Some(server) => write!(f, " (through {server})"),
            None => Ok(()),
        }
    }
}

/// Process names of the sound servers, which hold a device for other programs.
const SERVERS: [&str; 4] = ["pipewire", "pipewire-pulse", "wireplumber", "pulseaudio"];

/// The other programs that use the device of an endpoint in `state`, as seen from process `own`; empty when it is free.
///
/// Only one that streams counts: a sound server that holds an idle card lets go of it. A program that plays through
/// the same device counts where opening a stream takes the whole device from it: where the system has a reservation
/// and somebody holds it. The programs a sound server names count in place of its session, which the host's own shared
/// stream alone keeps active.
pub fn users(state: &StateOwned, own: u32) -> Vec<UserOwned> {
    let captures = state.sessions.iter().map(|session| (session, Direction::Capture));
    let whole = state.reserved.as_ref().is_some_and(|holder| holder.process != Some(own));
    let others = state.same_device.iter().filter(|_| whole);
    let others = others.flat_map(|other| other.sessions.iter().map(|session| (session, other.direction)));
    let mut found: Vec<UserOwned> = Vec::new();
    for (session, direction) in captures.chain(others) {
        if session.state != SessionState::Active || session.process == own {
            continue;
        }
        let user = user(session, direction);
        let told = user.through.is_some() && direction == Direction::Capture && names_clients(state);
        if !told && !found.contains(&user) {
            found.push(user);
        }
    }
    let server = state.sessions.iter().find(|session| SERVERS.contains(&session.name.as_str()));
    let clients = state.clients.iter().filter(|client| client.state == SessionState::Active && client.process != own);
    for client in clients {
        let client = UserOwned {
            through: server.map(|server| server.name.clone()),
            ..user(client, Direction::Capture)
        };
        if !found.contains(&client) {
            found.push(client);
        }
    }
    found
}

/// Whether the programs behind the sound server are known, so that its own session tells nothing more.
fn names_clients(state: &StateOwned) -> bool {
    !state.clients.is_empty() || state.open == Some(Mode::Shared)
}

fn user(session: &SessionOwned, direction: Direction) -> UserOwned {
    let name = Some(session.name.clone()).filter(|name| !name.is_empty());
    let (through, name) = match name {
        Some(name) if SERVERS.contains(&name.as_str()) => (Some(name), None),
        name => (None, name),
    };
    UserOwned { process: session.process, name, through, direction }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::{Consent, HolderOwned, Presence, SameDeviceOwned};

    const OWN: u32 = 1;

    fn session(process: u32, name: &str, state: SessionState) -> SessionOwned {
        SessionOwned { process, name: name.to_owned(), state }
    }

    fn state(sessions: Vec<SessionOwned>) -> StateOwned {
        StateOwned {
            presence: Presence::Active,
            volume: None,
            mute: None,
            sessions,
            same_device: Vec::new(),
            consent: Consent::Allowed,
            reserved: None,
            open: None,
            clients: Vec::new(),
            engine: None,
        }
    }

    #[test]
    fn only_another_program_that_streams_uses_the_device() {
        let idle = session(7, "wireplumber", SessionState::Inactive);
        let ours = session(OWN, "ours", SessionState::Active);
        assert_eq!(users(&state(vec![idle, ours]), OWN), []);

        let found = users(&state(vec![session(8, "audacity", SessionState::Active)]), OWN);
        assert_eq!(found.iter().map(UserOwned::to_string).collect::<Vec<_>>(), ["audacity"]);
    }

    #[test]
    fn a_program_behind_a_sound_server_has_no_name() {
        let found = users(&state(vec![session(8, "pipewire", SessionState::Active)]), OWN);
        let [user] = found.as_slice() else { panic!("{found:?}") };
        assert_eq!((user.name.as_deref(), user.through.as_deref()), (None, Some("pipewire")));
        assert_eq!(user.to_string(), "Another program (through pipewire)");
    }

    #[test]
    fn programs_the_server_names_count_and_the_host_s_own_shared_stream_does_not() {
        let mut shared = state(vec![session(8, "pipewire", SessionState::Active)]);
        shared.open = Some(Mode::Shared);
        assert_eq!(users(&shared, OWN), [], "the server runs for the host's own stream");

        shared.clients = vec![
            session(OWN, "ours", SessionState::Active),
            session(9, "a call", SessionState::Active),
        ];
        let found = users(&shared, OWN);
        assert_eq!(found.iter().map(UserOwned::to_string).collect::<Vec<_>>(), ["a call (through pipewire)"]);
    }

    #[test]
    fn a_player_counts_where_the_whole_card_is_taken_from_it() {
        let mut playing = state(Vec::new());
        playing.same_device.push(SameDeviceOwned {
            id: "out".to_owned(),
            name: "Speakers".to_owned(),
            direction: Direction::Render,
            shared_rate: None,
            sessions: vec![session(8, "mpv", SessionState::Active)],
        });
        assert_eq!(users(&playing, OWN), [], "an exclusive capture stream leaves the output alone");

        playing.reserved = Some(HolderOwned {
            application: "PipeWire".to_owned(),
            device: String::new(),
            priority: 0,
            process: Some(8),
            process_name: String::new(),
        });
        assert_eq!(users(&playing, OWN).len(), 1, "the reservation is the whole card's");
    }
}
