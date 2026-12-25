//! What goes wrong with a server.

use core::fmt;
use std::io;

/// Why a call failed, or the connection ended.
#[derive(Debug)]
pub enum Error {
    /// The socket failed.
    Io {
        /// What was done.
        call: &'static str,
        /// The system's error.
        source: io::Error,
    },
    /// The server closed the connection.
    Closed,
    /// The server did not answer in time.
    Silent {
        /// What was asked.
        call: &'static str,
    },
    /// The server refused what was asked.
    Refused {
        /// What was asked.
        call: &'static str,
        /// The protocol's error code.
        code: u32,
    },
    /// The server sent something the protocol does not allow, or more than the limits here.
    Malformed {
        /// What was wrong.
        what: &'static str,
    },
    /// The server speaks a version older than any this client knows.
    Version {
        /// The server's.
        version: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { call, source } => write!(f, "{call} failed: {source}"),
            Self::Closed => write!(f, "the sound server closed the connection"),
            Self::Silent { call } => write!(f, "the sound server did not answer {call}"),
            Self::Refused { call, code } => write!(f, "the sound server refused {call}: {} ({code})", reason(*code)),
            Self::Malformed { what } => write!(f, "the sound server sent {what}"),
            Self::Version { version } => write!(f, "the sound server speaks protocol version {version}, which is too old"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Closed | Self::Silent { .. } | Self::Refused { .. } | Self::Malformed { .. } | Self::Version { .. } => None,
        }
    }
}

/// The code of an access denied, as the protocol numbers it.
pub(crate) const ACCESS_DENIED: u32 = 1;

/// The code of an entity that is not there.
pub(crate) const NO_ENTITY: u32 = 5;

impl Error {
    /// Whether the server denied this program access.
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Refused { code: ACCESS_DENIED, .. })
    }

    /// Whether the server does not know what was named: a source that went away.
    pub fn is_gone(&self) -> bool {
        matches!(self, Self::Refused { code: NO_ENTITY, .. })
    }
}

const fn reason(code: u32) -> &'static str {
    match code {
        ACCESS_DENIED => "access denied",
        2 => "unknown command",
        3 => "invalid argument",
        NO_ENTITY => "no such entity",
        6 => "connection refused",
        7 => "protocol error",
        8 => "timeout",
        15 => "bad state",
        18 => "too large",
        19 => "not supported",
        _ => "an error of its own",
    }
}
