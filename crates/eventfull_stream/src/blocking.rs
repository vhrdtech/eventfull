//! The two ends driven over a blocking byte stream: a pipe, a socket, a child's stdin and stdout.

use std::io::{Read, Write};

use crate::frame::{Frame, LEN_BYTES, frame_len};
use crate::{Arrived, RunReceiver, RunSender, StreamError, io};

/// What [send_blocking] does when nothing closed is left to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendWait {
    /// Look again: the host waited for the writer's next cut, or a while.
    Again,
    /// Stop sending, the stream left as it is: the receiver's next connection goes on from its copy.
    Stop,
}

/// Send with `sender` over `from` (the receiver's frames) and `to`, until the receiver holds the whole run file
/// (true) or `idle` says stop (false). `idle` is called whenever nothing closed is left to send. An error is sent to the
/// receiver as a refusal, when the stream still takes it.
pub fn send_blocking(
    sender: &mut RunSender,
    from: &mut impl Read,
    to: &mut impl Write,
    mut idle: impl FnMut(&RunSender) -> SendWait,
) -> Result<bool, StreamError> {
    let mut frame = Vec::new();
    let mut out = Vec::new();
    let result = (|| {
        // the hello: one or more frames, until the sender starts
        loop {
            read_frame(from, &mut frame)?;
            sender.take(&frame)?;
            out.clear();
            if sender.next(&mut out)? {
                write(to, &out)?;
                break;
            }
        }
        loop {
            out.clear();
            if sender.next(&mut out)? {
                write(to, &out)?;
            } else if sender.is_done() {
                return Ok(true);
            } else if sender.is_ended() {
                read_frame(from, &mut frame)?;
                sender.take(&frame)?;
            } else if idle(sender) == SendWait::Stop {
                return Ok(false);
            }
        }
    })();
    result.inspect_err(|e| refuse(to, e))
}

/// Receive with `receiver` over `from` (the sender's frames) and `to`, from a hello on, until the copy holds the
/// whole run file. `arrived` sees what each frame did: a host reading the copy refreshes on [Arrived::Stretch]. An
/// error, the receiver's or `arrived`'s, is sent to the sender as a refusal, when the stream still takes it.
pub fn receive_blocking(
    receiver: &mut RunReceiver,
    from: &mut impl Read,
    to: &mut impl Write,
    mut arrived: impl FnMut(&Arrived) -> Result<(), StreamError>,
) -> Result<(), StreamError> {
    let mut frame = Vec::new();
    let mut out = Vec::new();
    let result = (|| {
        receiver.hello(&mut out)?;
        write(to, &out)?;
        loop {
            read_frame(from, &mut frame)?;
            out.clear();
            let a = receiver.take(&frame, &mut out)?;
            if !out.is_empty() {
                write(to, &out)?;
            }
            arrived(&a)?;
            if a == Arrived::Ended {
                return Ok(());
            }
        }
    })();
    result.inspect_err(|e| refuse(to, e))
}

/// Read the next frame's body into `body`.
fn read_frame(from: &mut impl Read, body: &mut Vec<u8>) -> Result<(), StreamError> {
    let stream = std::path::Path::new("the stream");
    let mut len = [0; LEN_BYTES];
    from.read_exact(&mut len).map_err(io("reading", stream))?;
    body.resize(frame_len(u32::from_le_bytes(len))?, 0);
    from.read_exact(body).map_err(io("reading", stream))
}

fn write(to: &mut impl Write, bytes: &[u8]) -> Result<(), StreamError> {
    let stream = std::path::Path::new("the stream");
    to.write_all(bytes).and_then(|()| to.flush()).map_err(io("writing", stream))
}

/// Tell the other end why the stream stops, unless it stopped it or the stream is gone.
fn refuse(to: &mut impl Write, e: &StreamError) {
    if matches!(e, StreamError::Peer(_) | StreamError::Io { .. }) {
        return;
    }
    let mut out = Vec::new();
    Frame::Refused { why: &e.to_string() }.encode(&mut out);
    // the error returned is the one that matters; a stream that no longer takes the refusal adds nothing
    let _ = to.write_all(&out).and_then(|()| to.flush());
}
