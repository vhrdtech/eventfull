//! The frames of the stream: a 4-byte little-endian length, then a kind byte and the body.
//!
//! The receiver sends [Frame::Hello] at each connection and [Frame::Done] once the run file is whole; the sender sends
//! [Frame::Start], then [Frame::Bytes] and [Frame::Closed] for each closed stretch, and [Frame::End].

use eventfull_core::{ProjectId, RunId, TrackId};
use ww_tape::piece::TAIL_LEN;

/// The version of the frames; both ends refuse another.
pub const PROTOCOL_VERSION: u16 = 1;

/// Most bytes of a frame after its length prefix: the hard cap of the size a caller sets.
pub const FRAME_BYTES_MAX: usize = 2 << 20;

/// Most bytes of a frame unless the caller sets another: a message of 1 MiB.
pub const FRAME_BYTES_DEFAULT: usize = 1 << 20;

/// Fewest bytes a caller may set as its largest frame: a hello of one file and a stretch's bytes fit.
pub const FRAME_BYTES_MIN: usize = 1024;

/// Bytes of a [Frame::Bytes] before its data.
pub const BYTES_HEAD: usize = 1 + NAME_BYTES + 8;

/// Bytes of a [Frame::Hello] before its files.
pub const HELLO_HEAD: usize = 1 + 2 + 1 + 1 + 16 + 4;

/// Most bytes of one file of a [Frame::Hello].
pub const HELD_BYTES: usize = NAME_BYTES + 8 + 1 + TAIL_LEN;

/// Most files of a run file: its project file and its stream files.
pub const FILES_MAX: usize = 4096;

/// Bytes of a frame's length prefix.
pub const LEN_BYTES: usize = 4;

const HELLO: u8 = 1;
const START: u8 = 2;
const BYTES: u8 = 3;
const CLOSED: u8 = 4;
const END: u8 = 5;
const DONE: u8 = 6;
const REFUSED: u8 = 7;

/// Bytes of a [FileName] on the wire: a tag, a run id and a track id.
const NAME_BYTES: usize = 1 + RunId::LEN + 8;

/// Most bytes of the reason a [Frame::Refused] gives.
pub const REASON_BYTES_MAX: usize = 1024;

/// One file of a run file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileName {
    /// The project file.
    Project,
    /// The stream file of a track of a run ([eventfull_store::layout::stream_file]).
    Stream(RunId, TrackId),
}

/// What a receiver holds of one file: its verified end and the tail that ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub file: FileName,
    /// The end of the last stretch verified: the end of a tail.
    pub end: u64,
    /// The tail's bytes; empty when `end` is 0.
    pub tail: Vec<u8>,
}

/// A frame, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame<'a> {
    /// The receiver's resume point: the project it expects, if any, and each file it holds; `more` while further hellos
    /// with more files follow.
    Hello { expect: Option<ProjectId>, files: Vec<Held>, more: bool },
    /// The sender's project, once it took the hello.
    Start { project: ProjectId },
    /// Bytes of `file` from offset `at`.
    Bytes { file: FileName, at: u64, data: &'a [u8] },
    /// A stretch of `file` closed at `end`, the end of a tail: the receiver verifies it.
    Closed { file: FileName, end: u64 },
    /// The run file is whole: every stretch was sent.
    End,
    /// The receiver verified the whole run file.
    Done,
    /// The other end stops, and why.
    Refused { why: &'a str },
}

/// A frame that doesn't decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// A length prefix past [FRAME_BYTES_MAX].
    TooLong { len: u64 },
    /// A body shorter than its kind needs, or with bytes after it.
    Malformed { kind: u8 },
    /// A kind this build doesn't know.
    UnknownKind(u8),
    /// Another protocol version.
    Version { found: u16 },
    /// More than [FILES_MAX] files.
    TooMany { kind: u8 },
}

impl core::fmt::Display for FrameError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooLong { len } => write!(f, "a frame of {len} bytes, more than {FRAME_BYTES_MAX}"),
            Self::Malformed { kind } => write!(f, "a frame of kind {kind} doesn't decode"),
            Self::UnknownKind(kind) => write!(f, "a frame of unknown kind {kind}"),
            Self::Version { found } => write!(f, "protocol version {found}, this build speaks {PROTOCOL_VERSION}"),
            Self::TooMany { kind } => write!(f, "a frame of kind {kind} past its limits"),
        }
    }
}

impl core::error::Error for FrameError {}

impl Frame<'_> {
    /// Append the frame, its length prefix first, to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&[0; LEN_BYTES]);
        match self {
            Self::Hello { expect, files, more } => {
                out.push(HELLO);
                out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
                out.push(u8::from(*more));
                match expect {
                    Some(p) => {
                        out.push(1);
                        out.extend_from_slice(&p.0);
                    }
                    None => out.push(0),
                }
                out.extend_from_slice(&u32::try_from(files.len()).expect("at most FILES_MAX files").to_le_bytes());
                for h in files {
                    put_name(out, h.file);
                    out.extend_from_slice(&h.end.to_le_bytes());
                    out.push(u8::from(!h.tail.is_empty()));
                    out.extend_from_slice(&h.tail);
                }
            }
            Self::Start { project } => {
                out.push(START);
                out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
                out.extend_from_slice(&project.0);
            }
            Self::Bytes { file, at, data } => {
                out.push(BYTES);
                put_name(out, *file);
                out.extend_from_slice(&at.to_le_bytes());
                out.extend_from_slice(data);
            }
            Self::Closed { file, end } => {
                out.push(CLOSED);
                put_name(out, *file);
                out.extend_from_slice(&end.to_le_bytes());
            }
            Self::End => out.push(END),
            Self::Done => out.push(DONE),
            Self::Refused { why } => {
                out.push(REFUSED);
                let cut = why.char_indices().map(|(i, c)| i + c.len_utf8()).take_while(|n| *n <= REASON_BYTES_MAX).last();
                out.extend_from_slice(why.get(..cut.unwrap_or(0)).unwrap_or_default().as_bytes());
            }
        }
        let len = u32::try_from(out.len() - start - LEN_BYTES).expect("a frame fits FRAME_BYTES_MAX");
        out[start..start + LEN_BYTES].copy_from_slice(&len.to_le_bytes());
    }

    /// The frame whose body (after its length prefix) is `body`.
    pub fn decode(body: &[u8]) -> Result<Frame<'_>, FrameError> {
        let (&kind, rest) = body.split_first().ok_or(FrameError::Malformed { kind: 0 })?;
        let mut r = Bytes { rest, kind };
        let frame = match kind {
            HELLO => {
                r.version()?;
                let more = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(FrameError::Malformed { kind }),
                };
                let expect = match r.u8()? {
                    0 => None,
                    1 => Some(ProjectId(r.array()?)),
                    _ => return Err(FrameError::Malformed { kind }),
                };
                let n = usize::try_from(r.u32()?).map_err(|_| FrameError::TooMany { kind })?;
                if n > FILES_MAX {
                    return Err(FrameError::TooMany { kind });
                }
                let mut files = Vec::with_capacity(n);
                for _ in 0..n {
                    let file = r.name()?;
                    let end = r.u64()?;
                    let tail = match r.u8()? {
                        0 => Vec::new(),
                        1 => r.take(TAIL_LEN)?.to_vec(),
                        _ => return Err(FrameError::Malformed { kind }),
                    };
                    files.push(Held { file, end, tail });
                }
                Frame::Hello { expect, files, more }
            }
            START => {
                r.version()?;
                Frame::Start { project: ProjectId(r.array()?) }
            }
            BYTES => {
                let file = r.name()?;
                let at = r.u64()?;
                let data = core::mem::take(&mut r.rest);
                Frame::Bytes { file, at, data }
            }
            CLOSED => Frame::Closed { file: r.name()?, end: r.u64()? },
            END => Frame::End,
            DONE => Frame::Done,
            REFUSED => {
                let why = core::str::from_utf8(core::mem::take(&mut r.rest)).map_err(|_| FrameError::Malformed { kind })?;
                Frame::Refused { why }
            }
            other => return Err(FrameError::UnknownKind(other)),
        };
        if !r.rest.is_empty() {
            return Err(FrameError::Malformed { kind });
        }
        Ok(frame)
    }
}

fn put_name(out: &mut Vec<u8>, file: FileName) {
    match file {
        FileName::Project => out.extend_from_slice(&[0; NAME_BYTES]),
        FileName::Stream(run, track) => {
            out.push(1);
            out.extend_from_slice(&run.record);
            out.extend_from_slice(&run.nonce.to_le_bytes());
            out.extend_from_slice(&track.0.to_le_bytes());
        }
    }
}

/// The body of a frame being decoded.
struct Bytes<'a> {
    rest: &'a [u8],
    kind: u8,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], FrameError> {
        let (head, rest) = self.rest.split_at_checked(n).ok_or(FrameError::Malformed { kind: self.kind })?;
        self.rest = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], FrameError> {
        let kind = self.kind;
        self.take(N)?.try_into().map_err(|_| FrameError::Malformed { kind })
    }

    fn u8(&mut self) -> Result<u8, FrameError> {
        Ok(self.array::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32, FrameError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, FrameError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn version(&mut self) -> Result<(), FrameError> {
        match u16::from_le_bytes(self.array()?) {
            PROTOCOL_VERSION => Ok(()),
            found => Err(FrameError::Version { found }),
        }
    }

    fn name(&mut self) -> Result<FileName, FrameError> {
        let tag = self.u8()?;
        let record = self.array()?;
        let nonce = self.u64()?;
        let track = self.u64()?;
        match tag {
            0 if record == [0; 16] && nonce == 0 && track == 0 => Ok(FileName::Project),
            1 => Ok(FileName::Stream(RunId { record, nonce }, TrackId(track))),
            _ => Err(FrameError::Malformed { kind: self.kind }),
        }
    }
}

/// Splits bytes read from a stream into frames.
#[derive(Debug, Default)]
pub struct Frames {
    buf: Vec<u8>,
}

impl Frames {
    /// Take bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The body of the next whole frame (after its length prefix) into `out`; false while none is whole. Refused for a
    /// length past [FRAME_BYTES_MAX]: the stream is not one of these frames.
    pub fn pop(&mut self, out: &mut Vec<u8>) -> Result<bool, FrameError> {
        let Some(len) = self.buf.first_chunk::<LEN_BYTES>().map(|l| u32::from_le_bytes(*l)) else {
            return Ok(false);
        };
        let len = frame_len(len)?;
        let Some(body) = self.buf.get(LEN_BYTES..LEN_BYTES + len) else {
            return Ok(false);
        };
        out.clear();
        out.extend_from_slice(body);
        self.buf.drain(..LEN_BYTES + len);
        Ok(true)
    }
}

/// `frame_bytes_max`, a caller's largest frame, when between [FRAME_BYTES_MIN] and [FRAME_BYTES_MAX].
pub(crate) fn check_frame_bytes_max(frame_bytes_max: usize) -> Result<usize, crate::StreamError> {
    if (FRAME_BYTES_MIN..=FRAME_BYTES_MAX).contains(&frame_bytes_max) {
        Ok(frame_bytes_max)
    } else {
        Err(crate::StreamError::TooLarge { what: "the largest frame set, outside FRAME_BYTES_MIN..=FRAME_BYTES_MAX" })
    }
}

/// The body length a frame's length prefix states, refused past [FRAME_BYTES_MAX].
pub fn frame_len(prefix: u32) -> Result<usize, FrameError> {
    usize::try_from(prefix)
        .ok()
        .filter(|n| *n <= FRAME_BYTES_MAX)
        .ok_or(FrameError::TooLong { len: u64::from(prefix) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(f: &Frame<'_>) {
        let mut out = Vec::new();
        f.encode(&mut out);
        let mut frames = Frames::default();
        frames.push(&out[..3]);
        let mut body = Vec::new();
        assert!(!frames.pop(&mut body).unwrap());
        frames.push(&out[3..]);
        assert!(frames.pop(&mut body).unwrap());
        assert_eq!(&Frame::decode(&body).unwrap(), f);
    }

    #[test]
    fn every_frame_decodes_as_encoded() {
        let mut out = Vec::new();
        Frame::Bytes { file: FileName::Project, at: 0, data: &[] }.encode(&mut out);
        assert_eq!(out.len(), LEN_BYTES + BYTES_HEAD);
        out.clear();
        Frame::Hello { expect: Some(ProjectId([0; 16])), files: Vec::new(), more: false }.encode(&mut out);
        assert_eq!(out.len(), LEN_BYTES + HELLO_HEAD);
        let stream = FileName::Stream(RunId { record: [7; 16], nonce: 9 }, TrackId(0xfeed));
        round(&Frame::Hello { expect: None, files: Vec::new(), more: false });
        round(&Frame::Hello {
            expect: Some(ProjectId([3; 16])),
            files: vec![
                Held { file: FileName::Project, end: 0, tail: Vec::new() },
                Held { file: stream, end: 4096, tail: vec![5; TAIL_LEN] },
            ],
            more: true,
        });
        round(&Frame::Start { project: ProjectId([1; 16]) });
        round(&Frame::Bytes { file: stream, at: 17, data: b"abc" });
        round(&Frame::Closed { file: FileName::Project, end: 8192 });
        round(&Frame::End);
        round(&Frame::Done);
        round(&Frame::Refused { why: "no" });
    }

    #[test]
    fn a_frame_too_long_or_of_another_version_is_refused() {
        let mut frames = Frames::default();
        frames.push(&(u32::try_from(FRAME_BYTES_MAX).unwrap() + 1).to_le_bytes());
        assert!(matches!(frames.pop(&mut Vec::new()), Err(FrameError::TooLong { .. })));
        let mut out = Vec::new();
        Frame::Start { project: ProjectId([1; 16]) }.encode(&mut out);
        out[LEN_BYTES + 1] = 9;
        assert_eq!(Frame::decode(&out[LEN_BYTES..]), Err(FrameError::Version { found: 9 }));
        assert_eq!(Frame::decode(&[BYTES, 1]), Err(FrameError::Malformed { kind: BYTES }));
    }
}
