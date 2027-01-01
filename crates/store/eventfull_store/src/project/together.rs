//! Scattered small tracks written together by a gather (CORE-252).
//!
//! A track written live seals a chunk every few seconds, between the chunks of every other track: its few hundred
//! kilobytes lie in thousands of places of the project file, and a whole read of it over a cache of blocks
//! ([FETCH_BLOCK_BYTES]) fetches a block for nearly each chunk. A gather writes the chunks of such a track of a closed
//! run again, one after another, in a piece of their own before the piece it gathers in. Each is the block as it
//! was, under the writer's next block number: its index entry says all the first one says, at another place.
//!
//! The clock map tracks of all the runs count as one: an opening reads each, a chunk or two in a block of its own. A gather
//! that is due writes them together where that saves [MAPS_GAIN_MIN] blocks; none runs for them alone (CORE-254).
//!
//! Nothing else is saved. A reader takes the later of two such entries of one first item
//! ([one_per_first_item](crate::read::one_per_first_item)) and the first one where the later doesn't read; a build that
//! knows nothing of this takes the first, as it does of any chunk met twice. So a track half written again after a
//! kill reads right, part from each, and the next gather sees from the entries what lies together.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::RunId;
use ww_tape::{Block, BlockId, BlockKind, ByteSource, DescribeError, IndexPage, ReadError, SessionTag, TapeReader, WriteError};
use ww_tape_mux::{MuxError, RelayMode, TapeMux};

use super::gather::GatherOptions;
use crate::error::StoreError;
use crate::read::{ChunkRef, chunk_ref, one_per_first_item, read_err, source_err};
use crate::sink::{RunTapes, SinkError};
use crate::sources::PieceFile;

/// Bytes a window on another PC fetches at once (CORE-247): what a track's spread is counted in.
pub(super) const FETCH_BLOCK_BYTES: u64 = 256 << 10;

/// Fewest blocks an opening must save by the clock map tracks lying together: their piece costs it one or two.
const MAPS_GAIN_MIN: u64 = 4;

/// An events track of a closed run, by its number: whose it is, and whether it is a clock map track.
pub(super) type Tracks = BTreeMap<u32, (RunId, bool)>;

/// The scattered tracks a gather writes together, as [find] found them.
#[derive(Debug, Default)]
pub(super) struct Scattered {
    tracks: Vec<Track>,
    /// The clock map tracks, none scattered by itself, where they are worth writing with the others
    maps: Vec<Track>,
    /// The runs whose tracks were all looked at
    pub(super) looked: Vec<RunId>,
    /// Bytes of index pages read
    pub(super) read: u64,
}

/// A scattered track: its chunks as a reader lists them.
#[derive(Debug)]
struct Track {
    number: u32,
    chunks: Vec<ChunkRef>,
    bytes: u64,
    /// Blocks a whole read of it fetches less once it lies together
    gain: u64,
}

/// The fetch blocks `chunks` lie in, and their bytes.
fn spread(chunks: &[ChunkRef]) -> (u64, u64) {
    let mut blocks = BTreeSet::new();
    let mut bytes = 0_u64;
    for c in chunks {
        let end = c.offset.saturating_add(u64::from(c.len).saturating_sub(1));
        blocks.extend(c.offset / FETCH_BLOCK_BYTES..=end / FETCH_BLOCK_BYTES);
        bytes = bytes.saturating_add(u64::from(c.len));
    }
    (blocks.len() as u64, bytes)
}

impl Track {
    /// `chunks` of track `number`, found in any order, when they lie scattered by `options`.
    fn of(number: u32, chunks: &[ChunkRef], options: &GatherOptions) -> Option<Self> {
        let (blocks, bytes) = spread(chunks);
        let together = bytes.div_ceil(FETCH_BLOCK_BYTES);
        let scattered = options.scatter_min >= 2 && blocks >= together.saturating_mul(u64::from(options.scatter_min));
        (scattered && bytes <= options.together_track_max.get()).then(|| Self {
            number,
            chunks: chunks.to_vec(),
            bytes,
            gain: blocks - together,
        })
    }

    /// The clock map tracks `maps`, by number, where an opening saves [MAPS_GAIN_MIN] blocks once they lie together, else none.
    fn of_maps(maps: Vec<(u32, Vec<ChunkRef>)>, options: &GatherOptions) -> Vec<Self> {
        let all: Vec<ChunkRef> = maps.iter().flat_map(|(_, chunks)| chunks.iter().copied()).collect();
        let (blocks, bytes) = spread(&all);
        let gain = blocks.saturating_sub(bytes.div_ceil(FETCH_BLOCK_BYTES));
        if gain < MAPS_GAIN_MIN || bytes > options.together_track_max.get() {
            return Vec::new();
        }
        let track = |(number, chunks): (u32, Vec<ChunkRef>)| Self { number, bytes: spread(&chunks).1, chunks, gain: 0 };
        maps.into_iter().map(track).collect()
    }
}

/// The index pages of one track's events chunks, and its entries found in pages of several tracks.
#[derive(Debug, Default)]
struct Listed {
    pages: Vec<(usize, IndexPage)>,
    mixed: Vec<ChunkRef>,
}

/// The scattered events tracks among `tracks` in the project file `file`, of the runs `runs` in the order given, each
/// run's tracks looked at whole: the pieces' page tables are read, then the pages of each run's tracks. The piece of
/// seq `written` is passed over: the one being written, which has no pages yet.
///
/// A track with a chunk that is not the block its entry names is left out, each chunk read for it.
///
/// Past `bytes_max` of index pages read and chunks to write, it reads no more pages that tracks share and stops before
/// the next run, once a run had a scattered track. It takes no more chunks than `all_max` bytes: the
/// tracks that gain most for their bytes first.
pub(super) fn find(
    file: &Arc<PieceFile>,
    (tracks, runs): (&Tracks, &[RunId]),
    options: &GatherOptions,
    (bytes_max, all_max): (u64, u64),
    written: Option<u64>,
) -> Result<Scattered, StoreError> {
    let mut found = Scattered::default();
    if tracks.is_empty() || options.scatter_min < 2 {
        found.looked = runs.to_vec();
        return Ok(found);
    }
    let _hold = file.hold();
    let t = TapeReader::open(&**file).map_err(read_err)?;
    let seq = |info: &ww_tape::PieceInfo| info.head_read().and_then(|h| h.head.as_ref()).map(|(h, _)| h.ident.seq);
    let mut listed: BTreeMap<u32, Listed> = BTreeMap::new();
    // the newest pieces first: theirs are the runs looked at first
    for (piece, info) in t.pieces().iter().enumerate().rev() {
        if written.is_some() && seq(info) == written {
            continue;
        }
        let pages = match t.piece_pages(piece) {
            Ok(pages) => pages,
            Err(ReadError::Source(e)) => return Err(source_err(e)),
            // a piece whose index doesn't read keeps its chunks where they are
            Err(_) => continue,
        };
        let start = info.start;
        for page in pages.into_iter().filter(|p| p.key.kind == BlockKind::Events) {
            match page.row.number {
                Some(n) if tracks.contains_key(&n) => listed.entry(n).or_default().pages.push((piece, page)),
                Some(_) => {}
                // past the bound, tracks in pages they share with others wait for the next gather
                None if found.read > bytes_max => {}
                None => {
                    found.read = found.read.saturating_add(page_bytes(&page));
                    let Some(entries) = entries_of(&t, piece, &page)? else { continue };
                    for e in entries.iter().filter(|e| tracks.contains_key(&e.number)) {
                        listed.entry(e.number).or_default().mixed.push(chunk_ref(piece, start, e));
                    }
                }
            }
        }
    }
    let (mut chunks_bytes, mut any) = (0_u64, false);
    let mut maps = Vec::new();
    for run in runs {
        // the first run with a scattered track is taken whatever it costs, so that each gather gets on
        if any && found.read.saturating_add(chunks_bytes) > bytes_max {
            break;
        }
        for (number, (_, is_map)) in tracks.iter().filter(|(_, (of, _))| of == run) {
            let Some(l) = listed.remove(number) else { continue };
            let mut chunks = l.mixed;
            for (piece, page) in &l.pages {
                found.read = found.read.saturating_add(page_bytes(page));
                let start = t.pieces().get(*piece).map_or(0, |info| info.start);
                if let Some(entries) = entries_of(&t, *piece, page)? {
                    chunks.extend(entries.iter().filter(|e| e.number == *number).map(|e| chunk_ref(*piece, start, e)));
                }
            }
            chunks.sort_by_key(|c| (c.first_item, c.piece, c.offset));
            one_per_first_item(&mut chunks, drop);
            if let Some(track) = Track::of(*number, &chunks, options) {
                any = true;
                chunks_bytes = chunks_bytes.saturating_add(track.bytes);
                found.tracks.push(track);
            } else if *is_map {
                maps.push((*number, chunks));
            }
        }
        found.looked.push(*run);
    }
    // most blocks gained per byte first: a/b > c/d as a*d > c*b
    found
        .tracks
        .sort_by(|a, b| (u128::from(b.gain) * u128::from(a.bytes)).cmp(&(u128::from(a.gain) * u128::from(b.bytes))));
    let mut all = 0_u64;
    found.tracks.retain(|t| {
        all = all.saturating_add(t.bytes);
        all <= all_max
    });
    // a track with a chunk that doesn't read stays as it lies: a gather that runs for it alone would write nothing
    let mut unread = None;
    let mut reads = |t: &Track| match read_blocks(file, &t.chunks) {
        Ok(blocks) => blocks.is_some(),
        Err(e) => {
            unread.get_or_insert(e);
            false
        }
    };
    found.tracks.retain(&mut reads);
    found.maps = Track::of_maps(maps, options);
    found.maps.retain(&mut reads);
    unread.map_or(Ok(found), Err)
}

/// Bytes of the entries of `page`.
fn page_bytes(page: &IndexPage) -> u64 {
    page.span().map_or(0, |(_, len)| len)
}

/// The entries of `page` of piece `piece`; None for a page that doesn't read, whose chunks stay where they are.
fn entries_of(t: &TapeReader<&PieceFile>, piece: usize, page: &IndexPage) -> Result<Option<Vec<ww_tape::index::IndexEntry>>, StoreError> {
    match t.page_entries(piece, page) {
        Ok(entries) => Ok(Some(entries)),
        Err(ReadError::Source(e)) => Err(source_err(e)),
        Err(_) => Ok(None),
    }
}

impl Scattered {
    /// The numbers of the tracks to be written.
    pub(super) fn numbers(&self) -> BTreeSet<u32> {
        self.tracks.iter().chain(&self.maps).map(|t| t.number).collect()
    }

    /// Whether no track is scattered by itself, so that no gather runs for them.
    pub(super) fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Write each track's chunks again through `mux`, read from `file`, a track after the other and each in item order:
    /// a track with a chunk that doesn't read as its entry says stays as it is, as does one whose next item number the writer
    /// waits for: copies of older chunks don't tell it. The chunks written.
    pub(super) fn put(&self, file: &Arc<PieceFile>, mux: &TapeMux<RunTapes>) -> Result<u64, StoreError> {
        let relay = mux.relay(RelayMode::Adopt);
        // numbered in a row, so the writer sees no block lost between them
        let session = SessionTag::from_u32(0);
        let mut seq = 0_u64;
        let _hold = file.hold();
        for track in self.tracks.iter().chain(&self.maps) {
            let Some(blocks) = read_blocks(file, &track.chunks)? else {
                continue;
            };
            let first = seq;
            let mut sent = true;
            for mut block in blocks {
                ww_tape::set_id(&mut block, BlockId::new(session, seq)).map_err(StoreError::Block)?;
                seq += 1;
                sent = taken(relay.send(block))?;
                if !sent {
                    break;
                }
            }
            // a refusal is told once: by the send of a later block, or by the flush. It holds for each block of the track, so
            // the next track takes their numbers
            let flushed = taken(relay.flush())?;
            if !(sent && flushed) {
                seq = first;
            }
        }
        mux.flush().map_err(StoreError::Mux)?;
        Ok(seq)
    }
}

/// Whether the writer took the copies `sent` tells of; false where it waits for the number of their track's next item.
fn taken<T>(sent: Result<T, MuxError<SinkError>>) -> Result<bool, StoreError> {
    match sent {
        Ok(_) => Ok(true),
        Err(MuxError::Refused(WriteError::Describe(DescribeError::ItemsUnproven { .. }))) => Ok(false),
        Err(e) => Err(StoreError::Mux(e)),
    }
}

/// The blocks of `chunks` read from `file`; None when one is not the events chunk its entry names.
fn read_blocks(file: &PieceFile, chunks: &[ChunkRef]) -> Result<Option<Vec<Vec<u8>>>, StoreError> {
    let mut blocks = Vec::with_capacity(chunks.len());
    for c in chunks {
        let mut buf = vec![0; c.len as usize];
        file.read_at(c.offset, &mut buf).map_err(source_err)?;
        let is_chunk = Block::read(&buf).is_ok_and(|b| {
            let head = b.chunk().map(|chunk| chunk.head());
            b.kind == BlockKind::Events && head.is_some_and(|h| h.first_item.get() == c.first_item && u64::from(h.count) == c.count)
        });
        if !is_chunk {
            return Ok(None);
        }
        blocks.push(buf);
    }
    Ok(Some(blocks))
}

#[cfg(test)]
mod tests {
    use eventfull_core::EventsDef;
    use shrink_wrap::prelude::RefVec;
    use ww_tape::index::BlockCount;
    use ww_tape::{ClockKey, ClockSpec, FileBlocks, ItemNum, Items, OwnerId, Recovery, TrackKind, TrackNum, TrackRepeat, TrackSpec};
    use ww_tape_mux::{EventsOptions, MuxOptions};

    use super::*;
    use crate::files::FileSystem;
    use crate::sources::{OPEN_FILES_MAX, OpenFiles};
    use crate::{Marks, ProjectOptions};

    const OWNER: OwnerId = OwnerId([7; 32]);
    /// Items of each chunk, and bytes of each: a block takes the sender longer than the writing thread, which refuses it unread
    const ITEMS: u64 = 3;
    const ITEM_BYTES: usize = 20_000;
    /// Chunks of each track before the loss
    const CHUNKS: u64 = 20;

    /// The numbers of the tracks "0", "1" and "2" on `mux`, each defined.
    fn define(mux: &TapeMux<RunTapes>) -> [TrackNum; 3] {
        let clock = mux.define_clock(ClockSpec::order(ClockKey(1), "order")).expect("a clock");
        ["0", "1", "2"].map(|name| {
            let track = TrackSpec {
                key: crate::describe::store_key(name),
                clock,
                dimensions: RefVec::Slice { slice: &[] },
                items: Items::RawBytes,
                label: name,
                repeat: TrackRepeat::Stream,
                kind: TrackKind::Events(EventsDef::INSTANTS),
                relations: RefVec::Slice { slice: &[] },
                owner: [0; 32],
                defined_twice: false,
            };
            mux.define_track(track).expect("a track")
        })
    }

    /// Write chunk `n` of track `track`.
    fn chunk(mux: &TapeMux<RunTapes>, track: TrackNum, n: u64) {
        let options = EventsOptions {
            first_item: ItemNum::new(n * ITEMS),
            latency: None,
            payload_codec: ww_tape::payloads::PayloadCodec::Raw,
            summaries: false,
            ..EventsOptions::default()
        };
        let mut h = mux.events(track, options).expect("a handle");
        for item in n * ITEMS..(n + 1) * ITEMS {
            let at = i64::try_from(item).expect("small");
            h.push(at, at, 0, &item.to_le_bytes().repeat(ITEM_BYTES / 8)).expect("an item");
        }
        h.finish().expect("a chunk");
        mux.flush().expect("written");
    }

    /// A good block of a file: where it lies, its kind, its count, and its track, first item and items when it holds events.
    struct Good {
        at: u64,
        kind: BlockKind,
        count: BlockCount,
        chunk: Option<(u32, ChunkRef)>,
    }

    fn blocks(path: &std::path::Path) -> Vec<Good> {
        let bytes = std::fs::read(path).expect("read");
        let mut blocks = FileBlocks::with_recovery(&bytes[..], Recovery::Resync);
        let mut out = Vec::new();
        while let Some(b) = blocks.next_block() {
            // the bytes lost
            let Ok(b) = b else { continue };
            let events = (b.kind == BlockKind::Events).then(|| b.chunk().expect("a chunk").head());
            let (kind, count, len) = (b.kind, BlockCount::of(&b), b.bytes().len());
            let at = blocks.offset();
            let chunk = events.map(|h| {
                let c = ChunkRef {
                    piece: 0,
                    offset: at,
                    len: u32::try_from(len).expect("small"),
                    first_item: h.first_item.get(),
                    count: u64::from(h.count),
                    first_tick: 0,
                    last_tick: 0,
                    latest_end: 0,
                    range: None,
                    relation_break: false,
                    grid_start: false,
                };
                (h.track_number.get(), c)
            });
            out.push(Good { at, kind, count, chunk });
        }
        out
    }

    /// A track whose next item number is lost is refused, by the send of a later block or by the flush as the writing thread gets
    /// on: the numbers of its blocks are the next track's, and no block is told lost between the copies.
    #[test]
    fn a_track_refused_leaves_no_gap_between_the_copies_around_it() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("t.wwt");
        let options = ProjectOptions::deterministic();
        let tapes = || RunTapes::file(&path, Marks::default());
        let chain = || options.chain(crate::project::PieceTapes::One);
        let mux = TapeMux::create(tapes(), OWNER, 0, &[], chain(), MuxOptions::default()).expect("created");
        let numbers = define(&mux);
        for n in 0..CHUNKS {
            for track in [numbers[1], numbers[2], numbers[0]] {
                chunk(&mux, track, n);
            }
        }
        mux.close().expect("closed");
        let older = std::fs::metadata(&path).expect("a file").len();
        let (mux, _) = TapeMux::resume(tapes(), OWNER, 0, chain(), MuxOptions::default()).expect("resumed");
        assert_eq!(define(&mux), numbers);
        chunk(&mux, numbers[1], CHUNKS);
        chunk(&mux, numbers[2], CHUNKS);
        mux.close().expect("closed");

        // the last chunk of track "0" lost with the end behind it, and the newest end torn off
        let good = blocks(&path);
        let lost = good.iter().rfind(|b| b.at < older && b.chunk.is_some()).expect("a chunk").at;
        let end = good.iter().rfind(|b| b.chunk.is_some()).and_then(|b| b.chunk).expect("a chunk").1;
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.truncate(usize::try_from(end.offset).expect("fits") + end.len as usize);
        let lost = usize::try_from(lost).expect("fits")..usize::try_from(older).expect("fits");
        bytes.get_mut(lost).expect("within the file").fill(0);
        std::fs::write(&path, &bytes).expect("write");

        let (mux, resumed) = TapeMux::resume(tapes(), OWNER, 0, chain(), MuxOptions::default()).expect("resumed");
        assert_eq!(define(&mux), numbers);
        assert_eq!(resumed.items_unproven, [numbers[0]]);
        let track = |number: TrackNum| {
            let chunks: Vec<_> = blocks(&path)
                .iter()
                .filter_map(|b| b.chunk)
                .filter(|(n, _)| *n == number.get())
                .map(|(_, c)| c)
                .collect();
            Track { number: number.get(), chunks, bytes: 0, gain: 0 }
        };
        // refused often enough that some send tells it, whatever the threads do
        let refused = (0..200).map(|_| track(numbers[0]));
        let tracks: Vec<_> = std::iter::once(track(numbers[1])).chain(refused).chain([track(numbers[2])]).collect();
        let found = Scattered { tracks, ..Scattered::default() };
        let file = OpenFiles::marking(FileSystem::shared(), OPEN_FILES_MAX, Marks::default())
            .get(&path)
            .expect("opens");
        let from = std::fs::metadata(&path).expect("a file").len();
        assert_eq!(found.put(&file, &mux).expect("put"), 2 * (CHUNKS + 1), "the chunks of the two tracks proven");
        mux.close().expect("closed");

        let written = blocks(&path);
        let copies: Vec<_> = written
            .iter()
            .filter(|b| b.at >= from)
            .filter_map(|b| b.chunk)
            .map(|(n, c)| (n, c.first_item, c.count))
            .collect();
        let want: Vec<_> = [numbers[1], numbers[2]]
            .iter()
            .flat_map(|t| (0..=CHUNKS).map(|n| (t.get(), n * ITEMS, ITEMS)))
            .collect();
        assert_eq!(copies, want);
        let counted: Vec<_> = written.iter().filter(|b| b.at >= end.offset).collect();
        for (before, next) in counted.iter().zip(counted.iter().skip(1)) {
            let missing = before.count.missing_to(&next.count);
            assert!(
                missing.is_none_or(|n| n == 0),
                "{missing:?} blocks told lost before the {:?} at {}",
                next.kind,
                next.at
            );
        }
    }
}
