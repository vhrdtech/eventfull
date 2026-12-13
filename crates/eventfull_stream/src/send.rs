//! The node's end: a run file's closed stretches into frames.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eventfull_core::ProjectId;
use eventfull_store::ProjectFile;
use ww_tape::piece::TAIL_LEN;

use crate::files::{self, ClosedWalk};
use crate::StreamError;
#[cfg(doc)]
use crate::frame::{FRAME_BYTES_MAX, FRAME_BYTES_MIN};
use crate::frame::{BYTES_HEAD, FILES_MAX, FRAME_BYTES_DEFAULT, FileName, Frame, Held, check_frame_bytes_max};

/// How a [RunSender] sends.
#[derive(Debug, Clone, Copy)]
pub struct SendOptions {
    /// Most bytes of a frame after its length prefix, between [FRAME_BYTES_MIN] and [FRAME_BYTES_MAX]: what the
    /// transport carries in one message.
    pub frame_bytes_max: usize,
}

impl Default for SendOptions {
    fn default() -> Self {
        Self { frame_bytes_max: FRAME_BYTES_DEFAULT }
    }
}

/// Sends the run file at a path, written by another process or by this one, as its stretches close: started by the
/// receiver's hello, from where the receiver's copy ends.
///
/// [Self::take] each frame the receiver sends, then [Self::next] while it gives frames to send; when it gives none,
/// nothing new is closed: call it again later (after a [RunFile](eventfull_store::RunFile) cut, or on a timer).
/// [Self::finish] once the run file is closed for good: the sender ends the stream after its last stretch.
#[derive(Debug)]
pub struct RunSender {
    path: PathBuf,
    project: ProjectId,
    data_bytes_max: usize,
    files: BTreeMap<FileName, Sending>,
    state: State,
    /// The files of the hello being taken, while more come
    hello: Vec<Held>,
    /// What this round sends: each file with closed bytes to send, up to the end it had when the round began
    round: Vec<(FileName, u64)>,
    /// The stretch being sent: its file, how far it is sent, and its end
    current: Option<(FileName, u64, u64)>,
    finished: bool,
    buf: Vec<u8>,
}

/// One file being sent.
#[derive(Debug)]
struct Sending {
    walk: ClosedWalk,
    /// How far the receiver's copy holds, or will once the frames sent arrive
    sent: u64,
}

/// What [RunSender::next_stretch] found.
enum Pick {
    /// Nothing closed is left to send now
    Nothing,
    /// A stretch, in [RunSender::current]
    Stretch,
    /// The run file is sent whole
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Waiting for the receiver's hello
    Hello,
    /// Its start is next
    Start,
    Sending,
    /// The end is sent: waiting for the receiver's done
    Ended,
    Done,
}

impl RunSender {
    /// Send the run file at `path`, whose project file is there.
    pub fn open(path: &Path, options: SendOptions) -> Result<Self, StreamError> {
        let frame_bytes_max = check_frame_bytes_max(options.frame_bytes_max)?;
        let project = ProjectFile::read_id(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            project,
            data_bytes_max: frame_bytes_max - BYTES_HEAD,
            files: BTreeMap::new(),
            state: State::Hello,
            hello: Vec::new(),
            round: Vec::new(),
            current: None,
            finished: false,
            buf: Vec::new(),
        })
    }

    /// The project of the run file.
    pub fn project(&self) -> ProjectId {
        self.project
    }

    /// The run file is closed for good: once what it holds is sent, the stream ends. Its every byte must then be
    /// closed: a file with bytes after its last tail is [StreamError::Unclosed].
    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// Whether the end is sent and the receiver's done is awaited.
    pub fn is_ended(&self) -> bool {
        self.state == State::Ended
    }

    /// Whether the receiver said it holds the whole run file.
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// Take frame `frame` (a frame's body) from the receiver. Its hello starts the stream again from where its copy
    /// ends, also after a lost connection; a copy that isn't a prefix of the file here is [StreamError::Diverged].
    pub fn take(&mut self, frame: &[u8]) -> Result<(), StreamError> {
        match Frame::decode(frame)? {
            Frame::Hello { expect, files, more } => {
                if let Some(expected) = expect.filter(|p| *p != self.project) {
                    return Err(StreamError::OtherProject { expected, found: self.project });
                }
                if self.hello.len() + files.len() > FILES_MAX {
                    return Err(StreamError::TooLarge { what: "files in a hello" });
                }
                self.hello.extend(files);
                if !more {
                    self.resume()?;
                }
                Ok(())
            }
            Frame::Done if self.state == State::Ended => {
                self.state = State::Done;
                Ok(())
            }
            Frame::Refused { why } => Err(StreamError::Peer(why.to_owned())),
            _ => Err(StreamError::Protocol("the sender takes a hello, a done or a refusal")),
        }
    }

    /// Start again from the receiver's copy that the hello taken names.
    fn resume(&mut self) -> Result<(), StreamError> {
        let held = core::mem::take(&mut self.hello);
        for s in self.files.values_mut() {
            s.sent = 0;
        }
        for h in held {
            let path = files::path_of(&self.path, h.file);
            let s = self.files.entry(h.file).or_insert_with(Sending::new);
            s.walk.walk(&path)?;
            if h.end > 0 {
                let mut tail = [0; TAIL_LEN];
                if !s.walk.is_tail_end(h.end) || h.tail.len() != TAIL_LEN {
                    return Err(StreamError::Diverged { path });
                }
                files::read_at(&path, h.end - TAIL_LEN as u64, &mut tail)?;
                if tail[..] != h.tail[..] {
                    return Err(StreamError::Diverged { path });
                }
            }
            s.sent = h.end;
        }
        self.round.clear();
        self.current = None;
        self.state = State::Start;
        Ok(())
    }

    /// Append the next frame to send to `out`; false when there is none now. Each round measures the project file,
    /// then sends what is closed in each stream file and only then the project file's stretches, up to where it was
    /// closed when measured: what the project file names of a stream file was closed in it before.
    pub fn next(&mut self, out: &mut Vec<u8>) -> Result<bool, StreamError> {
        match self.state {
            State::Hello | State::Ended | State::Done => return Ok(false),
            State::Start => {
                Frame::Start { project: self.project }.encode(out);
                self.state = State::Sending;
                return Ok(true);
            }
            State::Sending => {}
        }
        if self.current.is_none() {
            match self.next_stretch()? {
                Pick::Nothing => return Ok(false),
                Pick::End => {
                    Frame::End.encode(out);
                    self.state = State::Ended;
                    return Ok(true);
                }
                Pick::Stretch => {}
            }
        }
        let (file, at, end) = self.current.expect("a stretch is picked");
        if at == end {
            Frame::Closed { file, end }.encode(out);
            if let Some(s) = self.files.get_mut(&file) {
                s.sent = end;
            }
            self.current = None;
            return Ok(true);
        }
        let n = usize::try_from(end - at).map_or(self.data_bytes_max, |n| n.min(self.data_bytes_max));
        self.buf.resize(n, 0);
        files::read_at(&files::path_of(&self.path, file), at, &mut self.buf)?;
        Frame::Bytes { file, at, data: &self.buf }.encode(out);
        self.current = Some((file, at + n as u64, end));
        Ok(true)
    }

    /// Pick the next stretch to send into [Self::current], one close's stretch at a time: each is checked whole on
    /// arrival.
    fn next_stretch(&mut self) -> Result<Pick, StreamError> {
        if self.round.is_empty() {
            // finished before the measure: it sees every byte there will be
            let finished = self.finished;
            self.measure()?;
            if self.round.is_empty() {
                if !finished {
                    return Ok(Pick::Nothing);
                }
                self.check_closed()?;
                return Ok(Pick::End);
            }
        }
        let (file, upto) = self.round[0];
        let s = self.files.get(&file).expect("a file in the round is walked");
        let end = s.walk.tail_after(s.sent).filter(|e| *e <= upto).unwrap_or(upto);
        self.current = Some((file, s.sent, end));
        if end == upto {
            self.round.remove(0);
        }
        Ok(Pick::Stretch)
    }

    /// Walk the files on and fill the round: stream files first, then the project file up to where it was closed before
    /// they were walked.
    fn measure(&mut self) -> Result<(), StreamError> {
        let project = self.files.entry(FileName::Project).or_insert_with(Sending::new);
        project.walk.walk(&self.path)?;
        let project_closed = project.walk.closed();
        for file in files::stream_files(&self.path)? {
            let s = self.files.entry(file).or_insert_with(Sending::new);
            s.walk.walk(&files::path_of(&self.path, file))?;
            if s.walk.closed() > s.sent {
                self.round.push((file, s.walk.closed()));
            }
        }
        let project = self.files.get(&FileName::Project).expect("walked above");
        if project_closed > project.sent {
            self.round.push((FileName::Project, project_closed));
        }
        Ok(())
    }

    /// At the end: every file closed to its last byte.
    fn check_closed(&self) -> Result<(), StreamError> {
        for (file, s) in &self.files {
            let path = files::path_of(&self.path, *file);
            let len = std::fs::metadata(&path).map_err(crate::io("reading the length of", &path))?.len();
            if len != s.walk.closed() {
                return Err(StreamError::Unclosed { path });
            }
        }
        Ok(())
    }
}

impl Sending {
    fn new() -> Self {
        Self { walk: ClosedWalk::new(), sent: 0 }
    }
}
