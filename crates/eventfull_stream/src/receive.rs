//! The home's end: frames into a copy of the run file, each stretch verified before it reaches the copy.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use eventfull_core::{ProjectId, TrackId};
use eventfull_store::{ProjectFile, layout};
use ww_tape::piece::TAIL_LEN;
use ww_tape::piece::{ChainEnd, ChainLink};
use ww_tape::{ByteSource, Integrity, OwnerId, TapeReader};

use crate::files::{self, ClosedWalk};
use crate::frame::{FILES_MAX, FRAME_BYTES_DEFAULT, FileName, Frame, HELD_BYTES, HELLO_HEAD, Held, check_frame_bytes_max};
use crate::{StreamError, io};

/// The folder in a copy's folder `<name>.files` that a stretch is staged in until it is verified; it holds the lock
/// of the receiver writing the copy.
pub const RECEIVING_DIR: &str = "arriving";

/// [ReceiveOptions::stretch_bytes_max] unless set: 1 GiB, beyond a piece of any cut eventfull sets by default.
pub const STRETCH_BYTES_MAX_DEFAULT: u64 = 1 << 30;

/// The lock file in [RECEIVING_DIR].
const LOCK: &str = "lock";

/// How a [RunReceiver] receives.
#[derive(Debug, Clone, Copy)]
pub struct ReceiveOptions {
    /// The project the run file must be of; None takes the one the sender names, or the one the copy holds.
    pub expect: Option<ProjectId>,
    /// Most bytes of one stretch, staged on disk until verified: the most a piece may hold between two closes.
    pub stretch_bytes_max: u64,
    /// Most bytes of a frame after its length prefix, between [FRAME_BYTES_MIN](crate::frame::FRAME_BYTES_MIN) and
    /// [FRAME_BYTES_MAX](crate::frame::FRAME_BYTES_MAX): what the transport carries in one message.
    pub frame_bytes_max: usize,
}

impl Default for ReceiveOptions {
    fn default() -> Self {
        Self { expect: None, stretch_bytes_max: STRETCH_BYTES_MAX_DEFAULT, frame_bytes_max: FRAME_BYTES_DEFAULT }
    }
}

/// A stretch verified: about to be appended to the copy ([RunReceiver::check]), or appended ([Arrived::Stretch]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    pub file: FileName,
    /// Where it starts in the file: where the copy ended
    pub from: u64,
    /// Where it ends: the end of a tail
    pub to: u64,
    /// The tracks with blocks in it, ascending: a stream file's one track; in the project file, each track with a
    /// chunk or summary (no record or state blocks).
    pub tracks: Vec<TrackId>,
}

/// What a frame taken did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Arrived {
    /// Nothing the copy shows yet: bytes staged.
    Nothing,
    /// The sender starts: the run file is of `project`.
    Started { project: ProjectId },
    /// A stretch is verified and appended to the copy, and synced: a store reading the copy may read on
    /// ([Store::refresh_references](eventfull_store::Store::refresh_references)).
    Stretch(Stretch),
    /// The copy holds the whole run file; the reply says so to the sender.
    Ended,
}

/// A host's check of a verified stretch before it reaches the copy: an error refuses it, and the stream.
pub type Check = Box<dyn FnMut(&Stretch) -> Result<(), String> + Send>;

/// Receives a run file into a copy at a path, from a [RunSender](crate::RunSender) at the other end.
///
/// At each connection, [Self::hello] gives the frames that say where the copy ends; then [Self::take] each frame the
/// sender sends. Bytes are staged in [RECEIVING_DIR] until their stretch closes, then verified by the hash its
/// close states, its index, its link to the piece before it and its owner, checked by the host's [Self::check], and
/// only then appended to the copy and synced. A copy left by a receiver that died is cut back to its last stretch and
/// received on.
pub struct RunReceiver {
    dest: PathBuf,
    staging: PathBuf,
    options: ReceiveOptions,
    _lock: File,
    project: Option<ProjectId>,
    copies: BTreeMap<FileName, CopyEnd>,
    staged: Option<Staged>,
    state: State,
    check: Option<Check>,
}

impl core::fmt::Debug for RunReceiver {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RunReceiver")
            .field("dest", &self.dest)
            .field("project", &self.project)
            .field("copies", &self.copies)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Where the copy of one file ends, and the tail there.
#[derive(Debug, Default)]
struct CopyEnd {
    end: u64,
    tail: Vec<u8>,
}

/// A stretch being staged.
#[derive(Debug)]
struct Staged {
    file: FileName,
    from: u64,
    len: u64,
    path: PathBuf,
    out: File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The hello is sent, the sender's start is next
    Hello,
    Receiving,
    Ended,
}

impl RunReceiver {
    /// Receive into the copy at `dest`: a run file and its folder this receiver alone writes, new or left by an earlier
    /// receiver. Bytes after the last tail of each file (an append a kill cut short) are cut off.
    pub fn open(dest: &Path, options: ReceiveOptions) -> Result<Self, StreamError> {
        check_frame_bytes_max(options.frame_bytes_max)?;
        let staging = layout::files_dir(dest).join(RECEIVING_DIR);
        std::fs::create_dir_all(&staging).map_err(io("making", &staging))?;
        let lock_path = staging.join(LOCK);
        let lock = File::options().create(true).truncate(false).write(true).open(&lock_path).map_err(io("opening", &lock_path))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(StreamError::Dest { path: dest.to_path_buf(), why: "another receiver writes this copy" });
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(io("locking", &lock_path)(e)),
        }
        clear_staged(&staging)?;
        let mut copies = BTreeMap::new();
        let mut names = vec![FileName::Project];
        names.extend(files::stream_files(dest)?);
        for file in names {
            let path = files::path_of(dest, file);
            let copy = cut_to_closed(&path)?;
            if copy.end > 0 {
                copies.insert(file, copy);
            }
        }
        let held = if copies.contains_key(&FileName::Project) { Some(ProjectFile::read_id(dest)?) } else { None };
        if let (Some(expected), Some(found)) = (options.expect, held)
            && expected != found
        {
            return Err(StreamError::OtherProject { expected, found });
        }
        Ok(Self {
            dest: dest.to_path_buf(),
            staging,
            options,
            _lock: lock,
            project: held.or(options.expect),
            copies,
            staged: None,
            state: State::Hello,
            check: None,
        })
    }

    /// Check each verified stretch with `check` before it is appended: an error refuses the stretch and stops the
    /// stream, the copy as it was. The host's own rules: the tracks a node may write, say.
    pub fn check(&mut self, check: Check) {
        self.check = Some(check);
    }

    /// The copy's path.
    pub fn dest(&self) -> &Path {
        &self.dest
    }

    /// The project of the run file: the one expected, the copy's, or the one the sender named.
    pub fn project(&self) -> Option<ProjectId> {
        self.project
    }

    /// Whether the copy holds the whole run file.
    pub fn is_ended(&self) -> bool {
        self.state == State::Ended
    }

    /// Append the hello frames, each with its length prefix, to `out`: the first frames of each connection. A stretch
    /// staged and not closed is dropped: the sender sends it again.
    pub fn hello(&mut self, out: &mut Vec<u8>) -> Result<(), StreamError> {
        self.drop_staged()?;
        self.state = State::Hello;
        let per_frame = ((self.options.frame_bytes_max - HELLO_HEAD) / HELD_BYTES).max(1);
        let held: Vec<Held> =
            self.copies.iter().map(|(file, c)| Held { file: *file, end: c.end, tail: c.tail.clone() }).collect();
        let mut chunks = held.chunks(per_frame).peekable();
        if chunks.peek().is_none() {
            Frame::Hello { expect: self.project, files: Vec::new(), more: false }.encode(out);
        }
        while let Some(files) = chunks.next() {
            Frame::Hello { expect: self.project, files: files.to_vec(), more: chunks.peek().is_some() }.encode(out);
        }
        Ok(())
    }

    /// Take frame `frame` (a frame's body) from the sender; a reply to send, with its length prefix, is appended to
    /// `reply`. An error stops the stream: the caller sends [Frame::Refused] with it and closes; the copy keeps every
    /// stretch verified before.
    pub fn take(&mut self, frame: &[u8], reply: &mut Vec<u8>) -> Result<Arrived, StreamError> {
        match (Frame::decode(frame)?, self.state) {
            (Frame::Start { project }, State::Hello) => {
                if let Some(expected) = self.project.filter(|p| *p != project) {
                    return Err(StreamError::OtherProject { expected, found: project });
                }
                self.project = Some(project);
                self.state = State::Receiving;
                Ok(Arrived::Started { project })
            }
            (Frame::Bytes { file, at, data }, State::Receiving) => {
                self.stage(file, at, data)?;
                Ok(Arrived::Nothing)
            }
            (Frame::Closed { file, end }, State::Receiving) => self.close(file, end).map(Arrived::Stretch),
            (Frame::End, State::Receiving) if self.staged.is_none() => {
                self.state = State::Ended;
                Frame::Done.encode(reply);
                Ok(Arrived::Ended)
            }
            (Frame::Refused { why }, _) => Err(StreamError::Peer(why.to_owned())),
            _ => Err(StreamError::Protocol("a frame the receiver doesn't take now")),
        }
    }

    /// Stage `data`, bytes of `file` from `at`.
    fn stage(&mut self, file: FileName, at: u64, data: &[u8]) -> Result<(), StreamError> {
        if self.staged.is_none() {
            if self.copies.len() >= FILES_MAX && !self.copies.contains_key(&file) {
                return Err(StreamError::TooLarge { what: "files in a run file" });
            }
            let from = self.copies.get(&file).map_or(0, |c| c.end);
            if at != from {
                return Err(StreamError::Protocol("a stretch starts where the copy doesn't end"));
            }
            let path = self.staging.join(staged_name(file));
            let out = File::options()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(&path)
                .map_err(io("staging into", &path))?;
            self.staged = Some(Staged { file, from, len: 0, path, out });
        }
        let s = self.staged.as_mut().expect("staged above");
        if s.file != file || s.from + s.len != at {
            return Err(StreamError::Protocol("bytes past the stretch being staged"));
        }
        let len = s.len + data.len() as u64;
        if len > self.options.stretch_bytes_max {
            return Err(StreamError::TooLarge { what: "a stretch past ReceiveOptions::stretch_bytes_max" });
        }
        s.out.write_all(data).map_err(io("staging into", &s.path))?;
        s.len = len;
        Ok(())
    }

    /// The stretch of `file` staged closes at `end`: verify it, check it, append it.
    fn close(&mut self, file: FileName, end: u64) -> Result<Stretch, StreamError> {
        let Some(s) = self.staged.take_if(|s| s.file == file && s.from + s.len == end && s.len > 0) else {
            return Err(StreamError::Protocol("a close where no stretch staged ends"));
        };
        let path = files::path_of(&self.dest, file);
        let result = self.verify(&s, &path).and_then(|stretch| {
            if let Some(check) = &mut self.check {
                check(&stretch).map_err(|why| StreamError::Unverified { file, why })?;
            }
            append(&s, &path)?;
            Ok(stretch)
        });
        std::fs::remove_file(&s.path).map_err(io("removing", &s.path))?;
        let stretch = result?;
        let mut tail = vec![0; TAIL_LEN];
        files::read_at(&path, end - TAIL_LEN as u64, &mut tail)?;
        self.copies.insert(file, CopyEnd { end, tail });
        Ok(stretch)
    }

    /// Verify staged stretch `s` after the copy at `path`: each piece it adds to or starts.
    fn verify(&self, s: &Staged, path: &Path) -> Result<Stretch, StreamError> {
        let unverified = |why: &str| StreamError::Unverified { file: s.file, why: why.to_owned() };
        let copy = if s.from > 0 { Some(File::open(path).map_err(io("opening", path))?) } else { None };
        let src = Joined { copy: copy.as_ref(), copy_len: s.from, staged: &s.out, staged_len: s.len };
        let read = |error| StreamError::Read { path: path.to_path_buf(), error };
        let reader = TapeReader::open(&src).map_err(read)?;
        let owner = match (s.file, self.project) {
            (FileName::Project, Some(p)) => p.to_tape(),
            (FileName::Stream(run, _), _) => run.to_tape(),
            (FileName::Project, None) => return Err(StreamError::Protocol("a stretch before the sender's start")),
        };
        let end = s.from + s.len;
        let mut tracks = Vec::new();
        let new: Vec<usize> = (0..reader.pieces().len()).filter(|i| reader.pieces()[*i].end > s.from).collect();
        let Some(&last) = new.last() else { return Err(unverified("no piece in the stretch")) };
        for &i in &new {
            let p = &reader.pieces()[i];
            let v = reader.verify(i).map_err(read)?;
            if !v.holds || v.integrity != Integrity::Full || v.final_unknown.is_some() {
                return Err(unverified("a piece's bytes don't hash to its close, or its index doesn't hold"));
            }
            let whole = if i == last { v.checked_end == end && v.unchecked.is_none() } else { v.unchecked.is_none() };
            if !whole {
                return Err(unverified("bytes no close covers"));
            }
            if head_owner(&reader, i).map_err(read)? != Some(owner) {
                return Err(unverified("a piece of another owner"));
            }
            for e in reader.closed_entries(i).map_err(read)? {
                let id = e.track_id.get();
                if p.start + e.offset >= s.from && id != ww_tape::index::RECORDS_TRACK_ID.get() && id != ww_tape::index::STATE_TRACK_ID.get() {
                    tracks.push(TrackId(id));
                }
            }
        }
        let chain = reader.chain().map_err(read)?;
        let linked = chain.links.iter().all(|l| *l == ChainLink::Linked);
        let ends = matches!(chain.end, ChainEnd::Closed { .. } | ChainEnd::TailCut);
        if chain.head_cut || !chain.strays.is_empty() || !chain.refused.is_empty() || !linked || !ends {
            return Err(unverified("a piece doesn't link to the one before it"));
        }
        if let FileName::Stream(_, track) = s.file {
            tracks = vec![track];
        }
        tracks.sort_unstable();
        tracks.dedup();
        Ok(Stretch { file: s.file, from: s.from, to: end, tracks })
    }

    /// Drop a stretch staged and not closed.
    fn drop_staged(&mut self) -> Result<(), StreamError> {
        if let Some(s) = self.staged.take() {
            std::fs::remove_file(&s.path).map_err(io("removing", &s.path))?;
        }
        Ok(())
    }
}

/// The owner piece `i`'s head names.
fn head_owner<S: ByteSource>(reader: &TapeReader<S>, i: usize) -> Result<Option<OwnerId>, ww_tape::ReadError<S::Error>> {
    Ok(reader.head(i)?.head.as_ref().map(|(h, _)| h.ident.owner))
}

/// Append staged stretch `s` to the copy at `path` and sync it.
fn append(s: &Staged, path: &Path) -> Result<(), StreamError> {
    let created = s.from == 0;
    if created && let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io("making", dir))?;
    }
    let mut out = File::options().create(true).append(true).open(path).map_err(io("opening", path))?;
    let mut staged = &s.out;
    staged.seek(SeekFrom::Start(0)).map_err(io("reading", &s.path))?;
    std::io::copy(&mut staged, &mut out).map_err(io("appending to", path))?;
    out.sync_all().map_err(io("syncing", path))?;
    if created && let Some(dir) = path.parent() {
        sync_dir(dir)?;
    }
    Ok(())
}

/// Sync folder `dir`, so a file made in it stays after a power loss.
fn sync_dir(dir: &Path) -> Result<(), StreamError> {
    #[cfg(unix)]
    File::open(dir).and_then(|d| d.sync_all()).map_err(io("syncing", dir))?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Cut the file at `path` back to its last tail; a file not there is empty.
fn cut_to_closed(path: &Path) -> Result<CopyEnd, StreamError> {
    let mut walk = ClosedWalk::new();
    walk.walk(path)?;
    let end = walk.closed();
    let file = match File::options().write(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CopyEnd::default()),
        Err(e) => return Err(io("opening", path)(e)),
    };
    if file.metadata().map_err(io("reading the length of", path))?.len() > end {
        file.set_len(end).map_err(io("cutting back", path))?;
        file.sync_all().map_err(io("syncing", path))?;
    }
    let mut tail = Vec::new();
    if end > 0 {
        tail = vec![0; TAIL_LEN];
        files::read_at(path, end - TAIL_LEN as u64, &mut tail)?;
    }
    Ok(CopyEnd { end, tail })
}

/// Remove the stretches a receiver that died left staged in `staging`.
fn clear_staged(staging: &Path) -> Result<(), StreamError> {
    for entry in std::fs::read_dir(staging).map_err(io("listing", staging))? {
        let path = entry.map_err(io("listing", staging))?.path();
        if path.extension().is_some_and(|e| e == "part") {
            std::fs::remove_file(&path).map_err(io("removing", &path))?;
        }
    }
    Ok(())
}

/// The name a stretch of `file` is staged under.
fn staged_name(file: FileName) -> String {
    match file {
        FileName::Project => "project.part".to_owned(),
        FileName::Stream(run, track) => {
            let mut name = layout::run_name(&run);
            name.push_str(&format!("-{:016x}.part", track.0));
            name
        }
    }
}

/// The copy of a file, then a stretch staged after it: what verifying the stretch reads.
struct Joined<'a> {
    copy: Option<&'a File>,
    copy_len: u64,
    staged: &'a File,
    staged_len: u64,
}

impl ByteSource for Joined<'_> {
    type Error = std::io::Error;

    fn size(&self) -> Result<u64, std::io::Error> {
        Ok(self.copy_len + self.staged_len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), std::io::Error> {
        let split = usize::try_from(self.copy_len.saturating_sub(offset)).map_or(buf.len(), |n| n.min(buf.len()));
        let (head, rest) = buf.split_at_mut(split);
        if !head.is_empty() {
            let copy = self.copy.ok_or(std::io::ErrorKind::UnexpectedEof)?;
            read_exact_at(copy, head, offset)?;
        }
        if !rest.is_empty() {
            read_exact_at(self.staged, rest, (offset + split as u64) - self.copy_len)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, buf, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
        }
    }
    Ok(())
}
