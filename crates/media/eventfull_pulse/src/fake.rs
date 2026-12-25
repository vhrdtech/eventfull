//! [FakeServer]: a sound server over socket pairs, for tests. It answers this client's requests from the sources and
//! streams a test gave it, sends samples when told to, and misbehaves on demand.

use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use exact_units::{Micros, Secs};

use crate::frame::{HEADER_BYTES, Header};
use crate::message::{Command, Recorder, Source, VERSION, VOLUME_NORM, request};
use crate::tag::{FLOAT32_LE, Properties, Reader, Spec, Writer};

/// The answer a test gives in place of the server's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// These bytes as they are, header and all.
    Raw(Vec<u8>),
    /// A refusal with this code.
    Refused(u32),
    /// The connection closes.
    HangUp,
}

/// One client's connection.
struct Connection {
    socket: UnixStream,
    /// The source of its stream, once it made one, and whether that runs.
    stream: Option<(u32, bool)>,
}

#[derive(Default)]
struct State {
    name: String,
    default_source: Option<String>,
    sources: Vec<Source>,
    recorders: Vec<Recorder>,
    connections: Vec<Connection>,
    /// What answers the next request of a command, in place of the server.
    answers: VecDeque<(Command, Answer)>,
    /// The requests seen, of every client.
    seen: Vec<Command>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// A sound server whose clients connect through [FakeServer::connect]. Its clones are the same server.
#[derive(Clone, Default)]
pub struct FakeServer {
    shared: Arc<Shared>,
}

impl core::fmt::Debug for FakeServer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FakeServer")
    }
}

/// The channel each client's one stream has.
const CHANNEL: u32 = 7;

/// How late the samples are, in microseconds.
const DELAY: Micros<u64> = Micros::new(5_000);

impl FakeServer {
    /// A server of `sources`, the first its default.
    pub fn new(sources: Vec<Source>) -> Self {
        let server = Self::default();
        let mut state = server.state();
        state.name = "PulseAudio (on a fake)".to_owned();
        state.default_source = sources.first().map(|source| source.name.clone());
        state.sources = sources;
        drop(state);
        server
    }

    /// A card's input as PipeWire describes it: device `device` of card `card`, stereo at 48 kHz.
    pub fn input(index: u32, card: u32, device: u32) -> Source {
        Self::source(index, card, device, "capture", "sound")
    }

    /// What device `device` of card `card` plays, which carries the same card and device numbers.
    pub fn monitor(index: u32, card: u32, device: u32) -> Source {
        Source {
            monitor_of: Some(index),
            ..Self::source(index, card, device, "playback", "monitor")
        }
    }

    fn source(index: u32, card: u32, device: u32, stream: &str, class: &str) -> Source {
        let (card, device) = (card.to_string(), device.to_string());
        let properties = [
            ("alsa.card", card.as_str()),
            ("alsa.device", device.as_str()),
            ("api.alsa.pcm.stream", stream),
            ("device.api", "alsa"),
            ("device.class", class),
        ];
        Source {
            index,
            name: format!("alsa_{stream}.example-{card}-{device}"),
            description: format!("Example {stream} {index}"),
            spec: Spec { format: FLOAT32_LE, channels: 2, rate: 48_000 },
            map: vec![1, 2],
            volumes: vec![VOLUME_NORM; 2],
            mute: false,
            monitor_of: None,
            properties: Properties(properties.map(|(key, value)| (key.to_owned(), value.to_owned())).to_vec()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new connection to the server, the client's end.
    ///
    /// # Panics
    ///
    /// When the system gives no socket pair or no thread.
    pub fn connect(&self) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let reading = ours.try_clone().expect("a second handle of the socket");
        let mut state = self.state();
        let number = state.connections.len();
        state.connections.push(Connection { socket: ours, stream: None });
        drop(state);
        // The thread holds no server: once the last one drops, its sockets close and the thread ends.
        let server = Arc::downgrade(&self.shared);
        let serving = move || serve(reading, &server, number);
        std::thread::Builder::new().name("fake sound server".to_owned()).spawn(serving).expect("a thread");
        theirs
    }

    /// Changes source `index` and tells the clients.
    pub fn change(&self, index: u32, change: impl FnOnce(&mut Source)) {
        let mut state = self.state();
        state.sources.iter_mut().filter(|source| source.index == index).for_each(change_once(change));
        let changed_source = 0x11;
        state.tell_all(Command::SUBSCRIBE_EVENT, |to| {
            to.u32(changed_source).u32(index);
        });
    }

    /// Takes source `index` away: the streams on it are killed.
    pub fn remove(&self, index: u32) {
        let mut state = self.state();
        state.sources.retain(|source| source.index != index);
        let gone_source = 0x21;
        state.tell_all(Command::SUBSCRIBE_EVENT, |to| {
            to.u32(gone_source).u32(index);
        });
        let killed = request(Command::RECORD_STREAM_KILLED, u32::MAX, |to| {
            to.u32(CHANNEL);
        });
        for connection in &mut state.connections {
            if connection.stream.is_some_and(|(source, _)| source == index) {
                connection.stream = None;
                send(&mut connection.socket, None, &killed);
            }
        }
    }

    /// Adds `source`.
    pub fn add(&self, source: Source) {
        self.state().sources.push(source);
    }

    /// Has the programs of `recorders` record.
    pub fn set_recorders(&self, recorders: Vec<Recorder>) {
        self.state().recorders = recorders;
    }

    /// Answers the next request of `command` with `answer`.
    pub fn answer(&self, command: Command, answer: Answer) {
        self.state().answers.push_back((command, answer));
    }

    /// Closes every connection.
    pub fn hang_up(&self) {
        for connection in &self.state().connections {
            connection.socket.shutdown(std::net::Shutdown::Both).ok();
        }
    }

    /// Sends `bytes` as one block to each stream that runs.
    pub fn samples(&self, bytes: &[u8]) {
        for connection in &mut self.state().connections {
            if connection.stream.is_some_and(|(_, runs)| runs) {
                send(&mut connection.socket, Some(CHANNEL), bytes);
            }
        }
    }

    /// Sends `bytes` to every client as they are, header and all.
    pub fn raw(&self, bytes: &[u8]) {
        for connection in &mut self.state().connections {
            connection.socket.write_all(bytes).ok();
        }
    }

    /// Waits until a request of `command` came.
    pub fn wait_for(&self, command: Command) {
        let waited = self.shared.changed.wait_while(self.state(), |state| !state.seen.contains(&command));
        drop(waited.unwrap_or_else(PoisonError::into_inner));
    }

    /// The requests that came, in order.
    pub fn seen(&self) -> Vec<Command> {
        self.state().seen.clone()
    }
}

/// `change` for the one source it is called on.
fn change_once(change: impl FnOnce(&mut Source)) -> impl FnMut(&mut Source) {
    let mut change = Some(change);
    move |source| {
        if let Some(change) = change.take() {
            change(source);
        }
    }
}

// A client that went away reads nothing more.
fn send(socket: &mut UnixStream, channel: Option<u32>, message: &[u8]) {
    let sent = socket.write_all(&Header::write(message.len(), channel));
    sent.and_then(|()| socket.write_all(message)).ok();
}

impl State {
    fn tell_all(&mut self, command: Command, write: impl FnOnce(&mut Writer)) {
        let message = request(command, u32::MAX, write);
        for connection in &mut self.connections {
            send(&mut connection.socket, None, &message);
        }
    }

    /// Answers request `number` of client `client`; false when its connection closes.
    fn respond(&mut self, client: usize, command: Command, number: u32, from: &mut Reader<'_>) -> bool {
        let given = self.answers.iter().position(|(of, _)| *of == command);
        let given = given.and_then(|at| self.answers.remove(at)).map(|(_, answer)| answer);
        let message = match given {
            Some(Answer::HangUp) => return false,
            Some(Answer::Refused(code)) => request(Command::ERROR, number, |to| {
                to.u32(code);
            }),
            Some(Answer::Raw(bytes)) => {
                if let Some(connection) = self.connections.get_mut(client) {
                    connection.socket.write_all(&bytes).ok();
                }
                return true;
            }
            None => self.reply(client, command, number, from),
        };
        if let Some(connection) = self.connections.get_mut(client) {
            send(&mut connection.socket, None, &message);
        }
        true
    }

    /// The server's own answer.
    fn reply(&mut self, client: usize, command: Command, number: u32, from: &mut Reader<'_>) -> Vec<u8> {
        let mut to = Writer::default();
        to.u32(Command::REPLY.0).u32(number);
        let known = self.write_reply(client, command, from, &mut to).is_some();
        if known {
            to.into_bytes()
        } else {
            request(Command::ERROR, number, |to| {
                to.u32(crate::error::NO_ENTITY);
            })
        }
    }

    /// Writes what the server's own answer holds; `None` for a command it does not know, or a thing it does not have.
    fn write_reply(&mut self, client: usize, command: Command, from: &mut Reader<'_>, to: &mut Writer) -> Option<()> {
        match command {
            Command::AUTH => {
                to.u32(VERSION);
            }
            Command::SET_CLIENT_NAME => {
                to.u32(1);
            }
            Command::SUBSCRIBE => {}
            Command::GET_SERVER_INFO => self.write_server(to),
            Command::GET_SOURCE_INFO_LIST => self.sources.iter().for_each(|source| write_source(source, to)),
            Command::GET_SOURCE_OUTPUT_INFO_LIST => self.recorders.iter().for_each(|recorder| write_recorder(recorder, to)),
            Command::GET_SOURCE_INFO => write_source(from.u32().ok().and_then(|index| self.find(index))?, to),
            Command::CREATE_RECORD_STREAM => return self.record(client, from, to),
            Command::CORK_RECORD_STREAM => return self.cork(client, from),
            Command::GET_RECORD_LATENCY => write_delay(to),
            _ => return None,
        }
        Some(())
    }

    fn find(&self, index: u32) -> Option<&Source> {
        self.sources.iter().find(|source| source.index == index)
    }

    fn write_server(&self, to: &mut Writer) {
        to.string(Some(&self.name)).string(Some("15.0.0")).string(Some("somebody")).string(Some("example"));
        to.spec(Spec { format: FLOAT32_LE, channels: 2, rate: 48_000 });
        to.string(None).string(self.default_source.as_deref()).u32(0).map(&[1, 2]);
    }

    fn record(&mut self, client: usize, from: &mut Reader<'_>, to: &mut Writer) -> Option<()> {
        let (spec, map) = (from.spec().ok()?, from.map().ok()?);
        let source = from.u32().ok()?;
        self.find(source)?;
        let (_name, _longest, paused, fragment) = (from.string().ok()?, from.u32().ok()?, from.bool().ok()?, from.u32().ok()?);
        self.connections.get_mut(client)?.stream = Some((source, !paused));
        let buffer = 4 * 1024 * 1024;
        to.u32(CHANNEL).u32(1).u32(buffer).u32(fragment).spec(spec).map(&map);
        to.u32(source).string(None).bool(false).usec(DELAY).plain_format();
        Some(())
    }

    fn cork(&mut self, client: usize, from: &mut Reader<'_>) -> Option<()> {
        let (_channel, paused) = (from.u32().ok()?, from.bool().ok()?);
        let (_, runs) = self.connections.get_mut(client)?.stream.as_mut()?;
        *runs = !paused;
        Some(())
    }
}

/// Reads one client's requests until it goes away.
fn serve(mut socket: UnixStream, server: &Weak<Shared>, client: usize) {
    let mut header = [0; HEADER_BYTES];
    while socket.read_exact(&mut header).is_ok() {
        let Ok(header) = Header::read(&header) else { break };
        let mut message = vec![0; header.length];
        if socket.read_exact(&mut message).is_err() {
            break;
        }
        let mut from = Reader::new(&message);
        let (Ok(command), Ok(number), Some(shared)) = (from.u32(), from.u32(), server.upgrade()) else {
            break;
        };
        let command = Command(command);
        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        let goes_on = state.respond(client, command, number, &mut from);
        state.seen.push(command);
        drop(state);
        shared.changed.notify_all();
        if !goes_on {
            break;
        }
    }
    socket.shutdown(std::net::Shutdown::Both).ok();
}

fn write_properties(properties: &Properties, to: &mut Writer) {
    to.properties(properties.0.iter().map(|(key, value)| (key.as_str(), value.as_str())));
}

/// Writes `source` as a server of protocol [VERSION] does, with a state the protocol does not name and one port.
pub fn write_source(source: &Source, to: &mut Writer) {
    to.u32(source.index).string(Some(&source.name)).string(Some(&source.description));
    to.spec(source.spec).map(&source.map).index(None).volumes(&source.volumes).bool(source.mute);
    to.index(source.monitor_of).string(None).usec(DELAY).string(Some("fake")).u32(0);
    write_properties(&source.properties, to);
    let initializing = u32::MAX;
    to.usec(DELAY).volume(VOLUME_NORM).u32(initializing).u32(VOLUME_NORM + 1).index(None);
    to.u32(1)
        .string(Some("mic"))
        .string(Some("Microphone"))
        .u32(100)
        .u32(0)
        .string(None)
        .u32(1)
        .string(Some("mic"));
    to.u8(1).plain_format();
}

/// Writes `recorder` as a server of protocol [VERSION] does.
pub fn write_recorder(recorder: &Recorder, to: &mut Writer) {
    to.u32(1).string(Some("recording")).index(None).index(Some(3)).index(recorder.source);
    to.spec(Spec { format: FLOAT32_LE, channels: 1, rate: 48_000 }).map(&[0]);
    to.usec(Micros::new(0)).usec(Micros::new(0)).string(None).string(Some("fake"));
    write_properties(&recorder.properties, to);
    to.bool(recorder.paused).volumes(&[VOLUME_NORM]).bool(false).bool(true).bool(true).plain_format();
}

fn write_delay(to: &mut Writer) {
    to.usec(Micros::new(0))
        .usec(DELAY)
        .bool(true)
        .time(Secs::new(0), Micros::new(0))
        .time(Secs::new(0), Micros::new(0))
        .s64(0)
        .s64(0);
}
