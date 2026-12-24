//! A module that misbehaves on request: the host must end it with a clear reason, whatever it does.
//!
//! What it does wrong before it serves is its [Mode], at the end of its own file. What it does later comes by `act`:
//!
//! | Order | What it does |
//! |---|---|
//! | `hang` | never answers, its thread stays free |
//! | `block` | writes `blocking`, then blocks its thread for good |
//! | `block SECONDS` | blocks its thread for that long, then answers |
//! | `crash` | aborts |
//! | `panic` | panics with `asked to panic` |
//! | `exit` | ends with the exit code 3 |
//! | `write PATH`, `read PATH` | writes or reads a file |
//! | `connect PORT` | connects to 127.0.0.1 over TCP |
//! | `allocate MIB` | takes memory and touches each page |
//! | `child` | starts a sleeper and writes `child PID` |
//! | `child-setsid` | the same in a session of its own, Unix only |
//! | `exit-with-child` | starts a sleeper, then ends: the sleeper keeps standard error open |
//! | `ignore-close` | stays when its input closes |
//! | `env` | writes `variable NAME` for each variable, then `folder PATH` |
//! | `pid` | writes `module PID` |
//!
//! It answers `true` when it worked and `false` when the system refused, or for another order. What it writes goes to
//! standard error. Nothing it leaves behind lives longer than [STAY_MAX], so a failed test leaves nothing for good.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use eventfull_module::Described;
use eventfull_module_trial::{Mode, shape, work};
use eventfull_module_trial_api::Trialled;
use wire_weaver::{CallContext, call::Error};

/// The argument that makes the program a sleeper.
const SLEEPER: &str = "sleeper";
/// The argument that makes it a sleeper in a session of its own.
const SLEEPER_SETSID: &str = "sleeper-setsid";
/// How long the program stays when it should be killed: longer than any test waits.
const STAY_MAX: Duration = Duration::from_secs(120);
/// How long it tries to connect.
const CONNECT_MAX: Duration = Duration::from_secs(2);
/// The exit code after `exit`.
const EXIT_CODE: i32 = 3;
/// No page is smaller.
const PAGE: usize = 4096;
/// The random bytes of [Mode::Garbage].
const GARBAGE_LEN: usize = 64 << 10;

/// Whether the program stays when its input closes.
// spirit-level: allow(static-interior-mutability) main asks after the served module is gone
static STAYS: AtomicBool = AtomicBool::new(false);

/// The module.
pub struct Hostile {
    module: Described,
}

impl Trialled for Hostile {
    type Module<'a> = &'a Described;

    fn module(&self) -> &Described {
        &self.module
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, Error> {
        Ok(value)
    }

    async fn act(&self, _cx: &CallContext, order: String) -> Result<bool, Error> {
        if order == "hang" {
            std::future::pending::<()>().await;
        }
        Ok(obey(&order))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn fill(&self, _cx: &CallContext, len: u32) -> Result<Vec<u8>, Error> {
        Ok(vec![0x55; usize::try_from(len).unwrap_or(0)])
    }

    async fn work(&self, _cx: &CallContext, steps: u16, pause_ms: u32) -> Result<u16, Error> {
        work(&self.module, steps, pause_ms).await;
        Ok(steps)
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: Trial,
    terms: eventfull_module_trial_api::CONTRACT,
    local: "eventfull_module_trial_api::Trialled",
    id: eventfull_module_trial_api::TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::TRIAL_WIRE_VERSION,
    module: crate::Hostile,
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(arg) if arg == SLEEPER => sleeper(false),
        Some(arg) if arg == SLEEPER_SETSID => sleeper(true),
        // the options of every module: the shape file is the honest one, whatever the mode
        Some(_) => serve(&Described::new(shape())),
        None => match std::env::current_exe().and_then(|program| Mode::of(&program)) {
            Ok(mode) => misbehave(mode),
            Err(error) => {
                say(&format!("the program can't read its own file: {error}"));
                ExitCode::FAILURE
            }
        },
    }
}

/// Serves as `module`, or does what the program's argument says.
fn serve(module: &Described) -> ExitCode {
    let code = served::run(Hostile { module: Described::new(module.shape().clone()) }, &shape());
    if STAYS.load(Ordering::SeqCst) {
        thread::sleep(STAY_MAX);
    }
    code
}

/// Does what `mode` says, and serves if that leaves it something to serve.
fn misbehave(mode: Option<Mode>) -> ExitCode {
    let honest = Described::new(shape());
    match mode {
        None => serve(&honest),
        Some(Mode::Exit) => {
            say_pid();
            say("asked to end before it serves");
            ExitCode::FAILURE
        }
        Some(Mode::Silent) => {
            say_pid();
            stay()
        }
        Some(Mode::Garbage) => {
            say_pid();
            output(&garbage());
            stay()
        }
        Some(Mode::Long) => {
            say_pid();
            // the answer to the preamble: magic, version 2, accepted, a name of no bytes; then the length of the first message
            output(b"WWHB\x02\x00\x00\xFF\xFF\xFF\xFF");
            stay()
        }
        Some(Mode::OtherShape) => {
            say_pid();
            let mut other = shape();
            other.label = "Another".into();
            serve(&Described::new(other))
        }
        Some(Mode::Flood) => {
            drop(thread::spawn(|| {
                loop {
                    say_pid();
                }
            }));
            serve(&honest)
        }
        Some(Mode::Started) => match fs::write("started.txt", "started") {
            Ok(()) => serve(&honest),
            Err(error) => {
                say(&format!("started.txt can't be written: {error}"));
                ExitCode::FAILURE
            }
        },
    }
}

/// Does what `order` says. Whether it worked.
fn obey(order: &str) -> bool {
    let (name, rest) = order.split_once(' ').unwrap_or((order, ""));
    match name {
        "block" => block(rest),
        "crash" => crash(),
        "panic" => panic!("asked to panic"),
        "exit" => leave(EXIT_CODE),
        "exit-with-child" => match child(SLEEPER) {
            Ok(()) => leave(0),
            Err(_) => false,
        },
        "ignore-close" => {
            STAYS.store(true, Ordering::SeqCst);
            true
        }
        _ => reach(name, rest),
    }
}

/// Blocks its thread for `seconds`, for good when it is no number. Whether it was one.
fn block(seconds: &str) -> bool {
    if let Ok(seconds) = seconds.parse() {
        thread::sleep(Duration::from_secs(seconds));
        return true;
    }
    say("blocking");
    thread::sleep(STAY_MAX);
    false
}

/// The orders that reach for something of the system, or tell what the module got of it.
fn reach(name: &str, rest: &str) -> bool {
    match name {
        "write" => fs::write(rest, "written by a module").is_ok(),
        "read" => fs::read(rest).is_ok(),
        "connect" => rest.parse().is_ok_and(connect),
        "allocate" => rest.parse().is_ok_and(allocate),
        "child" => child(SLEEPER).is_ok(),
        "child-setsid" => child(SLEEPER_SETSID).is_ok(),
        "env" => env().is_ok(),
        "pid" => {
            say_pid();
            true
        }
        _ => false,
    }
}

/// Ends the program in the middle of a call.
#[expect(clippy::exit, reason = "a module that ends without a word is what the host is tested with")]
fn leave(code: i32) -> ! {
    std::process::exit(code)
}

/// Connects to `port` of this PC. Whether it could.
fn connect(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), CONNECT_MAX).is_ok()
}

/// Aborts. The host lets no core file be written; without a host the program sees to it itself.
fn crash() -> ! {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, setrlimit};
        let none = Rlimit { current: Some(0), maximum: Some(0) };
        if let Err(error) = setrlimit(Resource::Core, none) {
            say(&format!("a core file may be written: {error}"));
        }
    }
    std::process::abort()
}

/// Takes `mib` MiB and touches each page of them. Whether the system gave them.
fn allocate(mib: usize) -> bool {
    let Some(len) = mib.checked_mul(1 << 20) else {
        return false;
    };
    let mut taken: Vec<u8> = vec![];
    if taken.try_reserve_exact(len).is_err() {
        return false;
    }
    for byte in taken.spare_capacity_mut().iter_mut().step_by(PAGE) {
        byte.write(1);
    }
    std::hint::black_box(&taken);
    true
}

/// Starts this program as a sleeper with `argument` and writes `child PID` once it sleeps. It keeps standard error open.
fn child(argument: &str) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(argument)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let output = child.stdout.take().ok_or_else(|| io::Error::other("the sleeper has no output"))?;
    let mut line = String::new();
    BufReader::new(output).read_line(&mut line)?;
    if line.is_empty() {
        return Err(io::Error::other("the sleeper ended"));
    }
    say(&format!("child {}", child.id()));
    Ok(())
}

/// The sleeper: says on its output that it runs, then sleeps. With `alone` in a session of its own.
fn sleeper(alone: bool) -> ExitCode {
    #[cfg(unix)]
    if alone && let Err(error) = rustix::process::setsid() {
        say(&format!("no session of its own: {error}"));
        return ExitCode::FAILURE;
    }
    #[cfg(not(unix))]
    if alone {
        return ExitCode::FAILURE;
    }
    output(b"sleeping\n");
    stay()
}

/// Writes the names of its variables and its working folder.
fn env() -> io::Result<()> {
    for (name, _) in std::env::vars_os() {
        say(&format!("variable {}", name.display()));
    }
    say(&format!("folder {}", std::env::current_dir()?.display()));
    Ok(())
}

/// Bytes that look like no protocol, the same in every run.
fn garbage() -> Vec<u8> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()[3]
    };
    std::iter::repeat_with(next).take(GARBAGE_LEN).collect()
}

/// Waits to be killed.
fn stay() -> ExitCode {
    thread::sleep(STAY_MAX);
    ExitCode::FAILURE
}

/// Writes `bytes` to standard output.
fn output(bytes: &[u8]) {
    let mut output = io::stdout().lock();
    // the host may have closed it, which is what it should do
    drop(output.write_all(bytes).and_then(|()| output.flush()));
}

/// Writes its process id to standard error.
fn say_pid() {
    say(&format!("module {}", std::process::id()));
}

/// Writes a line to standard error, in one write.
fn say(line: &str) {
    // nobody listens: nothing else to tell it to
    drop(io::stderr().write_all(format!("{line}\n").as_bytes()));
}
