//! A running module: a time limit on each call, and its end with everything it started.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::pin;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};
use std::{fmt, fs, io, thread};

use exact_units::Bytes;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::link::{Link, ModuleInput, ModuleOutput, lock};

/// The bytes of standard error kept of a module, the last ones.
pub const SAID_MAX: usize = 64 << 10;

/// The bytes of standard error read at once.
const SAID_PIECE: usize = 8 << 10;

/// How long the host reads on after the end of a module. A program outside its group may hold standard error open.
const SAID_WAIT: Duration = Duration::from_millis(500);

/// How long an exit may take to show after the module closed its output.
const LEAVE_MAX: Duration = Duration::from_secs(1);

/// How long a killed module may take to be gone, its folders included. The system may hold a process that waits for a
/// broken disk for any time.
const GONE_MAX: Duration = Duration::from_secs(5);

/// How long the killed programs of a module's group are waited for, and how long its folders are tried to be removed.
const CLEAR_MAX: Duration = Duration::from_secs(1);

/// The time between two looks at something the system gives no event for.
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// A started module. Dropped without [end](Self::end), it is killed with the programs it started, as [end](Self::end)
/// tells. The drop does not wait: the folders of the module go a moment later.
pub struct Running {
    /// The program's name.
    name: String,
    process: Handle,
    stage: watch::Receiver<Stage>,
    link: Arc<Link>,
    said: Said,
    /// How long it may take to end by itself.
    exit_max: Duration,
    /// Why it was ended, once it was.
    over: Option<EndReason>,
}

impl fmt::Debug for Running {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Running")
            .field("name", &self.name)
            .field("id", &self.process.0.id)
            .finish_non_exhaustive()
    }
}

/// What came first of a call.
enum Raced<T> {
    Answer(T),
    OutOfTime,
    Exited,
}

impl Running {
    /// The running module and its pipes, on the tokio runtime of the caller.
    ///
    /// # Errors
    ///
    /// A pipe can't be read on the runtime. Then the module is gone.
    pub(crate) async fn of(launched: Launched, exit_max: Duration) -> io::Result<(Self, ModuleOutput, ModuleInput)> {
        let Launched { name, process, mut stage, input, output, errors } = launched;
        let pipes = tokio::process::ChildStdin::from_std(input).and_then(|input| {
            let output = tokio::process::ChildStdout::from_std(output)?;
            Ok((input, output, tokio::process::ChildStderr::from_std(errors)?))
        });
        let (input, output, errors) = match pipes {
            Ok(pipes) => pipes,
            Err(cause) => {
                process.0.kill();
                gone(&mut stage).await;
                return Err(cause);
            }
        };
        let link = Link::new(input);
        let running = Self {
            name,
            process,
            stage,
            link: Arc::clone(&link),
            said: Said::read(errors),
            exit_max,
            over: None,
        };
        Ok((running, ModuleOutput { pipe: output, link: Arc::clone(&link) }, ModuleInput(link)))
    }

    /// Waits for `call`, named `name` in messages, at most `limit`.
    ///
    /// Dropped before it is done, it leaves the module running, and the module may still work on the call.
    ///
    /// # Errors
    ///
    /// The module took longer or ended meanwhile. Then it is killed, and this gives how. Nothing can be called after:
    /// every later call gives the same end.
    pub async fn call<T>(&mut self, name: &'static str, limit: Duration, call: impl Future<Output = T>) -> Result<T, Box<Ended>> {
        if let Some(reason) = self.over.clone() {
            return Err(Box::new(self.finish(reason).await));
        }
        let raced = {
            let mut call = pin!(timeout(limit, call));
            let mut exit = pin!(exited(&mut self.stage));
            poll_fn(|cx| {
                if let Poll::Ready(answer) = call.as_mut().poll(cx) {
                    return Poll::Ready(answer.map_or(Raced::OutOfTime, Raced::Answer));
                }
                exit.as_mut().poll(cx).map(|()| Raced::Exited)
            })
            .await
        };
        let reason = match raced {
            Raced::Answer(answer) => {
                // the client may see the closed link before the system tells the exit: then the answer is only its error
                let broken = self.link.has_left() && !self.link.was_asked();
                if !broken || timeout(LEAVE_MAX, exited(&mut self.stage)).await.is_err() {
                    return Ok(answer);
                }
                EndReason::ByItself
            }
            Raced::OutOfTime => EndReason::OutOfTime { call: name, limit },
            Raced::Exited => EndReason::ByItself,
        };
        Err(Box::new(self.finish(reason).await))
    }

    /// Ends the module: closes its input, waits for as long as its contract gives, then kills what is left of it and
    /// of the programs it started. Its folders are removed after that. A contract's safe stop is a [call](Self::call)
    /// the contract's host makes before.
    ///
    /// Drop the client first: the input is closed here even when it is kept, and its calls fail from then on.
    ///
    /// On Unix this reaches the module's process group. A program that left the group with `setsid` or `setpgid` may
    /// live on, in the module's confinement: [OpenPart::Detached](crate::OpenPart::Detached). On Windows the job holds
    /// every program the module started.
    ///
    /// It takes the contract's time and at most a few seconds more. A process the system can't end by then, or a folder
    /// it can't remove, stays, and [Ended::status] may be `None`.
    pub async fn end(mut self) -> Ended {
        if let Some(reason) = self.over.clone() {
            return self.finish(reason).await;
        }
        let runs = matches!(*self.stage.borrow(), Stage::Runs);
        let reason = if runs || self.link.was_asked() {
            self.link.close();
            if timeout(self.exit_max, exited(&mut self.stage)).await.is_ok() {
                EndReason::Asked
            } else {
                EndReason::Killed
            }
        } else {
            EndReason::ByItself
        };
        self.finish(reason).await
    }

    /// What the module wrote to standard error so far, at most the last [SAID_MAX] bytes, without control characters
    /// but the line feed.
    pub fn said(&self) -> String {
        self.said.text()
    }

    /// Kills what is left and tells how it ended. Called again, it tells the same.
    pub(crate) async fn finish(&mut self, reason: EndReason) -> Ended {
        self.over = Some(reason.clone());
        self.process.0.kill();
        self.link.close();
        let status = gone(&mut self.stage).await;
        self.said.drain().await;
        Ended { reason, status, said: self.said.text() }
    }
}

/// Waits until the module's process ended, by itself or killed.
async fn exited(stage: &mut watch::Receiver<Stage>) {
    // an error says that the watching thread is gone, which it is only after the process
    drop(stage.wait_for(|stage| !matches!(stage, Stage::Runs)).await);
}

/// Waits at most [GONE_MAX] until nothing is left of the module. Its status, if the system told it by then.
async fn gone(stage: &mut watch::Receiver<Stage>) -> Option<ExitStatus> {
    // out of time: the stage below says how far it came
    drop(timeout(GONE_MAX, stage.wait_for(|stage| matches!(stage, Stage::Gone(_)))).await);
    match *stage.borrow() {
        Stage::Runs => None,
        Stage::Exited(status) | Stage::Gone(status) => status,
    }
}

/// How far the end of a module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Its process runs.
    Runs,
    /// Its process ended, and its group was killed.
    Exited(Option<ExitStatus>),
    /// Its group and its folders are gone, as far as the system let them.
    Gone(Option<ExitStatus>),
}

/// The process of a module, killed when this drops. Needs no runtime and does not wait.
pub(crate) struct Handle(Arc<Process>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// The process of a module, shared by [Running] and the thread that watches it.
struct Process {
    id: u32,
    group: Mutex<Group>,
}

impl Process {
    /// Kills the module and the programs it started. After its end this does nothing.
    fn kill(&self) {
        lock(&self.group).kill();
    }
}

/// The process group of a module, whose id is that of its first process.
#[cfg(unix)]
struct Group {
    /// `None` once the first process was waited for: from then on the id may belong to another program.
    leader: Option<rustix::process::Pid>,
}

#[cfg(unix)]
impl Group {
    /// Starts `command` in a group of its own. On Unix the relay limits the memory.
    fn spawn(command: &mut Command, _memory: Option<Bytes<u64>>) -> io::Result<(Child, Self)> {
        use std::os::unix::process::CommandExt;

        let child = command.process_group(0).spawn()?;
        let leader = Some(rustix::process::Pid::from_child(&child));
        Ok((child, Self { leader }))
    }

    /// Kills every process of the group.
    fn kill(&mut self) {
        if let Some(leader) = self.leader {
            // an error says that there is nothing left to kill
            drop(rustix::process::kill_process_group(leader, rustix::process::Signal::KILL));
        }
    }

    /// Waits for the end of `child`, kills what it leaves in its group, and only then lets the system reuse its id.
    fn wait(group: &Mutex<Self>, child: &mut Child) -> Option<ExitStatus> {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let leader = rustix::process::Pid::from_child(child);
        let waited = loop {
            match waitid(WaitId::Pid(leader), WaitIdOptions::EXITED | WaitIdOptions::NOWAIT) {
                Err(rustix::io::Errno::INTR) => {}
                waited => break waited,
            }
        };
        let status = {
            let mut group = lock(group);
            // an error: the app lets the system reap its children, so the id may be another program's already
            if waited.is_ok() {
                group.kill();
            }
            group.leader = None;
            // the process ended, so this does not wait
            child.wait().ok()
        };
        let start = Instant::now();
        // the id stays the group's for as long as one of its processes is there
        while waited.is_ok() && rustix::process::test_kill_process_group(leader).is_ok() && start.elapsed() < CLEAR_MAX {
            thread::sleep(LOOK_AGAIN);
        }
        status
    }
}

/// The job of a module: its processes end when the job closes.
#[cfg(windows)]
struct Group {
    /// `None` once the job is closed.
    job: Option<job_limits::Guard>,
}

#[cfg(windows)]
impl Group {
    /// Starts `command` in a job of its own with at most `memory` per process.
    fn spawn(command: &mut Command, memory: Option<Bytes<u64>>) -> io::Result<(Child, Self)> {
        let mut limits = job_limits::Limits::new();
        if let Some(memory) = memory {
            limits = limits.process_memory(memory.get());
        }
        let (child, job) = limits.spawn(command)?;
        Ok((child, Self { job: Some(job) }))
    }

    /// Closes the job, which ends every process in it.
    fn kill(&mut self) {
        drop(self.job.take());
    }

    /// Waits for the end of `child` and ends what it left in its job.
    fn wait(group: &Mutex<Self>, child: &mut Child) -> Option<ExitStatus> {
        let status = child.wait().ok();
        lock(group).kill();
        status
    }
}

/// A module just started, before a runtime reads its pipes. Dropped, it is killed.
pub(crate) struct Launched {
    name: String,
    process: Handle,
    stage: watch::Receiver<Stage>,
    input: ChildStdin,
    output: ChildStdout,
    errors: ChildStderr,
}

/// What the watching thread does after the start: it waits for the end of the module and clears up behind it.
pub(crate) struct Watched {
    child: Child,
    process: Arc<Process>,
    stage: watch::Sender<Stage>,
    folders: TempDir,
}

/// Starts `command`, whose three standard streams are pipes, as the program `name` with at most `memory`. `folders`
/// go after its end.
///
/// The caller is the thread that then runs [Watched::run], and must live as long as the module: Linux ends the module
/// when the thread that started it ends.
///
/// # Errors
///
/// The process can't be started. Then `folders` are gone.
pub(crate) fn launch(mut command: Command, name: String, memory: Option<Bytes<u64>>, folders: TempDir) -> io::Result<(Launched, Watched)> {
    let (mut child, group) = Group::spawn(&mut command, memory)?;
    let process = Arc::new(Process { id: child.id(), group: Mutex::new(group) });
    let handle = Handle(Arc::clone(&process));
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (stage, seen) = watch::channel(Stage::Runs);
    let watched = Watched { child, process, stage, folders };
    let (Some(input), Some(output), Some(errors)) = pipes else {
        drop(handle);
        watched.run();
        return Err(io::Error::other("the pipes of the process were not made"));
    };
    Ok((Launched { name, process: handle, stage: seen, input, output, errors }, watched))
}

impl Watched {
    /// Waits for the end of the module, then ends the programs it left and removes its folders.
    pub(crate) fn run(self) {
        let Self { mut child, process, stage, folders } = self;
        let status = Group::wait(&process.group, &mut child);
        stage.send_replace(Stage::Exited(status));
        remove(folders);
        stage.send_replace(Stage::Gone(status));
    }
}

/// Removes `folders`. Tries for [CLEAR_MAX]: Windows keeps the files of a process for a moment after its end.
fn remove(folders: TempDir) {
    let start = Instant::now();
    while fs::remove_dir_all(folders.path()).is_err() && folders.path().exists() && start.elapsed() < CLEAR_MAX {
        thread::sleep(LOOK_AGAIN);
    }
    // tries once more; what the system still refuses stays
    drop(folders);
}

/// The standard error of a module, read all the time so that the module never waits for it.
struct Said {
    tail: Arc<Mutex<Tail>>,
    /// `None` once the reading ended.
    reader: Option<JoinHandle<()>>,
}

impl Said {
    /// Reads `errors` on the runtime of the caller.
    fn read(errors: impl AsyncRead + Send + Unpin + 'static) -> Self {
        let tail = Arc::new(Mutex::new(Tail::default()));
        let reader = tokio::spawn(read_all(errors, Arc::clone(&tail)));
        Self { tail, reader: Some(reader) }
    }

    /// The kept bytes as text.
    fn text(&self) -> String {
        let tail = lock(&self.tail).clone();
        tail.into_text()
    }

    /// Waits at most [SAID_WAIT] for the end of standard error, then stops reading.
    async fn drain(&mut self) {
        if let Some(reader) = self.reader.as_mut() {
            if timeout(SAID_WAIT, &mut *reader).await.is_err() {
                reader.abort();
            }
            self.reader = None;
        }
    }
}

impl Drop for Said {
    fn drop(&mut self) {
        if let Some(reader) = &self.reader {
            reader.abort();
        }
    }
}

/// Reads `errors` to its end into `tail`.
async fn read_all(mut errors: impl AsyncRead + Unpin, tail: Arc<Mutex<Tail>>) {
    let mut piece = vec![0; SAID_PIECE];
    // an error ends the reading like the end of the pipe: the module's exit tells the rest
    while let Ok(read @ 1..) = errors.read(&mut piece).await {
        lock(&tail).push(piece.get(..read).unwrap_or_default());
    }
}

/// The last [SAID_MAX] bytes of a stream.
#[derive(Debug, Clone, Default)]
struct Tail {
    bytes: VecDeque<u8>,
    /// Whether bytes before the kept ones were dropped.
    cut: bool,
}

impl Tail {
    /// Adds `piece` and drops what is too much at the front.
    fn push(&mut self, piece: &[u8]) {
        self.bytes.extend(piece);
        let over = self.bytes.len().saturating_sub(SAID_MAX);
        if over > 0 {
            self.bytes.drain(..over);
            self.cut = true;
        }
    }

    /// The bytes as text of at most [SAID_MAX] bytes, begun at a whole character. Characters that could change how the
    /// text around them is shown are replaced.
    fn into_text(self) -> String {
        let bytes = Vec::from(self.bytes);
        // of a character cut in two at most three bytes are left, each 0b10xx_xxxx
        let rest = if self.cut {
            bytes.iter().take(3).take_while(|byte| **byte & 0b1100_0000 == 0b1000_0000).count()
        } else {
            0
        };
        let text = String::from_utf8_lossy(bytes.get(rest..).unwrap_or_default()).replace("\r\n", "\n");
        let mut text: String = text.chars().map(harmless).collect();
        // a replacement is longer than what it stands for
        let start = text.ceil_char_boundary(text.len().saturating_sub(SAID_MAX));
        text.drain(..start);
        text
    }
}

/// `c`, or what stands for it when it is a control character or turns the direction of a text.
fn harmless(c: char) -> char {
    match c {
        '\n' => c,
        '\t' => ' ',
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
        c if c.is_control() => char::REPLACEMENT_CHARACTER,
        c => c,
    }
}

/// How a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ended {
    /// Why.
    pub reason: EndReason,
    /// What the system says of the process. `None`: it could not be asked, or did not tell in time.
    pub status: Option<ExitStatus>,
    /// What it wrote to standard error, as [Running::said].
    pub said: String,
}

/// Why a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndReason {
    /// The host asked, and it ended by itself in time.
    Asked,
    /// The host asked, and it had to be killed.
    Killed,
    /// A call took longer than its limit.
    OutOfTime {
        /// The call.
        call: &'static str,
        /// Its limit.
        limit: Duration,
    },
    /// It ended while the host still needed it: a crash, or a limit of the system.
    ByItself,
    /// It answered with another shape than the person allowed.
    OtherShape,
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.reason {
            EndReason::Asked => f.write_str("the module ended"),
            EndReason::Killed => f.write_str("the module did not end by itself and was killed"),
            EndReason::OutOfTime { call, limit } => {
                write!(f, "the module did not answer {call} within {} ms and was ended", limit.as_millis())
            }
            EndReason::ByItself => match self.status {
                Some(status) => write!(f, "the module ended by itself: {status}"),
                None => f.write_str("the module ended by itself"),
            },
            EndReason::OtherShape => f.write_str("the module says something else about itself than its shape file, and was ended"),
        }
    }
}

impl std::error::Error for Ended {}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(pieces: &[&[u8]]) -> String {
        let mut tail = Tail::default();
        for piece in pieces {
            tail.push(piece);
        }
        tail.into_text()
    }

    #[test]
    fn a_flood_keeps_only_the_last_bytes() {
        let mut tail = Tail::default();
        for _ in 0..100 {
            tail.push(&[b'a'; SAID_PIECE]);
            assert!(tail.bytes.len() <= SAID_MAX);
        }
        tail.push(b"the end");
        let text = tail.into_text();
        assert_eq!(text.len(), SAID_MAX);
        assert!(text.ends_with("athe end"));
    }

    #[test]
    fn a_cut_text_begins_at_a_whole_character() {
        // 4 bytes each, and one byte that moves the cut into a character
        let text = text_of(&["\u{1F980}".repeat(SAID_MAX / 4).as_bytes(), b"."]);
        assert_eq!(text.len(), SAID_MAX - 3);
        assert!(text.starts_with('\u{1F980}') && text.ends_with("\u{1F980}."));
    }

    #[test]
    fn a_text_that_was_not_cut_keeps_its_wrong_bytes_visible() {
        assert_eq!(text_of(&[b"\x80a"]), "\u{FFFD}a");
    }

    #[test]
    fn a_character_in_two_pieces_is_whole() {
        assert_eq!(text_of(&[b"\xC3", b"\xA9"]), "\u{E9}");
    }

    #[test]
    fn control_characters_are_replaced_except_the_line_feed() {
        assert_eq!(text_of(&[b"a\r\nb\tc\x1B[2J\0\n"]), "a\nb c\u{FFFD}[2J\u{FFFD}\n");
        assert_eq!(text_of(&["x\u{202E}y\u{9B}z".as_bytes()]), "x\u{FFFD}y\u{FFFD}z");
    }

    #[test]
    fn replaced_bytes_do_not_make_the_text_longer() {
        let text = text_of(&[&[0; SAID_MAX]]);
        assert!(text.len() <= SAID_MAX && text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
    }
}
