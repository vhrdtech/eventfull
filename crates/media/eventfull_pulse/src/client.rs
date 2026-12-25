//! [Client]: a connection to a sound server.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::error::Error;
use crate::find::{Address, Cookie};
use crate::frame::{HEADER_BYTES, Header};
use crate::message::{
    Command, Event, Kind, Record, Recorder, Recording, RequestId, SUBSCRIBE_SOURCES, Server, Source, VERSION, VERSION_MIN, delay, kind,
    list, request,
};
use crate::tag::{Reader, Writer};
use exact_units::{Micros, Secs};

/// Longest wait for the server to answer, and to take what is sent.
pub const REPLY_WAIT: Duration = Duration::from_secs(2);

/// Bytes read from the socket at a time.
const READ_BYTES: usize = 64 * 1024;

/// Most events kept while an answer is awaited; past them the oldest go.
const EVENTS_MAX: usize = 256;

/// The version is in the low 16 bits; the bits above offer shared memory.
const VERSION_BITS: u32 = 0xFFFF;

/// Something the server sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming<'c> {
    /// Samples of the stream on `channel`.
    Samples {
        /// The stream's channel.
        channel: u32, // spirit-level: allow(C0033) the server's number for the stream, not a count
        /// The samples' bytes.
        bytes: &'c [u8],
    },
    /// The answer to the request of that number, with its values.
    Reply(RequestId, &'c [u8]),
    /// The request of that number was refused, with the protocol's code.
    Refused(RequestId, u32),
    /// Something told unasked.
    Event(Event),
}

/// A connection to a sound server, as one of its clients.
///
/// Calls wait at most [REPLY_WAIT] for their answer. After an error other than [Error::Refused] the connection is of
/// no more use. Dropped, it closes, and the server ends the streams made over it.
#[derive(Debug)]
pub struct Client {
    socket: UnixStream,
    version: u32,
    next: u32,
    /// Bytes received, of which the first `read` were handed out.
    received: Vec<u8>,
    read: usize,
    events: VecDeque<Event>,
}

impl Client {
    /// Connects to the server at `address` as `application`, the name it shows to people.
    ///
    /// # Errors
    ///
    /// [Error::Io] when nothing listens there, or as [Self::over].
    pub fn connect(address: &Address, cookie: &Cookie, application: &str) -> Result<Self, Error> {
        let socket = UnixStream::connect(address.path());
        Self::over(
            socket.map_err(|source| Error::Io { call: "connecting to the sound server", source })?,
            cookie,
            application,
        )
    }

    /// Introduces itself over `socket`.
    ///
    /// # Errors
    ///
    /// The server's refusal, [Error::Version] of a server too old, or a connection that fails.
    pub fn over(socket: UnixStream, cookie: &Cookie, application: &str) -> Result<Self, Error> {
        let limited = socket.set_write_timeout(Some(REPLY_WAIT));
        limited.map_err(|source| Error::Io { call: "setting the socket up", source })?;
        let mut client = Self {
            socket,
            version: VERSION,
            next: 0,
            received: Vec::new(),
            read: 0,
            events: VecDeque::new(),
        };
        let theirs = client.call(Command::AUTH, "to let it in", |to| {
            to.u32(VERSION).arbitrary(cookie.bytes());
        })?;
        let theirs = Reader::new(&theirs).u32()? & VERSION_BITS;
        if theirs < VERSION_MIN {
            return Err(Error::Version { version: theirs });
        }
        client.version = theirs.min(VERSION);
        let process = std::process::id().to_string();
        client.call(Command::SET_CLIENT_NAME, "to take its name", |to| {
            to.properties([("application.name", application), ("application.process.id", process.as_str())]);
        })?;
        Ok(client)
    }

    /// The protocol version spoken with the server.
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The server's name and defaults.
    ///
    /// # Errors
    ///
    /// The server's refusal, or a connection that fails, as every call here.
    pub fn server(&mut self) -> Result<Server, Error> {
        let answer = self.call(Command::GET_SERVER_INFO, "who it is", |_| ())?;
        Server::read(&mut Reader::new(&answer))
    }

    /// Every source, monitors of what cards play among them.
    pub fn sources(&mut self) -> Result<Vec<Source>, Error> {
        let answer = self.call(Command::GET_SOURCE_INFO_LIST, "for its sources", |_| ())?;
        list(&mut Reader::new(&answer), |from| Source::read(from, self.version))
    }

    /// The streams of every program that records.
    pub fn recorders(&mut self) -> Result<Vec<Recorder>, Error> {
        let answer = self.call(Command::GET_SOURCE_OUTPUT_INFO_LIST, "who records", |_| ())?;
        list(&mut Reader::new(&answer), |from| Recorder::read(from, self.version))
    }

    /// Asks to be told as sources change or go away.
    pub fn subscribe(&mut self) -> Result<(), Error> {
        self.call(Command::SUBSCRIBE, "to tell changes", |to| {
            to.u32(SUBSCRIBE_SOURCES);
        })
        .map(drop)
    }

    /// Makes a record stream, paused until [Self::run].
    pub fn record(&mut self, record: &Record) -> Result<Recording, Error> {
        let version = self.version;
        let answer = self.call(Command::CREATE_RECORD_STREAM, "to record", |to| record.write(to, version))?;
        Recording::read(&mut Reader::new(&answer))
    }

    /// Starts the stream on `channel`; its samples and the answer come through [Self::next], the samples perhaps first.
    pub fn run(&mut self, channel: u32) -> Result<RequestId, Error> {
        let paused = false;
        self.send(Command::CORK_RECORD_STREAM, |to| {
            to.u32(channel).bool(paused);
        })
    }

    /// Asks how late the samples on `channel` are; the answer, for [Self::delay], comes through [Self::next].
    pub fn ask_delay(&mut self, channel: u32) -> Result<RequestId, Error> {
        self.send(Command::GET_RECORD_LATENCY, |to| {
            to.u32(channel).time(Secs::new(0), Micros::new(0));
        })
    }

    /// Asks for source `index` anew; the answer, a [Source], comes through [Self::next].
    pub fn ask_source(&mut self, index: u32) -> Result<RequestId, Error> {
        self.send(Command::GET_SOURCE_INFO, |to| {
            to.index(Some(index)).string(None);
        })
    }

    /// Reads how long a sample takes from the device to the stream from the answer to [Self::ask_delay].
    pub fn delay(answer: &[u8]) -> Result<Duration, Error> {
        delay(&mut Reader::new(answer))
    }

    /// Reads a [Source] from the answer to [Self::ask_source] over a connection of protocol `version`.
    pub fn source(answer: &[u8], version: u32) -> Result<Source, Error> {
        Source::read(&mut Reader::new(answer), version)
    }

    /// Sends a request and gives its number.
    fn send(&mut self, command: Command, write: impl FnOnce(&mut Writer)) -> Result<RequestId, Error> {
        let number = self.next;
        self.next = self.next.wrapping_add(1);
        let message = request(command, number, write);
        let mut bytes = Header::write(message.len(), None).to_vec();
        bytes.extend_from_slice(&message);
        match self.socket.write_all(&bytes) {
            Ok(()) => Ok(RequestId(number)),
            Err(source) if closed(source.kind()) => Err(Error::Closed),
            Err(source) => Err(Error::Io { call: "writing to the sound server", source }),
        }
    }

    /// Sends a request and waits for its answer. No stream runs meanwhile: samples that come are dropped.
    fn call(&mut self, command: Command, name: &'static str, write: impl FnOnce(&mut Writer)) -> Result<Vec<u8>, Error> {
        let number = self.send(command, write)?;
        let until = Instant::now() + REPLY_WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Silent { call: name });
            }
            let event = match self.receive(left)? {
                Some(Incoming::Reply(of, answer)) if of == number => return Ok(answer.to_vec()),
                Some(Incoming::Refused(of, code)) if of == number => return Err(Error::Refused { call: name, code }),
                Some(Incoming::Event(event)) => event,
                _ => continue,
            };
            if self.events.len() >= EVENTS_MAX {
                self.events.pop_front();
            }
            self.events.push_back(event);
        }
    }

    /// The next thing the server sent, waiting at most `wait`; `None` when nothing whole came in time.
    ///
    /// # Errors
    ///
    /// [Error::Closed], [Error::Malformed], or the socket's failure.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Incoming<'_>>, Error> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(Incoming::Event(event)));
        }
        self.receive(wait)
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<Incoming<'_>>, Error> {
        self.received.drain(..self.read);
        self.read = 0;
        let until = Instant::now() + wait;
        let header = loop {
            if let Some(header) = self.received.first_chunk::<HEADER_BYTES>() {
                let header = Header::read(header)?;
                if self.received.len() - HEADER_BYTES >= header.length {
                    break header;
                }
            }
            if !self.fill(until.saturating_duration_since(Instant::now()))? {
                return Ok(None);
            }
        };
        self.read = HEADER_BYTES + header.length;
        let message = self.received.get(HEADER_BYTES..self.read).expect("the message was received whole");
        if let Some(channel) = header.channel {
            return Ok(Some(Incoming::Samples { channel, bytes: message }));
        }
        let mut from = Reader::new(message);
        Ok(Some(match kind(&mut from)? {
            Kind::Reply(number) => Incoming::Reply(number, from.rest()),
            Kind::Refused(number, code) => Incoming::Refused(number, code),
            Kind::Event(event) => Incoming::Event(event),
        }))
    }

    /// Reads what the socket has, waiting at most `wait` for it; false when nothing came.
    fn fill(&mut self, wait: Duration) -> Result<bool, Error> {
        const CALL: &str = "reading from the sound server";
        // A socket takes no wait of zero: it would mean forever.
        let limited = self.socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        limited.map_err(|source| Error::Io { call: CALL, source })?;
        let had = self.received.len();
        self.received.resize(had + READ_BYTES, 0);
        let room = self.received.get_mut(had..).expect("the room was just made");
        let read = self.socket.read(room);
        self.received.truncate(had + read.as_ref().map_or(0, |read| *read));
        match read {
            Ok(0) => Err(Error::Closed),
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(false),
            Err(source) if closed(source.kind()) => Err(Error::Closed),
            Err(source) => Err(Error::Io { call: CALL, source }),
        }
    }
}

/// Whether a socket's failure is the other end having gone.
const fn closed(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::NotConnected)
}
