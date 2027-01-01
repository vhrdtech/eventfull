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
            for mut block in blocks {
                ww_tape::set_id(&mut block, BlockId::new(session, seq)).map_err(StoreError::Block)?;
                seq += 1;
                if !taken(relay.send(block))? {
                    break;
                }
            }
            if !taken(relay.flush())? {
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
