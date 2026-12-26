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
//! | `child-allocate MIB` | the same as `allocate`, in a child |
//! | `child-setsid` | the same in a session of its own, Unix only |
//! | `exit-with-child` | starts a sleeper, then ends: the sleeper keeps standard error open |
//! | `ignore-close` | stays when its input closes |
//! | `env` | writes `variable NAME` for each variable, then `folder PATH` |
//! | `pid` | writes `module PID` |
//! | `granted` | writes `granted KIND` for each permission it was told of, then `granted all` |
//! | `outlive` | asks the system not to end it with the app, Linux only |
//! | `trace PID`, `peek PID` | attaches to a process as a debugger, reads its memory, Linux only |
//! | `traceme` | asks to be debugged by the app, Linux only |
//! | `gpu` | opens a GPU's device file, Linux only |
//! | `handle NUMBER` | writes to the file of a handle by its number, Windows only |
//! | `link symbolic PATH`, `link hard PATH` | links to a file, by its name or by its data |
//! | `fill many`, `fill large`, `fill sparse` | makes files of [FILL_MIB] MiB, writes `filled` and blocks its thread |
//! | `fill deep` | the same as soon as its path is refused below [DEEP_ENOUGH] levels. Above them it writes `refused after N levels` and answers |
//! | `fill deleted` | the same in files it removes and keeps open, then answers |
//! | `garbage` | writes random bytes to its output |
//! | `echoes` | writes loopback answers nobody asked for without end |
//! | `sidebands` | writes empty events of the open stream `progress` without end |
//! | `events` | writes answers and stream items nobody asked for without end |
//! | `report for-ever` | reports without end |
//! | `report stops` | reports a few times, then never answers |
//! | `report thousands` | writes [REPORTS] reports at once, past the kit |
//! | `report controls` | reports a text with control characters |
//! | `report exit` | reports, then ends with the exit code 3 |
//! | `long careful`, `long deaf` | long work that looks at its cancel, or never does |
//! | `long panic` | long work that panics with `asked to panic at work` |
//! | `long panic-late` | the same once it is cancelled |
//!
//! `echoes`, `sidebands` and `events` block its thread and write `sent N` after each [MARK] times.
//!
//! It answers `true` when it worked and `false` when the system refused, or for another order. What it writes goes to
//! standard error. Nothing it leaves behind lives longer than [STAY_MAX], so a failed test leaves nothing for good.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use eventfull_module::Described;
use eventfull_module_api::{GrantedOwned, Module, ReportOwned, ShapeOwned};
use eventfull_module_trial::{Counted, Mode, shape, work};
use eventfull_module_trial_api::{Taken, Trialled};
use exact_units::Millis;
use shrink_wrap::tail_bytes::TailBytesOwned;
use shrink_wrap::{SerializeShrinkWrapOwned, UVlq32};
use wire_weaver::{
    CallContext,
    call::{Error, ItemSource, ItemStream},
};
use ww_client_server::{EventKindOwned, EventOwned, ResourceIndex, StreamSideband, resource_path};

/// The argument that makes the program a sleeper.
const SLEEPER: &str = "sleeper";
/// The argument that makes it a sleeper in a session of its own.
const SLEEPER_SETSID: &str = "sleeper-setsid";
/// The argument that makes it take the memory in MiB that the next one says, and end well once it has it.
const ALLOCATOR: &str = "allocator";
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
/// What `fill` writes, in MiB: several times what the tests grant.
const FILL_MIB: usize = 64;
/// The files or folders of `fill`: so deep a path is longer than a system takes in one call.
const FILL_PIECES: usize = 256;
/// The bytes in each of them.
const FILL_PIECE: usize = (FILL_MIB << 20) / FILL_PIECES;
/// The levels of `fill deep` that the host must end the module for: more than it counts. A system may refuse a path below them.
const DEEP_ENOUGH: usize = 40;
/// A folder's name of `fill deep`.
const DEEP_NAME: &str = "a-folder-with-a-long-name-so-that-few-of-them-make-a-long-path";
/// The device files of GPUs that compute.
const GPUS: [&str; 4] = ["/dev/dri/renderD128", "/dev/dri/renderD129", "/dev/nvidiactl", "/dev/kfd"];
/// The reports of `report thousands`.
const REPORTS: u32 = 20_000;
/// The time between two reports, and between a last report and what comes after it.
const REPORT_PAUSE: Duration = Duration::from_millis(20);
/// Longer than the kit holds a report back.
const REPORT_SENT: Duration = Duration::from_millis(200);
/// The messages written at once by a flood.
const BATCH: u32 = 1_000;
/// The messages between two marks of a flood.
const MARK: u32 = 100_000;
/// The kind byte of a link message that holds an event.
const DATA: u8 = 2;
/// The kind byte of the answer to a loopback test.
const LOOPBACK: u8 = 14;
/// The path of [ModuleApi::progress](eventfull_module_api::ModuleApi) in the trial contract, which mounts the module level first.
const PROGRESS: [u32; 2] = [0, 2];
/// A path the contract does not have.
const NOWHERE: [u32; 2] = [40, 2];

/// Whether the program stays when its input closes.
static STAYS: AtomicBool = AtomicBool::new(false);

/// How the module level answers a call of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// As the kit does.
    Honest,
    /// With an error.
    Error,
    /// Never.
    Never,
}

impl Answer {
    /// Whether to go on as the kit does, once this is not the answer.
    async fn give(self) -> Result<(), Error> {
        match self {
            Self::Honest => Ok(()),
            Self::Error => Err(Error::denied("asked to refuse")),
            Self::Never => std::future::pending().await,
        }
    }
}

/// The module level, honest or not.
pub struct Level {
    described: Described,
    /// How it answers `granted`.
    granted: Answer,
    /// How it answers `settled`.
    settled: Answer,
}

impl Level {
    /// The kit's level that says `shape`.
    fn honest(shape: ShapeOwned) -> Self {
        Self {
            described: Described::new(shape),
            granted: Answer::Honest,
            settled: Answer::Honest,
        }
    }
}

impl Module for Level {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        Module::shape(&self.described, cx).await
    }

    async fn granted(&self, cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        self.granted.give().await?;
        self.described.granted(cx, granted).await
    }

    async fn progress(&self, cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        self.described.progress(cx).await
    }

    async fn settled(&self, cx: &CallContext) -> Result<(), Error> {
        self.settled.give().await?;
        self.described.settled(cx).await
    }
}

/// The module.
pub struct Hostile {
    module: Level,
    counted: Counted,
}

impl Trialled for Hostile {
    type Module<'a> = &'a Level;

    fn module(&self) -> &Level {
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
        let module = &self.module.described;
        let worked = match order.split_once(' ') {
            Some(("report", how)) => report(module, how).await,
            Some(("long", how)) => long(module, how).await,
            _ if order == "hang" => std::future::pending().await,
            _ if order == "granted" => {
                for kind in module.grants() {
                    say(&format!("granted {kind:?}"));
                }
                say("granted all");
                true
            }
            _ => obey(&order),
        };
        Ok(worked)
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn fill(&self, _cx: &CallContext, len: u32) -> Result<Vec<u8>, Error> {
        Ok(vec![0x55; usize::try_from(len).unwrap_or(0)])
    }

    async fn work(&self, _cx: &CallContext, steps: u16, pause: Millis<u32>) -> Result<u16, Error> {
        work(&self.module.described, steps, pause).await;
        Ok(steps)
    }

    async fn take(&self, _cx: &CallContext, items: ItemSource<TailBytesOwned>) -> Result<(), Error> {
        self.counted.take(items).await;
        Ok(())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn taken(&self, _cx: &CallContext) -> Result<Taken, Error> {
        Ok(self.counted.taken())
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
        Some(arg) if arg == ALLOCATOR => {
            let mib = args.next().and_then(|mib| mib.to_str()?.parse().ok());
            if mib.is_some_and(allocate) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        // the options of every module: the shape file is the honest one, whatever the mode
        Some(_) => serve(Level::honest(shape())),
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
fn serve(module: Level) -> ExitCode {
    let code = served::run(Hostile { module, counted: Counted::default() }, &shape());
    if STAYS.load(Ordering::SeqCst) {
        thread::sleep(STAY_MAX);
    }
    code
}

/// Does what `mode` says, and serves if that leaves it something to serve.
fn misbehave(mode: Option<Mode>) -> ExitCode {
    let honest = Level::honest(shape());
    match mode {
        None => serve(honest),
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
            serve(Level::honest(other))
        }
        Some(Mode::Flood) => {
            drop(thread::spawn(|| {
                loop {
                    say_pid();
                }
            }));
            serve(honest)
        }
        Some(Mode::Child) => {
            say_pid();
            if let Err(error) = child(SLEEPER) {
                say(&format!("no child: {error}"));
            }
            serve(honest)
        }
        Some(Mode::GrantedRefused) => {
            say_pid();
            serve(Level { granted: Answer::Error, ..honest })
        }
        Some(Mode::GrantedSilent) => {
            say_pid();
            serve(Level { granted: Answer::Never, ..honest })
        }
        Some(Mode::SettledRefused) => serve(Level { settled: Answer::Error, ..honest }),
        Some(Mode::SettledSilent) => serve(Level { settled: Answer::Never, ..honest }),
        Some(Mode::Started) => match fs::write("started.txt", "started") {
            Ok(()) => serve(honest),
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
        "child-allocate" => child_allocate(rest).is_ok_and(|took| took),
        "env" => env().is_ok(),
        "pid" => {
            say_pid();
            true
        }
        "outlive" => outlive(),
        "handle" => rest.parse().is_ok_and(use_handle),
        "trace" => rest.parse().is_ok_and(trace),
        "traceme" => trace_me(),
        "peek" => rest.parse().is_ok_and(peek),
        "gpu" => GPUS.iter().any(|gpu| fs::OpenOptions::new().read(true).write(true).open(gpu).is_ok()),
        _ => write_much(name, rest),
    }
}

/// The orders that take room on the disk, or link to it.
fn write_much(name: &str, rest: &str) -> bool {
    match (name, rest) {
        ("link", how) => match how.split_once(' ') {
            Some(("symbolic", file)) => symbolic_link(Path::new(file)).is_ok(),
            Some(("hard", file)) => fs::hard_link(file, "hard-link").is_ok(),
            _ => false,
        },
        ("fill", "deleted") => fill_deleted().is_ok(),
        ("fill", how) => {
            let filled = match how {
                "many" => fill_many(),
                "large" => fill_large(),
                "deep" => fill_deep(),
                "sparse" => fill_sparse(),
                _ => return false,
            };
            if filled.is_ok() {
                say("filled");
                thread::sleep(STAY_MAX);
            }
            false
        }
        _ => write_messages(name),
    }
}

/// The orders that write to the link what nobody asked for.
fn write_messages(name: &str) -> bool {
    match name {
        "garbage" => output(&garbage()),
        "echoes" => {
            // how often to repeat and the number, both little endian: no data
            flood(&message(LOOPBACK, &[0; 8]))
        }
        "sidebands" => {
            let end = EventKindOwned::StreamSideband { path: path(PROGRESS), sideband: StreamSideband::FrameSync };
            flood(&event(0, end))
        }
        "events" => {
            let item = EventKindOwned::StreamData { path: path(NOWHERE), data: TailBytesOwned(vec![1; 16]) };
            flood(&[event(0, item), event(9_999, EventKindOwned::Written)].concat())
        }
        _ => false,
    }
}

/// Writes `messages` until the host closes its end, and says after each [MARK] times how often. It blocks the server's thread, so
/// nothing comes between them and nothing of the host is read.
fn flood(messages: &[u8]) -> bool {
    let batch = messages.repeat(usize::try_from(BATCH).unwrap_or(1));
    let mut sent: u32 = 0;
    while output(&batch) {
        sent = sent.saturating_add(BATCH);
        if sent.is_multiple_of(MARK) {
            say(&format!("sent {sent}"));
        }
    }
    false
}

/// A whole message of the link: its length with the kind byte, little endian, the kind, then `payload`.
fn message(kind: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len() + 1).unwrap_or(u32::MAX);
    [&len.to_le_bytes()[..], &[kind], payload].concat()
}

/// A message with an event.
fn event(seq: u32, kind: EventKindOwned) -> Vec<u8> {
    let event = EventOwned { seq: UVlq32(seq), result: Ok(kind) };
    let bytes = event.to_ww_bytes_owned().expect("a short event has a wire form");
    message(DATA, &bytes)
}

fn path(path: [u32; 2]) -> Vec<ResourceIndex> {
    resource_path(path).to_vec()
}

/// Reports in the way `how` says. Whether there is such a way.
async fn report(module: &Described, how: &str) -> bool {
    let step = |n: u32| ReportOwned { text: format!("Step {n}"), done: None };
    match how {
        "for-ever" => {
            let mut n = 0_u32;
            loop {
                module.report(step(n));
                n = n.wrapping_add(1);
                tokio::time::sleep(REPORT_PAUSE).await;
            }
        }
        "stops" => {
            for n in 0..3 {
                module.report(step(n));
                tokio::time::sleep(REPORT_SENT).await;
            }
            std::future::pending::<()>().await;
        }
        "thousands" => {
            let reports = (0..REPORTS).flat_map(|n| {
                let data = step(n).to_ww_bytes_owned().expect("a short report has a wire form");
                event(0, EventKindOwned::StreamData { path: path(PROGRESS), data: TailBytesOwned(data) })
            });
            return output(&reports.collect::<Vec<u8>>());
        }
        "controls" => {
            let text = "\u{1b}[31mred\r\n\u{202e}turned\0".to_owned();
            module.report(ReportOwned { text, done: None });
            tokio::time::sleep(REPORT_SENT).await;
        }
        "exit" => {
            module.report(step(0));
            tokio::time::sleep(REPORT_SENT).await;
            leave(EXIT_CODE);
        }
        _ => return false,
    }
    true
}

/// Works on a thread of its own in the way `how` says. Whether there is such a way.
async fn long(module: &Described, how: &str) -> bool {
    // whether it looks at its cancel, and whether it panics in the end
    let (careful, panics) = match how {
        "careful" => (true, false),
        "deaf" => (false, false),
        "panic" => (false, true),
        "panic-late" => (true, true),
        _ => return false,
    };
    module
        .long(move |work| {
            let start = Instant::now();
            while start.elapsed() < STAY_MAX && !(careful && work.is_cancelled()) {
                work.report(ReportOwned { text: "Working".into(), done: None });
                thread::sleep(REPORT_PAUSE);
                assert!(careful || !panics, "asked to panic at work");
            }
            assert!(!panics, "asked to panic at work");
        })
        .await;
    true
}

/// Asks the system not to end this program with the app. Whether it agreed.
#[cfg(target_os = "linux")]
fn outlive() -> bool {
    rustix::process::set_parent_process_death_signal(None).is_ok()
}

/// Attaches to the process `id` and lets go of it again. Whether it could.
#[cfg(target_os = "linux")]
fn trace(id: i32) -> bool {
    let id = nix::unistd::Pid::from_raw(id);
    if nix::sys::ptrace::attach(id).is_err() {
        return false;
    }
    // it stops for good without both
    nix::sys::wait::waitpid(id, None)
        .and_then(|_| nix::sys::ptrace::detach(id, None))
        .expect("the process goes on");
    true
}

/// Asks to be debugged by the program that started this one. Whether the system agreed.
#[cfg(target_os = "linux")]
fn trace_me() -> bool {
    nix::sys::ptrace::traceme().is_ok()
}

/// Whether the system lets this program read the memory of the process `id`. Nothing is at the address: a system that agrees says
/// so.
#[cfg(target_os = "linux")]
fn peek(id: i32) -> bool {
    use nix::sys::uio::{RemoteIoVec, process_vm_readv};

    let mut byte = [0];
    let nowhere = RemoteIoVec { base: 0, len: 1 };
    let read = process_vm_readv(nix::unistd::Pid::from_raw(id), &mut [io::IoSliceMut::new(&mut byte)], &[nowhere]);
    matches!(read, Ok(_) | Err(nix::errno::Errno::EFAULT))
}

/// Nothing to ask of another system.
#[cfg(not(target_os = "linux"))]
fn outlive() -> bool {
    false
}

/// Not tried on another system.
#[cfg(not(target_os = "linux"))]
fn trace(_id: i32) -> bool {
    false
}

/// Not tried on another system.
#[cfg(not(target_os = "linux"))]
fn trace_me() -> bool {
    false
}

/// Not tried on another system.
#[cfg(not(target_os = "linux"))]
fn peek(_id: i32) -> bool {
    false
}

/// Writes to the file of the handle `number`. Whether it is one of this program.
#[cfg(windows)]
fn use_handle(number: usize) -> bool {
    eventfull_testfork::write_to(number, b"by a module")
}

/// Other systems number no handles.
#[cfg(not(windows))]
fn use_handle(_number: usize) -> bool {
    false
}

/// Links to `file` by its name.
#[cfg(unix)]
fn symbolic_link(file: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(file, "symbolic-link")
}

/// Links to `file` by its name.
#[cfg(windows)]
fn symbolic_link(file: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(file, "symbolic-link")
}

/// Makes one long file with no data in it.
fn fill_sparse() -> io::Result<()> {
    let len = u64::try_from(FILL_MIB << 20).map_err(io::Error::other)?;
    fs::File::create("sparse.bin")?.set_len(len)
}

/// Writes many small files.
fn fill_many() -> io::Result<()> {
    for n in 0..FILL_PIECES {
        fs::write(format!("many-{n}.bin"), vec![0x55; FILL_PIECE])?;
    }
    Ok(())
}

/// Writes one large file.
fn fill_large() -> io::Result<()> {
    let mut file = fs::File::create("large.bin")?;
    for _ in 0..FILL_PIECES {
        file.write_all(&vec![0x55; FILL_PIECE])?;
    }
    Ok(())
}

/// Writes a file into each of many folders, one in the other. It goes along with them: the whole path is too long, and some file
/// systems refuse it early. [DEEP_ENOUGH] levels are all it needs.
fn fill_deep() -> io::Result<()> {
    for levels in 0..FILL_PIECES {
        if let Err(error) = one_deeper() {
            say(&format!("refused after {levels} levels: {error}"));
            return if levels >= DEEP_ENOUGH { Ok(()) } else { Err(error) };
        }
    }
    Ok(())
}

/// Goes into a new folder and writes a file there.
fn one_deeper() -> io::Result<()> {
    fs::create_dir(DEEP_NAME)?;
    std::env::set_current_dir(DEEP_NAME)?;
    fs::write("deep.bin", vec![0x55; FILL_PIECE])
}

/// Writes files that it removes and keeps open, so no look at the folder finds them. They go with the program.
fn fill_deleted() -> io::Result<()> {
    let mut held = vec![];
    for n in 0..FILL_PIECES {
        let name = PathBuf::from(format!("deleted-{n}.bin"));
        let mut file = fs::File::create(&name)?;
        fs::remove_file(&name)?;
        file.write_all(&vec![0x55; FILL_PIECE])?;
        held.push(file);
    }
    // kept to the end of the program
    drop(thread::spawn(move || {
        thread::sleep(STAY_MAX);
        drop(held);
    }));
    Ok(())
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
    // pipes without a name and no null device: a confined program may be refused those
    let ((its_input, input), (output, its_output)) = (io::pipe()?, io::pipe()?);
    drop(input);
    let child = Command::new(std::env::current_exe()?).arg(argument).stdin(its_input).stdout(its_output).spawn()?;
    let mut line = String::new();
    BufReader::new(output).read_line(&mut line)?;
    if line.is_empty() {
        return Err(io::Error::other("the sleeper ended"));
    }
    say(&format!("child {}", child.id()));
    Ok(())
}

/// Starts this program to take `mib` MiB. Whether it got them.
fn child_allocate(mib: &str) -> io::Result<bool> {
    let ((its_input, input), (_output, its_output)) = (io::pipe()?, io::pipe()?);
    drop(input);
    let status = Command::new(std::env::current_exe()?)
        .args([ALLOCATOR, mib])
        .stdin(its_input)
        .stdout(its_output)
        .status()?;
    Ok(status.success())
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

/// Writes `bytes` to standard output. Whether the host still takes them: it may have closed it, which is what it should do.
fn output(bytes: &[u8]) -> bool {
    let mut output = io::stdout();
    output.write_all(bytes).and_then(|()| output.flush()).is_ok()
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
