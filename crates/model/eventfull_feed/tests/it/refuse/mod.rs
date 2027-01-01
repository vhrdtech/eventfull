//! What a receiver refuses, and what it keeps.

mod blocks;
mod definitions;
mod given;
mod owner;
mod resume;

use crate::TakeOne as _;
use eventfull_feed::{CutLimits, Cutter, EventItems, Fault, Receiver, TrackForm};
use eventfull_feed_api::{BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, HowOwned, Input, Limits, RunId};
use exact_units::Fixed;
use ww_tape::chunk::{chunk_len, write_chunk};
use ww_tape::{Block, BlockId, ChunkHead, Codec, ColumnKind, ColumnSpec, DescribeOwned, ItemNum, SeriesGrid, SessionTag};

use crate::made::{EVENTS, IQ, blocks_of, made, record, track};

const RUN: RunId = RunId { record: [1; 16], nonce: 1 };

/// Where the made definitions are.
const CLOCK_DEF: usize = 0;
const EVENTS_DEF: usize = 1;
const IQ_DEF: usize = 2;

fn inputs() -> [Input; 2] {
    [EVENTS, IQ].map(|n| Input {
        track: track(n),
        run: RUN,
        first_item: ItemNum::ZERO,
        by_module: false,
    })
}

fn define(bytes: Vec<u8>) -> FrameOwned {
    let len = Fixed::new(u32::try_from(bytes.len()).expect("small"));
    FrameOwned::Define(DefinePartOwned { at: Fixed::new(0), len, bytes })
}

/// A receiver with the made tracks attached and `definitions` taken.
fn defined(limits: Limits, definitions: &[DescribeOwned]) -> Receiver {
    let mut r = Receiver::new(limits);
    r.begin_inputs(&inputs());
    for d in definitions {
        r.take_one(define(record(d))).expect("a definition that is right");
    }
    r
}

/// A receiver with the made tracks attached and defined.
fn receiver(limits: Limits) -> Receiver {
    defined(limits, &made().definitions)
}

fn form(definition: &DescribeOwned) -> TrackForm {
    TrackForm::read(&record(definition)).expect("a track that a feed carries")
}

/// A whole block in one part.
fn part(number: u32, first: u64, bytes: Vec<u8>) -> BlockPartOwned {
    BlockPartOwned {
        track: track(number),
        first_item: ItemNum::new(first),
        at: Fixed::new(0),
        len: Fixed::new(u32::try_from(bytes.len()).expect("small")),
        bytes,
    }
}

/// `items` in one block of the events track that `definition` says, the first numbered `first`.
fn block_of(definition: &DescribeOwned, first: u64, items: &EventItems) -> BlockPartOwned {
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let mut blocks = blocks_of(cutter.events(&form(definition), ItemNum::new(first), items).expect("items that cut"));
    assert_eq!(blocks.len(), 1, "one block");
    part(EVENTS, first, blocks.remove(0).bytes.to_vec())
}

/// A block of the first `count` events as if `first` were the number of the first.
fn events(first: u64, count: usize) -> BlockPartOwned {
    let made = made();
    block_of(&made.definitions[EVENTS_DEF], first, &made.events.part(0..count).expect("there are as many"))
}

/// A block of `count` samples from number `first` on `grid`.
fn samples(first: u64, count: usize, grid: SeriesGrid) -> BlockPartOwned {
    let made = made();
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let at = (ItemNum::new(first), grid);
    let cut = cutter.samples(&form(&made.definitions[IQ_DEF]), at, &made.samples[..count * 2]);
    let mut blocks = blocks_of(cut.expect("samples that cut"));
    assert_eq!(blocks.len(), 1, "one block");
    part(IQ, first, blocks.remove(0).bytes.to_vec())
}

fn end(number: u32, items: u64) -> FrameOwned {
    FrameOwned::End(EndOwned {
        track: track(number),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

/// The two halves of a block.
fn halves(whole: &BlockPartOwned) -> [BlockPartOwned; 2] {
    let (a, b) = whole.bytes.split_at(whole.bytes.len() / 2);
    let at = Fixed::new(u32::try_from(a.len()).expect("small"));
    [
        BlockPartOwned { bytes: a.to_vec(), ..whole.clone() },
        BlockPartOwned { at, bytes: b.to_vec(), ..whole.clone() },
    ]
}

fn refused(r: &mut Receiver, frame: FrameOwned) -> Fault {
    r.take_one(frame).expect_err("a frame that must be refused")
}

/// A block taken apart, to write it again with something changed and its checksums good.
struct Lie {
    head: ChunkHead,
    columns: Vec<(ColumnSpec, Vec<u8>)>,
}

impl Lie {
    fn of(block: &BlockPartOwned) -> Self {
        let whole = Block::read(&block.bytes).expect("a good block");
        let chunk = whole.chunk().expect("a chunk");
        let columns = chunk.columns().map(|c| {
            let spec = ColumnSpec { kind: c.kind, codec: c.codec, param: c.param, len: c.bytes.len() };
            (spec, c.bytes.to_vec())
        });
        Self { head: chunk.head(), columns: columns.collect() }
    }

    /// The block, in a frame that says what its head says.
    fn block(&self) -> BlockPartOwned {
        let columns: Vec<(ColumnSpec, &[u8])> = self.columns.iter().map(|(spec, bytes)| (*spec, bytes.as_slice())).collect();
        let specs: Vec<ColumnSpec> = self.columns.iter().map(|(spec, _)| *spec).collect();
        let mut bytes = vec![0; chunk_len(&self.head, &specs, 0)];
        let id = BlockId::new(SessionTag::writable(1), 0);
        let len = write_chunk(&mut bytes, id, &self.head, &columns, 0).expect("a head that a writer takes");
        bytes.truncate(len);
        part(self.head.track_number.get(), self.head.first_item.get(), bytes)
    }

    /// The block with a last column of flag runs that holds `column`, whatever that says: a writer refuses a bad one.
    fn flagged(mut self, column: &[u8]) -> BlockPartOwned {
        /// A column kind that a writer lets through and no reader knows
        const UNKNOWN: u8 = 200;
        let spec = ColumnSpec {
            kind: ColumnKind::Other(UNKNOWN),
            codec: Codec::FLAG_RUNS,
            param: 0,
            len: column.len(),
        };
        self.columns.push((spec, column.to_vec()));
        let mut block = self.block();
        let bytes = &mut block.bytes;
        // the kind in the entry of the column, then the checksums of the head and of the block
        let entry = [UNKNOWN, Codec::FLAG_RUNS.0, 0, 0];
        let kind = bytes.windows(entry.len()).position(|w| w == entry).expect("the entry of the column");
        bytes[kind] = ColumnKind::Flags.to_u8();
        let payload_at = u32::from_le_bytes(bytes[32..36].try_into().expect("4 bytes"));
        let payload_at = usize::try_from(payload_at).expect("small");
        let crc = crc32c(&[&bytes[..28], &bytes[32..payload_at]].concat());
        bytes[28..32].copy_from_slice(&crc.to_le_bytes());
        let end = bytes.len() - 4;
        let crc = crc32c(&bytes[..end]);
        bytes[end..].copy_from_slice(&crc.to_le_bytes());
        block
    }
}

/// CRC-32C bit by bit: the checksum of a block and of its head.
fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 { crc >> 1 } else { (crc >> 1) ^ 0x82f6_3b78 };
        }
    }
    !crc
}
