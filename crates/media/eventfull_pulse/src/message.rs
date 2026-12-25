//! The messages this client sends and reads, over [crate::tag]'s values.
//!
//! What a message holds past the values read here is left alone: a newer server may add to it.

use std::time::Duration;

use crate::error::Error;
use crate::tag::{CHANNELS_MAX, FLOAT32_LE, Properties, Reader, Spec, Writer};

/// The protocol version this client speaks at most.
pub const VERSION: u32 = 35;

/// The oldest version it speaks, of PulseAudio 0.9.11: below it a source has no properties to find its card by.
pub const VERSION_MIN: u32 = 13;

/// Most entries of a list from the server.
pub const ENTRIES_MAX: usize = 1024;

/// Most ports of a source.
const PORTS_MAX: u32 = 256;

/// The volume that passes samples as they are.
pub const VOLUME_NORM: u32 = 0x1_0000;

/// The gain told of a volume of nothing at all, in dB: below what 32 bits resolve.
pub const SILENCE_DB: f32 = -200.0;

/// A command's number in the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command(pub u32);

/// The commands of this client, and what the server sends.
#[expect(missing_docs, reason = "each has the protocol's own name")]
impl Command {
    pub const ERROR: Self = Self(0);
    pub const REPLY: Self = Self(2);
    pub const CREATE_RECORD_STREAM: Self = Self(5);
    pub const AUTH: Self = Self(8);
    pub const SET_CLIENT_NAME: Self = Self(9);
    pub const GET_SERVER_INFO: Self = Self(20);
    pub const GET_SOURCE_INFO: Self = Self(23);
    pub const GET_SOURCE_INFO_LIST: Self = Self(24);
    pub const GET_SOURCE_OUTPUT_INFO_LIST: Self = Self(32);
    pub const SUBSCRIBE: Self = Self(35);
    pub const GET_RECORD_LATENCY: Self = Self(57);
    pub const CORK_RECORD_STREAM: Self = Self(58);
    pub const RECORD_STREAM_KILLED: Self = Self(65);
    pub const SUBSCRIBE_EVENT: Self = Self(66);
    pub const RECORD_STREAM_SUSPENDED: Self = Self(77);
    pub const RECORD_STREAM_MOVED: Self = Self(79);
}

/// The server and its defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Server {
    /// What it calls itself: `pulseaudio`, or `PulseAudio (on PipeWire 1.4.2)`.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The name of the source a program gets that names none.
    pub default_source: Option<String>,
}

impl Server {
    /// Reads the answer to [Command::GET_SERVER_INFO].
    ///
    /// # Errors
    ///
    /// [Error::Malformed], as every reading here.
    pub fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let name = from.string()?.unwrap_or_default();
        let version = from.string()?.unwrap_or_default();
        let (_user, _host) = (from.string()?, from.string()?);
        from.spec()?;
        let _default_sink = from.string()?;
        Ok(Self { name, version, default_source: from.string()? })
    }

    /// Its name, with the version where the name does not hold one.
    pub fn title(&self) -> String {
        if self.version.is_empty() || self.name.contains(' ') {
            self.name.clone()
        } else {
            format!("{} {}", self.name, self.version)
        }
    }
}

/// Something a program can record from: a card's input, or what a card plays (a monitor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Its number, until it goes away.
    pub index: u32, // spirit-level: allow(C0033) the server's number for it, not a count
    /// Its name.
    pub name: String,
    /// Its name for people.
    pub description: String,
    /// How the server runs it.
    pub spec: Spec,
    /// Where its channels are.
    pub map: Vec<u8>,
    /// Each channel's volume; [VOLUME_NORM] passes the samples as they are.
    pub volumes: Vec<u32>,
    /// Whether the server mutes it.
    pub mute: bool,
    /// The sink whose sound it gives; `None` for an input.
    pub monitor_of: Option<u32>,
    /// Its properties.
    pub properties: Properties,
}

impl Source {
    /// Reads one source as a server of protocol `version` sends it.
    ///
    /// # Errors
    ///
    /// [Error::Malformed].
    pub fn read(from: &mut Reader<'_>, version: u32) -> Result<Self, Error> {
        let index = from.u32()?;
        let name = from.string()?.unwrap_or_default();
        let description = from.string()?.unwrap_or_default();
        let (spec, map) = (from.spec()?, from.map()?);
        let _module = from.index()?;
        let (volumes, mute) = (from.volumes()?, from.bool()?);
        let (monitor_of, _monitor_name) = (from.index()?, from.string()?);
        let _latency = from.usec()?;
        let (_driver, _flags) = (from.string()?, from.u32()?);
        let properties = from.properties()?;
        let _configured_latency = from.usec()?;
        if version >= 15 {
            // The state is a number of its own: PipeWire sends some the protocol does not name.
            let (_base, _state, _steps, _card) = (from.volume()?, from.u32()?, from.u32()?, from.index()?);
        }
        if version >= 16 {
            ports(from, version)?;
        }
        if version >= 22 {
            for _ in 0..from.u8()? {
                from.format()?;
            }
        }
        Ok(Self {
            index,
            name,
            description,
            spec,
            map,
            volumes,
            mute,
            monitor_of,
            properties,
        })
    }

    /// The gain the server applies to its loudest channel, in dB.
    pub fn gain_db(&self) -> f32 {
        gain_db(self.volumes.iter().copied().max().unwrap_or(VOLUME_NORM))
    }
}

/// A source's ports and the one in use, which only stand before what follows.
fn ports(from: &mut Reader<'_>, version: u32) -> Result<(), Error> {
    let ports = from.u32()?;
    if ports > PORTS_MAX {
        return Err(Error::Malformed { what: "a source of more ports than any has" });
    }
    for _ in 0..ports {
        let (_name, _description, _priority) = (from.string()?, from.string()?, from.u32()?);
        if version >= 24 {
            let _available = from.u32()?;
        }
        if version >= 34 {
            let (_group, _kind) = (from.string()?, from.u32()?);
        }
    }
    from.string().map(drop)
}

/// The gain of `volume` in dB, on the server's cubic scale; [SILENCE_DB] at least.
pub fn gain_db(volume: u32) -> f32 {
    let part = f64::from(volume) / f64::from(VOLUME_NORM);
    if part > 0.0 {
        ((60.0 * part.log10()) as f32).max(SILENCE_DB)
    } else {
        SILENCE_DB
    }
}

/// A program's stream that records from a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorder {
    /// The number of the source; `None` for a stream that has none now, such as a filter's.
    pub source: Option<u32>, // spirit-level: allow(C0033) the server's number for it, not a count
    /// Whether the program paused it.
    pub paused: bool,
    /// Its properties, the program's among them.
    pub properties: Properties,
}

impl Recorder {
    /// Reads one stream as a server of protocol `version` sends it.
    ///
    /// # Errors
    ///
    /// [Error::Malformed].
    pub fn read(from: &mut Reader<'_>, version: u32) -> Result<Self, Error> {
        let (_index, _name, _module, _client) = (from.u32()?, from.string()?, from.index()?, from.index()?);
        let source = from.index()?;
        let (_spec, _map) = (from.spec()?, from.map()?);
        let (_buffered, _latency) = (from.usec()?, from.usec()?);
        let (_resampler, _driver) = (from.string()?, from.string()?);
        let properties = from.properties()?;
        let paused = version >= 19 && from.bool()?;
        if version >= 22 {
            from.volumes()?;
            let (_mute, _has_volume, _writable) = (from.bool()?, from.bool()?, from.bool()?);
            from.format()?;
        }
        Ok(Self { source, paused, properties })
    }

    /// The program's process, where the server knows it.
    pub fn process(&self) -> Option<u32> {
        self.properties.number("application.process.id")
    }

    /// The program's name; empty where the server does not know it, as for its own filters.
    pub fn program(&self) -> &str {
        let name = self.properties.get("application.name");
        name.or_else(|| self.properties.get("application.process.binary")).unwrap_or_default()
    }
}

/// Reads entries with `read` to the message's end.
///
/// # Errors
///
/// [Error::Malformed], also for more than [ENTRIES_MAX] of them.
pub fn list<T>(from: &mut Reader<'_>, mut read: impl FnMut(&mut Reader<'_>) -> Result<T, Error>) -> Result<Vec<T>, Error> {
    let mut found = Vec::new();
    while !from.is_empty() {
        if found.len() >= ENTRIES_MAX {
            return Err(Error::Malformed { what: "a list longer than any is" });
        }
        found.push(read(from)?);
    }
    Ok(found)
}

/// The record stream asked for: 32-bit float samples at a source's own rate and channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The number of the source.
    pub source: u32, // spirit-level: allow(C0033) the server's number for it, not a count
    /// Its rate.
    pub rate: u32, // spirit-level: allow(C0033) the protocol's own number, as in Spec
    /// Where its channels are, one entry each.
    pub map: Vec<u8>,
    /// Bytes the server sends at a time.
    pub fragment: u32, // spirit-level: allow(C0033) the protocol's own number, given its unit by the caller
    /// The stream's name for people.
    pub name: String,
}

impl Record {
    /// How the stream's samples are laid out.
    pub fn spec(&self) -> Spec {
        let channels = u8::try_from(self.map.len()).unwrap_or(CHANNELS_MAX).min(CHANNELS_MAX);
        Spec { format: FLOAT32_LE, channels, rate: self.rate }
    }

    /// Writes the arguments of [Command::CREATE_RECORD_STREAM] for a server of protocol `version`: the stream starts
    /// paused, stays with its source, and is never remixed.
    pub fn write(&self, to: &mut Writer, version: u32) {
        let spec = self.spec();
        to.spec(spec).map(&self.map);
        to.index(Some(self.source)).string(None);
        let (longest, paused) = (u32::MAX, true);
        to.u32(longest).bool(paused).u32(self.fragment);
        let (no_remap, no_remix, fix_format, fix_rate, fix_channels) = (true, true, false, false, false);
        to.bool(no_remap).bool(no_remix).bool(fix_format).bool(fix_rate).bool(fix_channels);
        let (no_move, variable_rate, peak_detect, adjust_latency) = (true, false, false, true);
        to.bool(no_move).bool(variable_rate).bool(peak_detect).bool(adjust_latency);
        to.properties([("media.name", self.name.as_str())]).index(None);
        if version >= 14 {
            let early_requests = false;
            to.bool(early_requests);
        }
        if version >= 15 {
            let (lets_suspend, fails_on_suspend) = (false, false);
            to.bool(lets_suspend).bool(fails_on_suspend);
        }
        if version >= 22 {
            let formats = 0;
            to.u8(formats).volumes(&vec![VOLUME_NORM; usize::from(spec.channels)]);
            let (mute, sets_volume, sets_mute, relative_volume, passthrough) = (false, false, false, false, false);
            to.bool(mute).bool(sets_volume).bool(sets_mute).bool(relative_volume).bool(passthrough);
        }
    }
}

/// A record stream as the server made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recording {
    /// The channel its samples come on.
    pub channel: u32, // spirit-level: allow(C0033) the server's number for the stream, not a count
    /// Most bytes the server keeps for a slow reader.
    pub buffer: u32, // spirit-level: allow(C0033) the protocol's own number, given its unit by the caller
    /// Bytes the server sends at a time.
    pub fragment: u32, // spirit-level: allow(C0033) the protocol's own number, given its unit by the caller
    /// How its samples are laid out.
    pub spec: Spec,
}

impl Recording {
    /// Reads the answer to [Command::CREATE_RECORD_STREAM].
    ///
    /// # Errors
    ///
    /// [Error::Malformed].
    pub fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let (channel, _index) = (from.u32()?, from.u32()?);
        let (buffer, fragment) = (from.u32()?, from.u32()?);
        Ok(Self { channel, buffer, fragment, spec: from.spec()? })
    }
}

/// Reads the answer to [Command::GET_RECORD_LATENCY]: how long a sample takes from the device to the stream.
///
/// # Errors
///
/// [Error::Malformed].
pub fn delay(from: &mut Reader<'_>) -> Result<Duration, Error> {
    let (_monitor, source, _playing) = (from.usec()?, from.usec()?, from.bool()?);
    let (_asked, _answered) = (from.time()?, from.time()?);
    let (_written, _read) = (from.s64()?, from.s64()?);
    Ok(Duration::from_micros(source.get()))
}

/// Something the server tells unasked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A source changed: its volume, its mute, or how it runs.
    SourceChanged {
        /// Its number.
        index: u32, // spirit-level: allow(C0033) the server's number for it, not a count
    },
    /// A source went away.
    SourceGone {
        /// Its number.
        index: u32, // spirit-level: allow(C0033) the server's number for it, not a count
    },
    /// The server ended a stream: its source went away, or somebody asked it to.
    StreamKilled {
        /// Its channel.
        channel: u32, // spirit-level: allow(C0033) the server's number for the stream, not a count
    },
    /// A stream records from another source now, though this client asks that it does not.
    StreamMoved {
        /// Its channel.
        channel: u32, // spirit-level: allow(C0033) the server's number for the stream, not a count
    },
    /// Something this client has no use for.
    Other,
}

/// What a subscription asks for: changes of sources.
pub const SUBSCRIBE_SOURCES: u32 = 0x2;

const FACILITY: u32 = 0x0F;
const FACILITY_SOURCE: u32 = 1;
const CHANGE: u32 = 0x30;
const CHANGE_CHANGED: u32 = 0x10;
const CHANGE_GONE: u32 = 0x20;

/// A control message's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The answer to the request of that number.
    Reply(RequestId),
    /// The request of that number was refused, with the protocol's code.
    Refused(RequestId, u32),
    /// Something told unasked.
    Event(Event),
}

/// Reads a control message's kind; an answer's values follow it.
///
/// # Errors
///
/// [Error::Malformed].
pub fn kind(from: &mut Reader<'_>) -> Result<Kind, Error> {
    let command = Command(from.u32()?);
    let number = from.u32()?;
    Ok(match command {
        Command::REPLY => Kind::Reply(RequestId(number)),
        Command::ERROR => Kind::Refused(RequestId(number), from.u32()?),
        Command::SUBSCRIBE_EVENT => {
            let (what, index) = (from.u32()?, from.u32()?);
            Kind::Event(match (what & FACILITY, what & CHANGE) {
                (FACILITY_SOURCE, CHANGE_CHANGED) => Event::SourceChanged { index },
                (FACILITY_SOURCE, CHANGE_GONE) => Event::SourceGone { index },
                _ => Event::Other,
            })
        }
        Command::RECORD_STREAM_KILLED => Kind::Event(Event::StreamKilled { channel: from.u32()? }),
        Command::RECORD_STREAM_MOVED => Kind::Event(Event::StreamMoved { channel: from.u32()? }),
        _ => Kind::Event(Event::Other),
    })
}

/// A request as its answer names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestId(pub(crate) u32);

/// A control message: `command` as request `number` with the arguments `write` gives it.
pub fn request(command: Command, number: u32, write: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut message = Writer::default();
    message.u32(command.0).u32(number);
    write(&mut message);
    message.into_bytes()
}
