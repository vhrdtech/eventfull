//! The relay's arguments, written by the host and read by the relay, and the step from the relay to the module.

use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use exact_units::Bytes;
use rustix::process::Pid;

use super::limits::{self, Next};
use super::{ConfineError, Confinement, inherited};

const PARENT: &str = "--parent";
const MEMORY: &str = "--memory";
const READ: &str = "--read";
const WRITE: &str = "--write";
const WRITTEN: &str = "--written";
const NETWORK: &str = "--network";
const GPU: &str = "--gpu";
const DEVICE: &str = "--device";
/// Before the program, the last argument.
const PROGRAM: &str = "--";

/// How long a program that is still open for writing is tried again. The host writes a copy of the module just before,
/// and a process the app forks meanwhile holds that file until its own `exec`. That takes milliseconds, but on a loaded
/// PC the fork waits for a processor, and an app that starts several modules forks several times. The host ends the relay
/// when its own limit on the start is over, so a long wait here costs nothing.
const BUSY_MAX: Duration = Duration::from_secs(10);
/// Between two tries.
const BUSY_PAUSE: Duration = Duration::from_millis(5);

impl Confinement {
    /// The arguments after [Relay::command](super::Relay::command) that make the relay confine itself so and become
    /// `program`. For a relay this very process starts: it ends when this one does. Every path must be absolute.
    pub(crate) fn to_relay_args(&self, program: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![PARENT.into(), std::process::id().to_string().into()];
        if let Some(memory) = self.memory {
            args.extend([MEMORY.into(), memory.get().to_string().into()]);
        }
        for path in &self.read {
            args.extend([READ.into(), path.into()]);
        }
        for path in &self.write {
            args.extend([WRITE.into(), path.into()]);
        }
        if let Some(written) = self.written {
            args.extend([WRITTEN.into(), written.get().to_string().into()]);
        }
        if self.network {
            args.push(NETWORK.into());
        }
        if self.gpu {
            args.push(GPU.into());
        }
        for path in &self.devices {
            args.extend([DEVICE.into(), path.into()]);
        }
        args.extend([PROGRAM.into(), program.into()]);
        args
    }
}

/// What the relay is asked to do.
#[derive(Debug, PartialEq, Eq)]
struct Order {
    parent: Pid,
    confinement: Confinement,
    program: PathBuf,
}

impl Order {
    fn read(mut args: impl Iterator<Item = OsString>) -> Result<Self, ConfineError> {
        let mut parent = None;
        let mut confinement = Confinement {
            memory: None,
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            network: false,
            gpu: false,
            devices: Vec::new(),
        };
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some(PARENT) => parent = Some(number(PARENT, args.next(), process_id)?),
                Some(MEMORY) => confinement.memory = Some(number(MEMORY, args.next(), bytes)?),
                Some(READ) => confinement.read.push(path(READ, args.next())?),
                Some(WRITE) => confinement.write.push(path(WRITE, args.next())?),
                Some(WRITTEN) => confinement.written = Some(number(WRITTEN, args.next(), bytes)?),
                Some(NETWORK) => confinement.network = true,
                Some(GPU) => confinement.gpu = true,
                Some(DEVICE) => confinement.devices.push(path(DEVICE, args.next())?),
                Some(PROGRAM) => {
                    let program = path(PROGRAM, args.next())?;
                    if let Some(arg) = args.next() {
                        return Err(ConfineError::Args { arg });
                    }
                    let parent = parent.ok_or(ConfineError::MissingArg { option: PARENT })?;
                    return Ok(Self { parent, confinement, program });
                }
                _ => return Err(ConfineError::Args { arg }),
            }
        }
        Err(ConfineError::MissingArg { option: PROGRAM })
    }
}

/// A process number: never 0 or negative, which mean groups to the system.
fn process_id(text: &str) -> Option<Pid> {
    limits::pid(text.parse().ok()?)
}

fn bytes(text: &str) -> Option<Bytes<u64>> {
    text.parse().ok().map(Bytes::new)
}

/// The value of `option`, read by `read`.
fn number<T>(option: &'static str, value: Option<OsString>, read: impl Fn(&str) -> Option<T>) -> Result<T, ConfineError> {
    let arg = value.ok_or(ConfineError::MissingArg { option })?;
    arg.to_str().and_then(read).ok_or(ConfineError::Args { arg })
}

/// The path after `option`. A relative one would depend on the folder the relay was started in.
fn path(option: &'static str, value: Option<OsString>) -> Result<PathBuf, ConfineError> {
    let arg = value.ok_or(ConfineError::MissingArg { option })?;
    if Path::new(&arg).is_absolute() {
        Ok(arg.into())
    } else {
        Err(ConfineError::Args { arg })
    }
}

/// Reads the order, confines this process and becomes the program. Comes back only with an error.
pub(super) fn run(args: impl Iterator<Item = OsString>) -> ConfineError {
    let order = match Order::read(args) {
        Ok(order) => order,
        Err(error) => return error,
    };
    // made before the memory is limited. The module gets no argument and an empty environment
    let mut module = Command::new(&order.program);
    module.env_clear();
    let confined = inherited::close_on_exec().and_then(|()| limits::confine(&order.confinement, order.parent, Next::Becomes));
    if let Err(error) = confined {
        return error;
    }
    let cause = exec(&mut module);
    ConfineError::Exec { program: order.program, cause }
}

/// Becomes `module`.
fn exec(module: &mut Command) -> io::Error {
    let started = Instant::now();
    loop {
        let error = module.exec();
        if error.kind() != io::ErrorKind::ExecutableFileBusy || started.elapsed() >= BUSY_MAX {
            return error;
        }
        sleep(BUSY_PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    fn read(args: &[&str]) -> Result<Order, ConfineError> {
        Order::read(args.iter().map(OsString::from))
    }

    /// The argument refused as wrong.
    fn refused(args: &[&str]) -> Option<OsString> {
        match read(args) {
            Err(ConfineError::Args { arg }) => Some(arg),
            _ => None,
        }
    }

    /// The option refused as missing.
    fn missing(args: &[&str]) -> Option<&'static str> {
        match read(args) {
            Err(ConfineError::MissingArg { option }) => Some(option),
            _ => None,
        }
    }

    #[test]
    fn arguments_round_trip_with_paths_that_are_not_text() {
        let odd = PathBuf::from(OsString::from_vec(b"/a b/\xff\xfe/--write".to_vec()));
        let full = Confinement {
            memory: Some(Bytes::new(u64::MAX)),
            read: vec![odd.clone(), "/--".into()],
            write: vec!["/w".into(), odd.clone()],
            written: Some(Bytes::new(0)),
            network: true,
            gpu: true,
            devices: vec!["/dev/ttyACM0".into(), odd.clone()],
        };
        let none = Confinement {
            memory: None,
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            network: false,
            gpu: false,
            devices: Vec::new(),
        };
        for confinement in [full, none] {
            let order = Order::read(confinement.to_relay_args(&odd).into_iter()).expect("its own arguments");
            assert_eq!(order.confinement, confinement);
            assert_eq!(order.program, odd);
            assert_eq!(order.parent, rustix::process::getpid());
        }
    }

    #[test]
    fn an_unknown_argument_is_refused_by_its_name() {
        assert_eq!(refused(&["--parent", "7", "--camera", "--", "/m"]), Some("--camera".into()));
        assert_eq!(refused(&["--parent", "7", "--", "/m", "more"]), Some("more".into()));
    }

    #[test]
    fn a_value_that_is_no_number_or_no_absolute_path_is_refused() {
        assert_eq!(refused(&["--memory", "-1"]), Some("-1".into()));
        assert_eq!(refused(&["--memory", "18446744073709551616"]), Some("18446744073709551616".into()));
        assert_eq!(refused(&["--written", "1.5"]), Some("1.5".into()));
        assert_eq!(refused(&["--parent", "0"]), Some("0".into()));
        assert_eq!(refused(&["--parent", "-7"]), Some("-7".into()));
        assert_eq!(refused(&["--read", "folder"]), Some("folder".into()));
        assert_eq!(refused(&["--parent", "7", "--", "module"]), Some("module".into()));
    }

    #[test]
    fn a_missing_value_parent_or_program_is_named() {
        assert_eq!(missing(&["--write"]), Some("--write"));
        assert_eq!(missing(&["--", "/m"]), Some("--parent"));
        assert_eq!(missing(&["--parent", "7"]), Some("--"));
    }
}
