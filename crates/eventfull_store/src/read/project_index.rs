//! A project file's index read once and shared by the readers of its runs.
//!
//! Every run of a project keeps its events tracks and slow series in the project file: one chain of pieces holding
//! the tracks of hundreds of runs. A run's reader takes only its own tracks of it ([TrackOwner::Of]), but finding
//! them means reading the piece's whole index: every entry, every definition, every block of records. Read again by
//! each run's reader, a project of 264 runs pays that read 264 times over: a timeline of all its tracks took seconds.
//!
//! [ProjectIndex] reads it once. Each definition is classified by whose it is ([Passed]), and each entry is filed
//! under the owner of its track, or of the records in its block. A run's reader then takes its own entries and passes
//! over the other owners' definitions without decoding them ([Described::pass](crate::describe::Described::pass)):
//! its open costs what its own data costs, whatever else the project holds. An entry whose owner can't be told (a
//! block that doesn't read, a track no definition names) goes to every reader, as each read it before.
//!
//! The process keeps the indexes of the last [PROJECT_INDEXES_MAX] project files read, each by the file's identity,
//! size and change time ([PieceId]): the same bytes read the same, and a file written on since is read again.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

use ww_tape::index::IndexEntry;
use ww_tape::{Block, BlockKind, ByteSource, OwnerId, PieceInfo};

use super::{Damage, PieceFound, SourceFound, find_pieces, piece_owner, source_err};
use crate::describe::{Passed, tracks_defined};
use crate::error::StoreError;
use crate::sync::Guarded;
use crate::verdicts::PieceId;

/// Project files whose indexes the process keeps, the least recently used let go past it.
pub const PROJECT_INDEXES_MAX: usize = 4;

/// A project file's pieces as [find_pieces] finds them, each piece's entries filed by owner.
#[derive(Debug)]
pub(crate) struct ProjectIndex {
    infos: Arc<Vec<PieceInfo>>,
    len: u64,
    /// What finding the pieces passed over: every reader reports it
    damage: Vec<Damage>,
    /// Each piece's entries and definitions, None where its index doesn't read
    pieces: Vec<Option<Filed>>,
}

/// A piece's index with its entries filed by owner.
#[derive(Debug)]
struct Filed {
    found: PieceFound,
    /// Positions in the entries of each owner's, in order
    by_owner: BTreeMap<[u8; 32], Vec<u32>>,
    /// Positions of the entries every reader takes, in order
    every: Vec<u32>,
}

/// Who takes an entry of a piece read for one owner's tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The reader of this owner's tracks
    Of([u8; 32]),
    /// Every reader: what it is can't be told
    Every,
    /// No reader of one owner's tracks: an entry track, the piece's own tracks in a piece no run owns
    Nobody,
}

impl ProjectIndex {
    /// Read the index of the project file `src`, its source 0.
    pub(crate) fn read<S: ByteSource + ?Sized>(src: &S) -> Result<Self, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let mut damage = Vec::new();
        let (infos, len, found) = find_pieces(src, 0, true, &mut damage)?;
        let mut pieces = Vec::with_capacity(found.len());
        for (info, found) in infos.iter().zip(found) {
            pieces.push(match found {
                Some(f) => Some(file(src, info, f)?),
                None => None,
            });
        }
        Ok(Self { infos, len, damage, pieces })
    }

    /// What finding the pieces passed over.
    pub(crate) fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// The pieces as [find_pieces] finds them, each with only the entries a reader of `owner`'s tracks takes.
    pub(crate) fn of(&self, owner: OwnerId) -> SourceFound {
        let found = self
            .pieces
            .iter()
            .map(|p| {
                p.as_ref().map(|f| {
                    let own = f.by_owner.get(&owner.0).map_or(&[][..], Vec::as_slice);
                    let entries = merged(own, &f.every).filter_map(|n| f.found.entries.get(n as usize).copied()).collect();
                    PieceFound {
                        entries,
                        definitions: Arc::clone(&f.found.definitions),
                        passed: Arc::clone(&f.found.passed),
                        lost: f.found.lost.clone(),
                        partial: f.found.partial,
                    }
                })
            })
            .collect();
        (Arc::clone(&self.infos), self.len, found)
    }
}

/// The positions of `a` and `b`, both ascending, in order and each once.
fn merged<'a>(a: &'a [u32], b: &'a [u32]) -> impl Iterator<Item = u32> + 'a {
    let (mut i, mut j) = (0, 0);
    core::iter::from_fn(move || {
        let (x, y) = (a.get(i).copied(), b.get(j).copied());
        match (x, y) {
            (Some(x), Some(y)) if x == y => {
                i += 1;
                j += 1;
                Some(x)
            }
            (Some(x), Some(y)) if x < y => {
                i += 1;
                Some(x)
            }
            (Some(x), None) => {
                i += 1;
                Some(x)
            }
            (_, Some(y)) => {
                j += 1;
                Some(y)
            }
            (None, None) => None,
        }
    })
}

/// Piece `info` of `src` as `found` lists it, its definitions classified and its entries filed by owner.
fn file<S: ByteSource + ?Sized>(src: &S, info: &PieceInfo, mut found: PieceFound) -> Result<Filed, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    found.passed = found.definitions.iter().map(|d| Passed::of(d)).collect();
    let piece = piece_owner(info);
    // whose each track number is, by the definitions in force at the piece's end, as a reader holds them
    let mut tracks: BTreeMap<u32, Whose> = BTreeMap::new();
    for d in found.definitions.iter() {
        for (number, owner, entry) in tracks_defined(d) {
            let whose = if number == crate::livelog::LIVE_LOG_TRACK || entry {
                Whose::Nobody
            } else if owner != [0; 32] {
                Whose::Of(owner)
            } else {
                // the piece's own tracks are its owner's: a run's in its own piece, nobody's in the project's
                piece.map_or(Whose::Nobody, |p| Whose::Of(p.0))
            };
            tracks.insert(number, whose);
        }
    }
    let of_track = |number: u32| tracks.get(&number).copied().unwrap_or(Whose::Every);
    let mut by_owner: BTreeMap<[u8; 32], Vec<u32>> = BTreeMap::new();
    let mut every = Vec::new();
    let mut put = |n: usize, whose: &[Whose]| {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        if whose.contains(&Whose::Every) {
            every.push(n);
            return;
        }
        for w in whose {
            if let Whose::Of(o) = w {
                let list = by_owner.entry(*o).or_default();
                if list.last() != Some(&n) {
                    list.push(n);
                }
            }
        }
    };
    let entries = &found.entries;
    let mut buf = Vec::new();
    let mut n = 0;
    while let Some(e) = entries.get(n) {
        match e.kind {
            BlockKind::Events | BlockKind::Series | BlockKind::Summary => {
                put(n, &[of_track(e.number)]);
                n += 1;
            }
            BlockKind::Records => {
                // a block of state records has an entry per record: the block's entries go together
                let end = n + entries
                    .get(n..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|x| x.offset == e.offset && x.kind == e.kind)
                    .count();
                let whose = block_owners(src, info, e, &found.lost, &of_track, &mut buf)?;
                for m in n..end {
                    put(m, &whose);
                }
                n = end;
            }
            // definitions are taken from the lookup, a piece head or close from the piece: no reader reads it here
            _ => n += 1,
        }
    }
    Ok(Filed { found, by_owner, every })
}

/// Whose the records of the block of entry `e` of piece `info` are: the owners of their tracks, or every reader
/// where the block doesn't read, is a lost block of definitions, or holds a record of a track no definition names.
fn block_owners<S: ByteSource + ?Sized>(
    src: &S,
    info: &PieceInfo,
    e: &IndexEntry,
    lost: &[u64],
    of_track: &impl Fn(u32) -> Whose,
    buf: &mut Vec<u8>,
) -> Result<Vec<Whose>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    if lost.contains(&e.offset) {
        return Ok(vec![Whose::Every]);
    }
    buf.resize(e.len as usize, 0);
    src.read_at(info.start + e.offset, buf).map_err(source_err)?;
    let Ok(block) = Block::read(buf) else {
        return Ok(vec![Whose::Every]);
    };
    let mut decoded = Vec::new();
    let Ok(block) = block.decode(&mut decoded) else {
        return Ok(vec![Whose::Every]);
    };
    let mut whose = Vec::new();
    for r in block.records() {
        let Ok(r) = r else { return Ok(vec![Whose::Every]) };
        if let ww_tape::RecordTrack::Data(track) = r.track {
            let w = of_track(track.get());
            if !whose.contains(&w) {
                whose.push(w);
            }
        }
    }
    Ok(whose)
}

/// Project indexes by the piece file each was read of, the most recently used last.
type Kept = VecDeque<(PieceId, Arc<ProjectIndex>)>;

/// The indexes the process keeps.
// spirit-level: allow(static-interior-mutability) a project file's index is shared by every store and reader of it in the process, as its verdicts are
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

/// The index of the project file whose open piece file is `id`: kept when the process read the same bytes before,
/// else read by `read` and kept.
pub(crate) fn kept(id: &PieceId, read: impl FnOnce() -> Result<ProjectIndex, StoreError>) -> Result<Arc<ProjectIndex>, StoreError> {
    {
        let mut kept = KEPT.held("no panic holds the project indexes");
        if let Some(at) = kept.iter().position(|(k, _)| k == id)
            && let Some(hit) = kept.remove(at)
        {
            let index = Arc::clone(&hit.1);
            kept.push_back(hit);
            return Ok(index);
        }
    }
    // read with no lock held: another file's readers go on meanwhile
    let index = Arc::new(read()?);
    let mut kept = KEPT.held("no panic holds the project indexes");
    if !kept.iter().any(|(k, _)| k == id) {
        kept.push_back((id.clone(), Arc::clone(&index)));
    }
    while kept.len() > PROJECT_INDEXES_MAX {
        kept.pop_front();
    }
    Ok(index)
}
