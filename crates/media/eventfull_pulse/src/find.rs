//! Where the user's sound server listens and the cookie that lets a program in, from the environment.

use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Bytes of a cookie.
const COOKIE_BYTES: usize = 256;

/// The local socket of a sound server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address(PathBuf);

/// An environment variable that is set and not empty.
fn variable(environment: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    environment(name).filter(|value| !value.is_empty())
}

impl Address {
    /// The socket at `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// The user's server by the `environment`: `PULSE_SERVER`, else `PULSE_RUNTIME_PATH/native`, else
    /// `XDG_RUNTIME_DIR/pulse/native`; `None` where none of them is set, or `PULSE_SERVER` names no local socket: the
    /// cards of another machine are not this one's.
    pub fn find(environment: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        if let Some(server) = variable(&environment, "PULSE_SERVER") {
            return server.to_str()?.split_ascii_whitespace().find_map(local);
        }
        let own = variable(&environment, "PULSE_RUNTIME_PATH").map(|folder| Path::new(&folder).join("native"));
        own.or_else(|| variable(&environment, "XDG_RUNTIME_DIR").map(|folder| Path::new(&folder).join("pulse/native")))
            .map(Self)
    }

    /// Its path.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// The local socket one entry of `PULSE_SERVER` names: a path, or `unix:` and a path, after an optional `{machine}`.
fn local(entry: &str) -> Option<Address> {
    let entry = match entry.strip_prefix('{') {
        Some(rest) => rest.split_once('}')?.1,
        None => entry,
    };
    let path = entry.strip_prefix("unix:").unwrap_or(entry);
    path.starts_with('/').then(|| Address::new(path))
}

/// The secret a server knows its user's programs by. It is sent to the local server alone and never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct Cookie([u8; COOKIE_BYTES]);

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cookie")
    }
}

impl Cookie {
    /// No cookie: a server lets programs of its own user in without one.
    pub const fn none() -> Self {
        Self([0; COOKIE_BYTES])
    }

    /// The user's cookie by the `environment`: the file `PULSE_COOKIE` names, else `pulse/cookie` in the
    /// configuration folder, else `.pulse-cookie` at home; [Self::none] where none of them can be read.
    pub fn find(environment: impl Fn(&str) -> Option<OsString>) -> Self {
        let home = variable(&environment, "HOME").map(PathBuf::from);
        let configuration = variable(&environment, "XDG_CONFIG_HOME").map(PathBuf::from);
        let configuration = configuration.or_else(|| home.as_ref().map(|home| home.join(".config")));
        let files = [
            variable(&environment, "PULSE_COOKIE").map(PathBuf::from),
            configuration.map(|folder| folder.join("pulse/cookie")),
            home.map(|home| home.join(".pulse-cookie")),
        ];
        files.into_iter().flatten().find_map(|file| Self::read(&file)).unwrap_or(Self::none())
    }

    fn read(file: &Path) -> Option<Self> {
        let mut bytes = [0; COOKIE_BYTES];
        File::open(file).ok()?.read_exact(&mut bytes).ok()?;
        Some(Self(bytes))
    }

    /// Its bytes, for the server.
    #[cfg_attr(not(unix), expect(dead_code, reason = "the client reads it"))]
    pub(crate) const fn bytes(&self) -> &[u8] {
        &self.0
    }
}
