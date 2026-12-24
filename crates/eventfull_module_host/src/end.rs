//! A running module: a time limit on each call, and its end with everything it started.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::pin;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use std::{fmt, io};

use exact_units::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::folder::PrivateFolder;
use crate::link::{Link, ModuleInput, ModuleOutput, lock};

/// The bytes of standard error kept of a module, the last ones.
pub const SAID_MAX: usize = 64 << 10;

/// The bytes of standard error read at once.
const SAID_PIECE: usize = 8 << 10;

/// How long the host reads on after the end of a module. A program outside its group may hold standard error open.
const SAID_WAIT: Duration = Duration::from_millis(500);

/// How long an exit may take to show after the module closed its output.
const LEAVE_MAX: Duration = Duration::from_secs(1);

/// How long the answer to a call may take to be read after the module's exit was seen: it is in the pipe already.
const ANSWER_MAX: Duration = Duration::from_secs(1);

/// How long a killed module may take to be gone, its folders included. The system may hold a process that waits for a
/// broken disk for any time.
const GONE_MAX: Duration = Duration::from_secs(5);

/// How long the killed programs of a module's group are waited for.
#[cfg(unix)]
const CLEAR_MAX: Duration = Duration::from_secs(1);

/// The time between two looks at something the system gives no event for.
#[cfg(unix)]
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// A started module. Dropped without [end](Self::end), it is killed with the programs it started, as [end](Self::end)
/// tells. The drop does not wait: the folders of the module go a moment later.
///
/// The tokio runtime it was started on reads its pipes, so the module is killed when that runtime ends, whichever of the
/// two is dropped first.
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
        kill_with_runtime(&process, stage.clone());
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
    /// Dropped before it is done, it leaves the module running, and the module may still work on the call. A good answer
    /// is given also when the module ended right after it.
    ///
    /// An error of the client may be its last: it lets go of the link after a message it can't read, or when the module
    /// closed its side. Then the module is killed, this still gives the client's error, and the next call gives
    /// [EndReason::LinkLost].
    ///
    /// # Errors
    ///
    /// The module took longer or ended meanwhile. Then it is killed, and this gives how. Nothing can be called after:
    /// every later call gives the same end.
    pub async fn call<T, E>(
        &mut self,
        name: &'static str,
        limit: Duration,
        call: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, Box<Ended>> {
        let answer = self.wait(name, limit, call).await?;
        if answer.is_err() && (self.link.was_asked() || self.link.has_left()) {
            self.over = Some(EndReason::LinkLost);
            self.process.0.kill();
        }
        Ok(answer)
    }

    /// [Self::call], but a client that let go of the link does not end the module.
    pub(crate) async fn wait<T, E>(
        &mut self,
        name: &'static str,
        limit: Duration,
        call: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, Box<Ended>> {
        if let Some(reason) = self.over.clone() {
            return Err(Box::new(self.finish(reason).await));
        }
        let raced = {
            let mut call = pin!(timeout(limit, call));
            let mut exit = pin!(exited(&mut self.stage));
            let first = poll_fn(|cx| {
                if let Poll::Ready(answer) = call.as_mut().poll(cx) {
                    return Poll::Ready(answer.map_or(Raced::OutOfTime, Raced::Answer));
                }
                exit.as_mut().poll(cx).map(|()| Raced::Exited)
            })
            .await;
            match first {
                // it may have answered before it ended, and the client did not come to read that yet
                Raced::Exited => match timeout(ANSWER_MAX, call).await {
                    Ok(Ok(answer)) => Raced::Answer(answer),
                    Ok(Err(_)) | Err(_) => Raced::Exited,
                },
                first => first,
            }
        };
        let reason = match raced {
            Raced::Answer(answer) => {
                // the client may see the closed link before the system tells the exit: then its error says only that
                let broken = answer.is_err() && self.has_left();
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
    /// A module that ended before this was called gives [EndReason::ByItself], unless its client was dropped before that:
    /// the closed input asked it to end.
    ///
    /// On Unix this reaches the module itself and its process group. A program that left the group with `setsid` or
    /// `setpgid`, or that a module started after it left the group itself, may live on, in the module's confinement:
    /// [OpenPart::Detached](crate::OpenPart::Detached). On Windows the job holds every program the module started, but for
    /// one started in the moment before the module itself is put into the job: that one may live on, without the limit of
    /// memory.
    ///
    /// It takes the contract's time and at most a few seconds more. A process the system can't end by then, or a folder
    /// it can't remove, stays, and [Ended::status] may be `None`.
    pub async fn end(mut self) -> Ended {
        if let Some(reason) = self.over.clone() {
            return self.finish(reason).await;
        }
        let reason = if self.ended_unasked().await {
            EndReason::ByItself
        } else {
            self.link.close();
            if timeout(self.exit_max, exited(&mut self.stage)).await.is_ok() {
                EndReason::Asked
            } else {
                EndReason::Killed
            }
        };
        self.finish(reason).await
    }

    /// Whether the module closed its side of the link while nobody asked it to end.
    fn has_left(&self) -> bool {
        self.link.has_left() && !self.link.was_asked()
    }

    /// Whether the module ended while nobody asked it to. The watching thread may not have told yet, so the system and
    /// the link are asked too.
    async fn ended_unasked(&mut self) -> bool {
        if self.link.was_asked() {
            return false;
        }
        let ended = !matches!(*self.stage.borrow(), Stage::Runs) || lock(&self.process.0.group).has_ended();
        ended || (self.has_left() && timeout(LEAVE_MAX, exited(&mut self.stage)).await.is_ok())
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

/// Kills `process` once the runtime of the caller ends, if the module still runs then.
///
/// Tokio reads the pipes of a process on Windows with calls that wait in its threads, and a dropped runtime waits for
/// those threads without a limit. Only the end of the module ends such a call. A runtime drops its tasks before it waits.
fn kill_with_runtime(process: &Handle, mut stage: watch::Receiver<Stage>) {
    let process = Handle(Arc::clone(&process.0));
    // nobody waits for it: it ends with the module or with the runtime
    drop(tokio::spawn(async move {
        exited(&mut stage).await;
        drop(process);
    }));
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

    /// Kills every process of the group, and the first one wherever it is: it may have moved to another group itself.
    fn kill(&mut self) {
        use rustix::process::{Signal, kill_process, kill_process_group};

        if let Some(leader) = self.leader {
            for killed in [kill_process_group(leader, Signal::KILL), kill_process(leader, Signal::KILL)] {
                match killed {
                    // an error says that there is nothing left to kill
                    Ok(()) | Err(_) => {}
                }
            }
        }
    }

    /// Whether the first process ended, as far as the system tells at once.
    fn has_ended(&self) -> bool {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        self.leader.is_none_or(|leader| matches!(waitid(WaitId::Pid(leader), options), Ok(Some(_))))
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
        let start = std::time::Instant::now();
        // the id stays the group's for as long as one of its processes is there
        while waited.is_ok() && rustix::process::test_kill_process_group(leader).is_ok() && start.elapsed() < CLEAR_MAX {
            std::thread::sleep(LOOK_AGAIN);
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

    /// Whether the job is closed. A process that ended a moment ago is only seen by the watching thread and the link.
    fn has_ended(&self) -> bool {
        self.job.is_none()
    }

    /// Waits for the end of `child` and ends what it left in its job. A closed job ends its processes with the exit code
    /// 0, which reads as a success, so a module the host killed has no status.
    fn wait(group: &Mutex<Self>, child: &mut Child) -> Option<ExitStatus> {
        let status = child.wait().ok();
        let mut group = lock(group);
        let killed = group.has_ended();
        group.kill();
        if killed { None } else { status }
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
    folders: PrivateFolder,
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
pub(crate) fn launch(
    mut command: Command,
    name: String,
    memory: Option<Bytes<u64>>,
    folders: PrivateFolder,
) -> io::Result<(Launched, Watched)> {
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
        drop(folders);
        stage.send_replace(Stage::Gone(status));
    }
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
    /// What the system says of the process. `None`: it could not be asked, did not tell in time, or is Windows and the
    /// host killed the module, which has no status of its own there.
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
    /// The link broke while the module ran: it closed its side, sent what is no message or said that it leaves, or the
    /// client was dropped before the call. The error of the call before tells more.
    LinkLost,
    /// It wrote more into its working folder than the person granted.
    TooMuchWritten {
        /// What it may write.
        limit: Bytes<u64>,
    },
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
            EndReason::LinkLost => f.write_str("the link to the module broke, and it was ended"),
            EndReason::TooMuchWritten { limit } => write!(f, "the module wrote more than {} bytes of files and was ended", limit.get()),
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
        let text = text_of(&[&vec![0; SAID_MAX]]);
        assert!(text.len() <= SAID_MAX && text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
    }

    /// Longer than any test waits when all is well: only a hang reaches it.
    #[cfg(unix)]
    const HANG_MAX: Duration = Duration::from_secs(20);
    /// Set for this test program when it plays a module that leaves its group.
    #[cfg(unix)]
    const LEAVES_GROUP: &str = "EVENTFULL_TEST_LEAVES_GROUP";

    /// `command` started as a module, but without a relay: nothing keeps it from starting programs or changing its group.
    #[cfg(unix)]
    fn unconfined(mut command: Command, work: &std::path::Path) -> (Launched, Watched) {
        use std::process::Stdio;

        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let folders = PrivateFolder::make(work).expect("a folder");
        launch(command, "plain".into(), None, folders).expect("it starts")
    }

    /// `sh` with `script`.
    #[cfg(unix)]
    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    /// The lines of `errors`. They end once no process has it open any more, also where nobody clears up a dead one.
    #[cfg(unix)]
    fn lines(errors: ChildStderr) -> std::sync::mpsc::Receiver<String> {
        use std::io::BufRead;

        let (line, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for read in io::BufReader::new(errors).lines() {
                if line.send(read.expect("a line")).is_err() {
                    return;
                }
            }
        });
        lines
    }

    #[cfg(unix)]
    #[test]
    fn the_kill_reaches_the_child_of_a_module() {
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        let work = tempfile::tempdir().expect("a work folder");
        // the shell waits for its child, so both hold standard error open
        let (launched, watched) = unconfined(sh("sleep 60 & echo started >&2; wait"), work.path());
        let Launched { process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("started"));
        drop(process);
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "both are gone");
        watching.join().expect("it was waited for");
    }

    #[cfg(unix)]
    #[test]
    fn a_child_left_by_a_module_that_ended_is_killed() {
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("sleep 60 & echo started >&2"), work.path());
        // held to the end, so only the watching thread kills
        let Launched { process: _process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("started"));
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "the child is gone");
        watching.join().expect("it was waited for");
    }

    /// The test starts itself again as the module, which moves to the group of its parent.
    #[cfg(unix)]
    #[test]
    fn a_module_that_left_its_own_group_is_killed() {
        use std::io::Write;
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        use rustix::process::{getpgid, getppid, setpgid};

        if std::env::var_os(LEAVES_GROUP).is_some() {
            let group = getpgid(getppid()).expect("the group of the parent");
            setpgid(None, Some(group)).expect("another group");
            io::stderr().write_all(b"left\n").expect("standard error");
            std::thread::sleep(HANG_MAX * 3);
            return;
        }
        let mut command = Command::new(std::env::current_exe().expect("this program"));
        command
            .args(["--exact", "end::tests::a_module_that_left_its_own_group_is_killed", "--nocapture"])
            .env(LEAVES_GROUP, "1");
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(command, work.path());
        let Launched { process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("left"));
        drop(process);
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "it is gone");
        watching.join().expect("it was waited for");
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_the_watching_thread_did_not_tell_yet_is_no_answer_to_the_end() {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("exit 3"), work.path());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = runtime.block_on(async {
            // the client's ends are held: neither side closes the link
            let (running, _output, _input) = Running::of(launched, HANG_MAX).await.expect("its pipes");
            let start = std::time::Instant::now();
            while !lock(&running.process.0.group).has_ended() {
                assert!(start.elapsed() < HANG_MAX, "it ends");
                std::thread::sleep(LOOK_AGAIN);
            }
            let mut end = pin!(running.end());
            // the end is asked for while nobody has waited for the process
            let asked = poll_fn(|cx| Poll::Ready(end.as_mut().poll(cx).is_pending())).await;
            assert!(asked, "it waits until the folders are gone");
            let watching = std::thread::spawn(|| watched.run());
            let ended = end.await;
            watching.join().expect("it was waited for");
            ended
        });
        assert_eq!(ended.reason, EndReason::ByItself);
        assert_eq!(ended.status.and_then(|status| status.code()), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn a_module_that_closes_its_output_and_stays_is_ended() {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("exec >&-; sleep 60"), work.path());
        let watching = std::thread::spawn(|| watched.run());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = runtime.block_on(async {
            let (mut running, mut output, _input) = Running::of(launched, HANG_MAX).await.expect("its pipes");
            // what the client does all the time
            let read = timeout(HANG_MAX, output.read(&mut [0])).await.expect("it closes its output");
            assert_eq!(read.expect("no error"), 0);
            let answer = running.call("ping", HANG_MAX, async { Err::<(), _>("no link") }).await;
            assert_eq!(answer.expect("the client's error comes first"), Err("no link"));
            let again = running.call("ping", HANG_MAX, async { Err::<(), _>("no link") }).await;
            again.expect_err("it was ended")
        });
        assert_eq!(ended.reason, EndReason::LinkLost);
        watching.join().expect("it was waited for");
    }
}
