//! A module's output with edits: how a fuzz target makes a module of a stranger out of an honest one.
//!
//! An input is either the bytes themselves or a list of edits of what the honest module sends. An edit reaches what random bytes
//! never pass, such as the link setup with its token.
//!
//! | Bytes | What they are |
//! |---|---|
//! | 1 | flags: bit 0 the rest is the bytes themselves, bit 1 the module's output stays open after its last byte |
//! | 2 | an edit: how many bytes pass before it, little endian |
//! | 1 | what it does, by its two lowest bits: 0 set, 1 insert, 2 drop, 3 end |
//! | 1 | the byte set, or how many bytes are inserted or dropped |
//! | n | the bytes inserted |
//!
//! Edits follow each other. Bytes can be inserted after the last one too. No input at all is the honest module.

use std::cell::Cell;
use std::future::pending;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio_util::compat::TokioAsyncReadCompatExt;
use wire_weaver::Peer;
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_server::byte_stream::{PreambleFraming, handed_in, listen};
use wire_weaver_server::{MakeBackend, Server};
use ww_device::LinkConfig;

/// The flag of an input that is the bytes themselves.
const RAW: u8 = 1;
/// The flag of an output that stays open.
const STAYS_OPEN: u8 = 2;
/// The bytes a pipe holds.
const PIPE_LEN: usize = 64 << 10;
/// Past every time limit of the client in all its calls, in the runtime's own time: nothing would ever wake it.
const HANG_MAX: Duration = Duration::from_secs(600);

/// The bytes `input` stands for, `honest` being those to edit, and the number of edits done.
pub(crate) fn edited(input: &[u8], honest: impl FnOnce() -> Vec<u8>) -> (Vec<u8>, usize) {
    let (flags, rest) = input.split_first().unwrap_or((&0, &[]));
    if flags & RAW != 0 {
        return (rest.to_vec(), 0);
    }
    let mut edited = vec![];
    let mut tampering = Tampering::new(rest);
    tampering.pass(&honest(), &mut edited);
    (edited, tampering.done)
}

/// Takes `input` as the output of a module, and gives what came of `call`, and the number of edits done.
///
/// `serve` serves the honest module on its input and its output. `call` connects a client to it by what the host reads and what it
/// writes.
///
/// No process is started. The runtime's time runs ahead when nothing moves, so a wait takes no time and a hang shows at once. It
/// stands still while the module works on a thread of its own, which is short.
///
/// # Errors
///
/// The client hangs: neither an answer nor an error came.
///
/// # Panics
///
/// The system gives no runtime.
pub fn tampered<T, S: Future<Output = ()>, C: Future<Output = T>>(
    input: &[u8],
    serve: impl FnOnce(DuplexStream, DuplexStream) -> S,
    call: impl FnOnce(DuplexStream, DuplexStream) -> C,
) -> Result<(T, usize), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a runtime of one thread");
    runtime.block_on(async {
        let (flags, rest) = input.split_first().unwrap_or((&0, &[]));
        // the host writes into the first pipe and reads from the second
        let (host_input, module_input) = duplex(PIPE_LEN);
        let (module_output, host_output) = duplex(PIPE_LEN);
        let stays_open = flags & STAYS_OPEN != 0;
        let edits = Cell::new(0);
        let module = async {
            if flags & RAW != 0 {
                say(rest, module_input, module_output, stays_open).await;
            } else {
                let (server_output, tampered) = duplex(PIPE_LEN);
                tokio::join!(serve(module_input, server_output), tamper(rest, tampered, module_output, stays_open, &edits));
            }
            pending::<()>().await;
        };
        tokio::select! {
            seen = tokio::time::timeout(HANG_MAX, call(host_output, host_input)) => seen
                .map(|seen| (seen, edits.get()))
                .map_err(|elapsed| format!("the client hangs: {elapsed}")),
            () = module => Err("the module's side ended".into()),
        }
    })
}

/// Serves one connection on `input` and `output` until it ends, by `link` and `make`, messages of at most `message_max` bytes.
///
/// # Panics
///
/// Outside a tokio runtime with its time on.
pub async fn serve_one(
    input: DuplexStream,
    output: DuplexStream,
    link: LinkConfig<'static>,
    message_max: usize,
    make: impl MakeBackend + Send + 'static,
) {
    let (mut streams, incoming) = handed_in(1);
    let stream = tokio::io::join(input, output).compat();
    streams.serve_stream(stream, Peer::Unknown).await.expect("the listener is there");
    // one connection, no more
    drop(streams);
    let clock = TokioClock::new();
    let listener = listen(incoming, PreambleFraming::new("fuzz", message_max), clock);
    let Ok(()) = Server::new(clock).serve(link, listener, make, pending::<()>()).await;
}

/// Writes `bytes` whatever the host says.
async fn say(bytes: &[u8], mut input: DuplexStream, mut output: DuplexStream, stays_open: bool) {
    // a host that had enough closes its end
    drop(output.write_all(bytes).await);
    if stays_open {
        // reads on, so the host is never held up, until the host leaves
        drop(tokio::io::copy(&mut input, &mut tokio::io::sink()).await);
    }
}

/// Passes what comes from `from` on to `to`, with the edits of `edits`, and counts those in `done`.
async fn tamper(edits: &[u8], mut from: DuplexStream, mut to: DuplexStream, stays_open: bool, done: &Cell<usize>) {
    let mut tampering = Tampering::new(edits);
    let (mut read, mut passed) = (vec![0; PIPE_LEN], vec![]);
    while let Ok(len @ 1..) = from.read(&mut read).await {
        passed.clear();
        tampering.pass(read.get(..len).unwrap_or_default(), &mut passed);
        done.set(tampering.done);
        if to.write_all(&passed).await.is_err() {
            return;
        }
        if tampering.ended {
            break;
        }
    }
    if stays_open {
        pending::<()>().await;
    }
}

/// What an edit does.
#[derive(Debug, Clone, Copy)]
enum Does<'d> {
    /// The next byte becomes this one.
    Set(u8),
    /// These bytes come before the next one.
    Insert(&'d [u8]),
    /// So many bytes are left out.
    Drop(u8),
    /// Nothing comes any more.
    End,
}

/// The edits of an input, applied as the bytes pass.
struct Tampering<'d> {
    /// The edits not read yet.
    rest: &'d [u8],
    /// The next edit, and how many bytes pass before it.
    next: Option<(u16, Does<'d>)>,
    /// Bytes still to leave out.
    dropping: u8,
    /// Nothing passes any more.
    ended: bool,
    /// The edits done.
    done: usize,
}

impl<'d> Tampering<'d> {
    /// The edits of `edits`.
    fn new(edits: &'d [u8]) -> Self {
        let mut tampering = Self { rest: edits, next: None, dropping: 0, ended: false, done: 0 };
        tampering.next = tampering.read();
        tampering
    }

    /// The next edit of the input. `None` at its end, a last edit cut short among it.
    fn read(&mut self) -> Option<(u16, Does<'d>)> {
        let ([low, high, does, value], rest) = self.rest.split_first_chunk::<4>()?;
        self.rest = rest;
        let does = match does % 4 {
            0 => Does::Set(*value),
            1 => {
                let (inserted, rest) = rest.split_at(rest.len().min(usize::from(*value)));
                self.rest = rest;
                Does::Insert(inserted)
            }
            2 => Does::Drop(*value),
            _ => Does::End,
        };
        Some((u16::from_le_bytes([*low, *high]), does))
    }

    /// Passes `bytes` on to `out`. What is to be inserted after the last of them, or an end there, does not wait for another byte:
    /// none may come.
    fn pass(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        for byte in bytes {
            if let Some(byte) = self.pass_byte(*byte, out) {
                out.push(byte);
            }
        }
        while !self.ended
            && self.dropping == 0
            && let Some((0, does)) = self.next
        {
            match does {
                Does::Insert(inserted) => out.extend_from_slice(inserted),
                Does::End => self.ended = true,
                // these need a byte
                Does::Set(_) | Does::Drop(_) => return,
            }
            self.did();
        }
    }

    /// Counts the edit just done and takes the next one.
    fn did(&mut self) {
        self.done += 1;
        self.next = self.read();
    }

    /// Does the edits due before `byte`. Gives what becomes of it.
    fn pass_byte(&mut self, mut byte: u8, out: &mut Vec<u8>) -> Option<u8> {
        while !self.ended {
            if self.dropping > 0 {
                self.dropping -= 1;
                return None;
            }
            match &mut self.next {
                None => return Some(byte),
                Some((skip @ 1.., _)) => {
                    *skip -= 1;
                    return Some(byte);
                }
                Some((0, does)) => {
                    match does {
                        Does::Set(value) => byte = *value,
                        Does::Insert(inserted) => out.extend_from_slice(inserted),
                        Does::Drop(count) => self.dropping = *count,
                        Does::End => self.ended = true,
                    }
                    self.did();
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_do_not_depend_on_how_the_bytes_are_split() {
        // set and insert at the third byte, drop the next but one and its follower, insert after another
        let edits = [2, 0, 0, b'S', 0, 0, 1, 1, b'I', 1, 0, 2, 2, 1, 0, 1, 1, b'E'];
        let bytes = b"abcdefg";
        let mut whole = vec![];
        Tampering::new(&edits).pass(bytes, &mut whole);
        for at in 0..=bytes.len() {
            let (mut tampering, mut split) = (Tampering::new(&edits), vec![]);
            let (before, after) = bytes.split_at(at);
            tampering.pass(before, &mut split);
            tampering.pass(after, &mut split);
            assert_eq!(split, whole, "split at {at}");
        }
    }
}
