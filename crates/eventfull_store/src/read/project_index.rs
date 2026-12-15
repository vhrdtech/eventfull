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
//! size and change time ([PieceId]): the same bytes read the same, and a file written on since is read again, its
//! index of fewer bytes let go.
//!
//! The chunk and summary lists of the tracks a definition names are left in their pages, unread ([super::chunk_list]),
//! and each page filed under its track's owner as an entry is: a run's reader pages them as a stream file's reader
//! does.
//!
//! A store open to read follows the file as it grows ([ProjectFollower](crate::follow::ProjectFollower)). Its follow
//! starts right after the newest checkpoint of the file's last piece ([FollowFrom]); what lies before is taken from
//! the index: the blocks of definitions and entries ([ProjectIndex::shared_before]), and the blocks of the runs not
//! closed there ([ProjectIndex::owned_before]), their events pages read then.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{Block, BlockKind, ByteSource, OwnerId, PieceInfo, ReadError, RecordTrack, Slot, TapeReader};
use ww_tape_fs::follow::FollowFrom;

use super::{Damage, KeptPiece, PieceFound, SourceFound, kept_pieces, piece_found, piece_owner, read_err, source_err};
use crate::describe::{Described, Passed, tracks_defined};
use crate::error::StoreError;
use crate::sync::Guarded;
use crate::verdicts::PieceId;

/// Project files whose indexes the process keeps, the least recently used let go past it.
pub const PROJECT_INDEXES_MAX: usize = 4;

/// A project file's pieces as [find_pieces] finds them, each piece's entries filed by owner.
#[derive(Debug)]
pub(crate) struct ProjectIndex {
    infos: Arc<Vec<KeptPiece>>,
    len: u64,
    /// What finding the pieces passed over: every reader reports it
    damage: Vec<Damage>,
    /// Each piece's entries and definitions, None where its index doesn't read
    pieces: Vec<Option<Filed>>,
    /// Where a follower of the file starts: right after the newest checkpoint of its last piece
    from: Option<FollowFrom>,
}

/// Whether the scans that found `infos` passed over nothing before byte `at` of the file: no gap, no run dropped, no
/// block taken in place of another, no piece of a format this build doesn't read. A follower starting at `at` takes
/// what lies before from the pieces' indexes only then.
pub(crate) fn scanned_clean<'a>(infos: impl IntoIterator<Item = &'a PieceInfo>, at: u64) -> bool {
    infos
        .into_iter()
        .all(|i| i.version.is_none() && !i.gaps.iter().chain(&i.dropped_runs).any(|(o, _)| *o < at) && !i.replaced.iter().any(|o| *o < at))
}

/// A piece's index with its entries filed by owner.
#[derive(Debug)]
struct Filed {
    found: PieceFound,
    /// Positions in the entries of each owner's, in order
    by_owner: BTreeMap<[u8; 32], Vec<u32>>,
    /// Positions of the entries every reader takes, in order
    every: Vec<u32>,
    /// Positions of the entries of blocks of records that hold definitions or entries, in order
    shared: Vec<u32>,
    /// Positions in the pages ([PieceFound::pages]) of each owner's, in order
    pages_of: BTreeMap<[u8; 32], Vec<u32>>,
    /// Positions of the pages every reader takes, in order
    pages_every: Vec<u32>,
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
        let t = TapeReader::open(src).map_err(read_err)?;
        let mut pieces = Vec::with_capacity(t.pieces().len());
        let mut known = super::known::KnownDefinitions::default();
        // the entries are filed in `pieces`: a reader keeps the pieces without them
        let infos = kept_pieces(&t)?;
        for (piece, info) in infos.iter().enumerate() {
            pieces.push(match piece_found(&t, (piece, 0), true, (&mut known, &mut damage))? {
                Some(f) => Some(file(src, info, f)?),
                None => None,
            });
        }
        let from = match t.pieces().len().checked_sub(1) {
            // a project file is one file: its pieces follow each other in it
            Some(last) => FollowFrom::checkpoint(&t, last, 0).map_err(read_err)?,
            None => None,
        };
        Ok(Self { infos, len: t.len(), damage, pieces, from })
    }

    /// The pieces as found.
    pub(crate) fn infos(&self) -> &[KeptPiece] {
        &self.infos
    }

    /// Where a follower of the file starts when the index holds all that lies before it: no piece whose index
    /// doesn't read, and before the start no block whose owner can't be told, nothing a scan passed over, dropped or
    /// took in place of another. What lies after (a torn end, a block being written) is the follower's to read. None
    /// when the follower reads the file from its first block.
    pub(crate) fn follow_from(&self) -> Option<&FollowFrom> {
        let from = self.from.as_ref()?;
        let at = from.offset();
        let before = |start: u64, offset: u64| start.saturating_add(offset) < at;
        let pieces = self.infos.iter().zip(&self.pieces).all(|(i, p)| {
            p.as_ref()
                .is_some_and(|f| !f.every.iter().any(|n| f.found.entries.get(*n as usize).is_none_or(|e| before(i.start, e.offset))))
        });
        (self.damage.is_empty() && pieces && scanned_clean(self.infos.iter().map(|p| &p.info), at)).then_some(from)
    }

    /// The blocks of definitions and entries that start before byte `at` of the file, in file order: each once, as
    /// (piece, entry).
    pub(crate) fn shared_before(&self, at: u64) -> Vec<(usize, IndexEntry)> {
        self.before(at, |f| f.shared.clone())
    }

    /// The blocks of the tracks of `owners` that start before byte `at` of the file `src`, in file order: each once,
    /// as (piece, entry). Their events chunks' pages are read from `src`; with the blocks, the pages that didn't read.
    pub(crate) fn owned_before<S: ByteSource + ?Sized>(
        &self,
        src: &S,
        owners: &BTreeSet<[u8; 32]>,
        at: u64,
    ) -> Result<(Vec<(usize, IndexEntry)>, u64), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let mut out = self.before(at, |f| {
            let mut own: Vec<u32> = owners.iter().filter_map(|o| f.by_owner.get(o)).flatten().copied().collect();
            own.sort_unstable();
            own
        });
        let mut unread = 0;
        for (piece, (info, f)) in self.infos.iter().zip(&self.pieces).enumerate() {
            let Some(f) = f else { continue };
            let own = owners.iter().filter_map(|o| f.pages_of.get(o)).flatten();
            let pages = own.filter_map(|n| f.found.pages.pages.get(*n as usize)).filter(|p| p.key.kind == BlockKind::Events);
            for page in pages {
                match page.read_entries(src, info) {
                    Ok(entries) => {
                        let before = entries.into_iter().filter(|e| info.start.saturating_add(e.offset) < at);
                        out.extend(before.map(|e| (piece, e)));
                    }
                    Err(ReadError::Source(e)) => return Err(source_err(e)),
                    Err(_) => unread += 1,
                }
            }
        }
        // stable: a block of state records keeps its one entry where it was
        out.sort_by_key(|(piece, e)| (*piece, e.offset));
        Ok((out, unread))
    }

    /// The entries at the positions `of` gives of each piece, before byte `at` of the file, one per block.
    fn before(&self, at: u64, of: impl Fn(&Filed) -> Vec<u32>) -> Vec<(usize, IndexEntry)> {
        let mut out: Vec<(usize, IndexEntry)> = Vec::new();
        for (piece, (info, f)) in self.infos.iter().zip(&self.pieces).enumerate() {
            let Some(f) = f else { continue };
            for n in of(f) {
                let Some(e) = f.found.entries.get(n as usize) else { continue };
                if info.start.saturating_add(e.offset) >= at {
                    break;
                }
                // a block of state records has an entry per record
                if out.last().is_some_and(|(p, last)| *p == piece && last.offset == e.offset) {
                    continue;
                }
                out.push((piece, *e));
            }
        }
        out
    }

    /// Take into `d` the definitions in force at each piece's end that a reader of its owner's tracks takes: those of
    /// other owners pass, as [index_piece](super::index_piece) passes them. One that doesn't take leaves `d` as it was.
    pub(crate) fn describe(&self, d: &mut Described) {
        for f in self.pieces.iter().flatten() {
            for (n, item) in f.found.definitions.iter().enumerate() {
                if f.found.passed.get(n).and_then(Option::as_ref).is_some_and(|p| d.pass(p)) {
                    continue;
                }
                _ = d.take(item);
            }
        }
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
                    let own = f.pages_of.get(&owner.0).map_or(&[][..], Vec::as_slice);
                    let pages: Vec<ww_tape::IndexPage> =
                        merged(own, &f.pages_every).filter_map(|n| f.found.pages.pages.get(n as usize).copied()).collect();
                    let ids: BTreeSet<u64> = pages.iter().map(|p| p.track_id.get()).collect();
                    let stretches = f.found.pages.stretches.iter().filter(|(id, _)| ids.contains(id));
                    let stretches = stretches.map(|(id, s)| (*id, s.clone())).collect();
                    PieceFound {
                        entries,
                        // every reader takes the puts of the state tracks it reads, by number
                        pages: super::chunk_list::PagesFound { pages, stretches, puts: f.found.pages.puts.clone() },
                        definitions: Arc::clone(&f.found.definitions),
                        hashes: Arc::clone(&f.found.hashes),
                        passed: Arc::clone(&f.found.passed),
                        lost: f.found.lost.clone(),
                        partial: f.found.partial,
                        check: f.found.check.clone(),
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
    // and each track id's, every reader's where two definitions name other owners
    let mut ids: BTreeMap<u64, Whose> = BTreeMap::new();
    for d in found.definitions.iter() {
        for t in tracks_defined(d) {
            let whose = if t.number == crate::livelog::LIVE_LOG_TRACK || t.entry {
                Whose::Nobody
            } else if t.owner != [0; 32] {
                Whose::Of(t.owner)
            } else {
                // the piece's own tracks are its owner's: a run's in its own piece, nobody's in the project's
                piece.map_or(Whose::Nobody, |p| Whose::Of(p.0))
            };
            tracks.insert(t.number, whose);
            let by_id = ids.entry(t.id.0).or_insert(whose);
            if *by_id != whose {
                *by_id = Whose::Every;
            }
        }
    }
    let mut pages_of: BTreeMap<[u8; 32], Vec<u32>> = BTreeMap::new();
    let mut pages_every = Vec::new();
    for (n, page) in found.pages.pages.iter().enumerate() {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        match ids.get(&page.track_id.get()).copied().unwrap_or(Whose::Every) {
            Whose::Of(o) => pages_of.entry(o).or_default().push(n),
            Whose::Every => pages_every.push(n),
            Whose::Nobody => {}
        }
    }
    let of_track = |number: u32| tracks.get(&number).copied().unwrap_or(Whose::Every);
    let mut by_owner: BTreeMap<[u8; 32], Vec<u32>> = BTreeMap::new();
    let mut every = Vec::new();
    let mut shared = Vec::new();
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
            BlockKind::Records | BlockKind::KeyedPuts => {
                // a block of state records has an entry per record: the block's entries go together
                let end = n + entries
                    .get(n..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|x| x.offset == e.offset && x.kind == e.kind)
                    .count();
                let (whose, is_shared) = match entries.get(n..end) {
                    Some(listed) if e.track_id == STATE_TRACK_ID && !found.lost.contains(&e.offset) => state_owners(listed, &of_track),
                    _ => block_owners(src, info, e, &found.lost, &of_track, &mut buf)?,
                };
                for m in n..end {
                    put(m, &whose);
                    if is_shared {
                        shared.push(u32::try_from(m).unwrap_or(u32::MAX));
                    }
                }
                n = end;
            }
            // definitions are taken from the lookup, a piece head or close from the piece: no reader reads it here
            _ => n += 1,
        }
    }
    Ok(Filed { found, by_owner, every, shared, pages_of, pages_every })
}

/// Whose the records of the block of entry `e` of piece `info` are: the owners of their tracks, or every reader
/// where the block doesn't read, is a lost block of definitions, or holds a record of a track no definition names.
/// With it, whether the block holds a definition, or a record of a track no run's reader takes (an entry).
fn block_owners<S: ByteSource + ?Sized>(
    src: &S,
    info: &PieceInfo,
    e: &IndexEntry,
    lost: &[u64],
    of_track: &impl Fn(u32) -> Whose,
    buf: &mut Vec<u8>,
) -> Result<(Vec<Whose>, bool), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let every = (vec![Whose::Every], true);
    if lost.contains(&e.offset) {
        return Ok(every);
    }
    buf.resize(e.len as usize, 0);
    src.read_at(info.start + e.offset, buf).map_err(source_err)?;
    let Ok(block) = Block::read(buf) else {
        return Ok(every);
    };
    let mut decoded = Vec::new();
    let Ok(block) = block.decode(&mut decoded) else {
        return Ok(every);
    };
    let mut whose = Vec::new();
    let mut shared = false;
    for r in block.records() {
        let Ok(r) = r else { return Ok(every) };
        match r.track {
            RecordTrack::Data(track) => {
                let w = of_track(track.get());
                shared |= w == Whose::Nobody;
                if !whose.contains(&w) {
                    whose.push(w);
                }
            }
            RecordTrack::Definitions => shared = true,
        }
    }
    Ok((whose, shared))
}

/// Whose the records of a block of state records are, by its index entries `listed`, one per record, as
/// [block_owners] tells them: a block of puts is never read to file it.
fn state_owners(listed: &[IndexEntry], of_track: &impl Fn(u32) -> Whose) -> (Vec<Whose>, bool) {
    let mut whose = Vec::new();
    let mut shared = false;
    for e in listed {
        let Some(s) = e.state() else {
            return (vec![Whose::Every], true);
        };
        match s.slot {
            Slot::State { track } | Slot::Keyed { track, .. } => {
                let w = of_track(track.get());
                shared |= w == Whose::Nobody;
                if !whose.contains(&w) {
                    whose.push(w);
                }
            }
            _ => shared = true,
        }
    }
    (whose, shared)
}

/// Project indexes by the piece file each was read of, the most recently used last.
type Kept = VecDeque<(PieceId, Arc<ProjectIndex>)>;

/// The indexes the process keeps.
// spirit-level: allow(static-interior-mutability) a project file's index is shared by every store and reader of it in the process, as its verdicts are
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

/// The index of the project file whose open piece file is `id`: kept when the process read the same bytes before,
/// whether a writer wrote them then or not, else read by `read` and kept in place of the file's older index, unless a
/// newer one is kept. A reader holds the index it took as long as it lives.
pub(crate) fn kept(id: &PieceId, read: impl FnOnce() -> Result<ProjectIndex, StoreError>) -> Result<Arc<ProjectIndex>, StoreError> {
    {
        let mut kept = KEPT.held("no panic holds the project indexes");
        if let Some(at) = kept.iter().position(|(k, _)| k.same_bytes(id))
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
    // an older index of a file serves no later reader, whoever looked at the file: the newest is kept alone
    let newer = kept.iter().any(|(k, _)| k.same_bytes(id) || (k.same_file(id) && k.newer_than(id)));
    if !newer {
        kept.retain(|(k, _)| !k.same_file(id));
        kept.push_back((id.clone(), Arc::clone(&index)));
    }
    while kept.len() > PROJECT_INDEXES_MAX {
        kept.pop_front();
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::PieceFiles;
    use crate::sources::PieceSources as _;

    /// The index of the project file at `path` as a store open to read takes it, and the file's look then.
    fn index_now(path: &std::path::Path) -> PieceId {
        let files = PieceFiles::pinned(path.to_path_buf(), crate::sources::default_open_files()).expect("pinned");
        let id = files.pinned_id(false).expect("the file's look");
        kept(&id, || ProjectIndex::read(&*files.open(0).expect("open"))).expect("the index");
        id
    }

    /// A reader that doesn't write the file it reads keeps one index of it as it grows: the newest.
    #[test]
    fn the_index_of_a_grown_file_takes_the_place_of_the_older() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let project = crate::ProjectFile::create(&path, crate::ProjectOptions::deterministic()).expect("created");
        project.flush().expect("flush");
        let first = index_now(&path);
        let record = eventfull_core::RunRecordOwned {
            producer: eventfull_core::ProducerOwned {
                id: "grow".into(),
                version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let mut w = crate::RunWriter::begin_in(&project, &record, crate::RunOptions::deterministic()).expect("run");
        w.close(crate::CloseAs::Closed).expect("closed");
        project.flush().expect("flush");
        let second = index_now(&path);
        assert!(!second.same_bytes(&first), "the file grew");
        let kept: Vec<PieceId> = KEPT.held("no panic holds the project indexes").iter().map(|(k, _)| k.clone()).collect();
        let of_file: Vec<&PieceId> = kept.iter().filter(|k| k.same_file(&second)).collect();
        assert_eq!(of_file.len(), 1, "one index of the file is kept");
        assert!(of_file.iter().all(|k| k.same_bytes(&second)), "the newest");
        index_now(&path);
        drop(project);
    }
}
