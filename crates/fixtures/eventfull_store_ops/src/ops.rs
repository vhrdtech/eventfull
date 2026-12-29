//! A store's operations as data, and their decoding from bytes for the fuzz target.

/// Most runs a sequence begins.
pub const RUNS_MAX: usize = 4;

/// Most events tracks of a run.
pub const TRACKS_MAX: usize = 3;

/// Most bytes of an item's payload.
pub const PAYLOAD_BYTES_MAX: usize = 16;

/// Most operations [decode] makes from one input.
pub const OPS_MAX: usize = 96;

/// One operation on a store.
///
/// Runs and tracks are named by their place among those begun and added, modulo their count, so most operations of a
/// random sequence apply; one that doesn't (a push to a closed run) is skipped by the model and the stores alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Begin a run, at most [RUNS_MAX].
    Begin,
    /// Add an events track to a run being written: spans, or instants.
    Track { run: u8, spans: bool },
    /// Push an item, at any start: one older than the run's newest sealed item goes to its backfill run.
    Push {
        run: u8,
        track: u8,
        start: u16,
        len: u8,
        flags: u8,
        payload: Vec<u8>,
    },
    /// Seal every open chunk of a run being written.
    Seal { run: u8 },
    /// Close a run being written.
    Close { run: u8 },
    /// Reopen a closed run to write on.
    Reopen { run: u8 },
    /// End the project's piece being written.
    Cut,
    /// Take a snapshot and check every run being written against the model.
    Snapshot,
    /// Read every track of every run through the timeline and check it against the model.
    Read,
    /// Move the memory store's pieces to a new folder while its runs are written, the folder before removed; a file
    /// store does nothing.
    Spill,
    /// Withdraw every put of the closed runs `run` and `also`, hide `also`, and remove the bytes of `run`, and of `also` when
    /// `both`, with [compact_runs](eventfull_store::Store::compact_runs). One not named is restored and put again after it. Refused by a memory
    /// store, and while a run is written.
    CompactRuns { run: u8, also: u8, both: bool },
}

/// Operations from `bytes`, at most [OPS_MAX]: a tag byte, then the operation's fields, missing bytes read as 0.
pub fn decode(bytes: &[u8]) -> Vec<Op> {
    let mut r = Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < OPS_MAX {
        let op = match r.byte() % 11 {
            0 => Op::Begin,
            1 => Op::Track { run: r.byte(), spans: r.byte() % 2 == 1 },
            2 => {
                let (run, track) = (r.byte(), r.byte());
                let start = u16::from_le_bytes([r.byte(), r.byte()]);
                let (len, flags) = (r.byte(), r.byte());
                let n = usize::from(r.byte()) % (PAYLOAD_BYTES_MAX + 1);
                let payload = (0..n).map(|_| r.byte()).collect();
                Op::Push { run, track, start, len, flags, payload }
            }
            3 => Op::Seal { run: r.byte() },
            4 => Op::Close { run: r.byte() },
            5 => Op::Reopen { run: r.byte() },
            6 => Op::Cut,
            7 => Op::Snapshot,
            8 => Op::Read,
            9 => Op::Spill,
            _ => Op::CompactRuns { run: r.byte(), also: r.byte(), both: r.byte() % 2 == 1 },
        };
        ops.push(op);
    }
    ops
}

/// The bytes [decode] makes `ops` from: a fuzz seed of a sequence written by hand.
pub fn encode(ops: &[Op]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match op {
            Op::Begin => out.push(0),
            Op::Track { run, spans } => out.extend([1, *run, u8::from(*spans)]),
            Op::Push { run, track, start, len, flags, payload } => {
                let payload = payload.get(..PAYLOAD_BYTES_MAX).unwrap_or(payload);
                let [s0, s1] = start.to_le_bytes();
                out.extend([2, *run, *track, s0, s1, *len, *flags, payload.len() as u8]);
                out.extend_from_slice(payload);
            }
            Op::Seal { run } => out.extend([3, *run]),
            Op::Close { run } => out.extend([4, *run]),
            Op::Reopen { run } => out.extend([5, *run]),
            Op::Cut => out.push(6),
            Op::Snapshot => out.push(7),
            Op::Read => out.push(8),
            Op::Spill => out.push(9),
            Op::CompactRuns { run, also, both } => out.extend([10, *run, *also, u8::from(*both)]),
        }
    }
    out
}

/// Bytes read from the front, 0 past the end.
pub(crate) struct Bytes<'a>(pub(crate) &'a [u8]);

impl Bytes<'_> {
    pub(crate) fn byte(&mut self) -> u8 {
        match self.0.split_first() {
            Some((b, rest)) => {
                self.0 = rest;
                *b
            }
            None => 0,
        }
    }
}
