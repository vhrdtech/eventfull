//! What a track's writer keeps of a chain of its own whose pieces may go alone ([SeriesChain::Pieces](crate::SeriesChain::Pieces),
//! [EventsChain::Pieces](crate::EventsChain::Pieces), [BankChain::Pieces](crate::BankChain::Pieces)), CORE-277: when a piece
//! is cut for the track's keep rules, and from which item a rule set meanwhile covers.
//!
//! A rule covers no item recorded before it. The writer looks for a new rule at each push, before it takes the items: those
//! that are open then are sealed into the piece being written, and the rule covers from the first chunk after them, which
//! starts a piece. So no piece holds an item the rule covers beside one it does not.
//!
//! Pieces that are files are named in the chain before they are deleted ([crate::project::own_files]): the writer does it at its
//! next cut, whose close holds the names, and hands them to the thread that deletes.
//!
//! Where the track's rule wants only what is kept on the disk, the writer makes the pieces that a rule covers in memory
//! ([HeldPieces](crate::held_pieces::HeldPieces)), and the first one of the folder, which holds the definitions alone, is a file. Before
//! an item is in memory only, an entry says up to which number that may be so: a stop then leaves no hole that nothing tells of, and
//! no number is given twice.

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_time::Tick;
use ww_tape::{InputError, WriteError};

use crate::chain::Chain;
use crate::error::StoreError;
use crate::hidden::Hidden;
use crate::project::ProjectInner;
use crate::project::own_chains::{Items, OwnKey, OwnTold};
use crate::project::piece_deleter::Job;

pub(crate) struct PiecesWriter {
    key: OwnKey,
    project: Hidden<Arc<ProjectInner>>,
    told: Arc<OwnTold>,
    /// The folder its pieces are files in; None in memory
    folder: Option<PathBuf>,
    /// The changes of the rules looked at
    seen: u64,
    /// The rules changed: they cover from the first chunk on that starts after this tick
    after: Option<i64>,
    /// Bytes a piece is cut at, as the chain has them
    piece_bytes: u64,
    /// The first start in the piece being written; None before its first chunk
    first: Option<i64>,
    /// The piece being written is in memory
    is_in_memory: bool,
    /// The next piece is to be
    next_in_memory: bool,
    /// No item from this number on may be in memory, as an entry says; None for none at all
    before: Option<u64>,
    /// The newest start a chunk was written with, or is about to be
    newest: i64,
    /// The earliest start of the next chunk
    next_first: i64,
    /// Items in the piece being written, and in the one before it
    items: (u64, u64),
}

/// Items by which an entry says at least ahead how far the track may be in memory: it is not needed for every chunk then.
const AHEAD_ITEMS_MIN: u64 = 4096;
/// Pieces as the last one by which it says so.
const AHEAD_PIECES: u64 = 8;

impl PiecesWriter {
    pub(crate) fn new(project: Arc<ProjectInner>, key: OwnKey, told: Arc<OwnTold>, piece_bytes: u64) -> Self {
        Self {
            key,
            project: project.into(),
            told,
            folder: None,
            seen: 0,
            after: None,
            piece_bytes,
            first: None,
            is_in_memory: false,
            next_in_memory: false,
            before: None,
            newest: 0,
            next_first: 0,
            items: (0, 0),
        }
    }

    /// Its pieces are in the folder `dir`, files or on their way there.
    pub(crate) fn in_folder(mut self, dir: PathBuf) -> Self {
        self.folder = Some(dir);
        self
    }

    /// Whether its pieces are in a folder.
    pub(crate) fn is_in_files(&self) -> bool {
        self.folder.is_some()
    }

    /// It goes on in a piece whose first item starts at `first`.
    pub(crate) fn going_on(mut self, first: Option<i64>) -> Self {
        self.first = first;
        self
    }

    /// What its chain and who moves it share.
    pub(crate) fn told(&self) -> Arc<OwnTold> {
        Arc::clone(&self.told)
    }

    /// Whether the track's rules changed since the last look. The caller says next up to where its items were recorded before
    /// ([Self::cover_after]).
    pub(crate) fn rules_changed(&mut self) -> bool {
        let now = self.told.changes();
        std::mem::replace(&mut self.seen, now) != now
    }

    /// The rules cover from the first chunk on that starts after tick `last`, or from the next one for None: every item recorded
    /// so far starts at that tick at the latest.
    pub(crate) fn cover_after(&mut self, last: Option<i64>) {
        self.after = Some(last.unwrap_or(i64::MIN));
    }

    /// The next chunks hold items from before the change just seen: no rule covers from them on, whatever an earlier change
    /// waited for.
    pub(crate) fn cover_later(&mut self) {
        self.after = None;
    }

    /// Whether the next chunk, its items starting from `first` to `last`, starts a piece for the track's rules: they cover from
    /// it on, the piece being written would span more than their age, or it is not where the chunk is to be: in memory, or a file.
    pub(crate) fn cut_due(&mut self, chain: &mut Chain, (first, last): (i64, i64)) -> bool {
        let bytes = self.told.piece_bytes();
        if bytes != self.piece_bytes {
            chain.set_piece_bytes(bytes);
            self.piece_bytes = bytes;
        }
        self.newest = self.newest.max(last);
        self.next_first = first;
        self.next_in_memory = self.is_next_in_memory(self.covers_from(first));
        if self.next_in_memory != self.is_in_memory {
            return true;
        }
        let Some(from) = self.first else { return false };
        self.covers_from(first) || last.saturating_sub(from) > self.told.piece_ticks()
    }

    /// Whether the next piece is to be in memory, `starts_rule` when the rules cover from its first chunk on. As the one before it
    /// where the rules changed since the last look.
    fn is_next_in_memory(&self, starts_rule: bool) -> bool {
        if self.folder.is_none() || self.told.changes() != self.seen {
            return self.is_in_memory;
        }
        self.told.in_memory() && (starts_rule || self.after.is_none() && self.told.covers())
    }

    /// Cut `chain` here, its next item being `next`. The close names the piece files let go of, which are deleted after it.
    pub(crate) fn cut(&mut self, chain: &mut Chain, next: u64) -> Result<(), StoreError> {
        self.items = (0, self.items.0);
        if self.folder.is_some() {
            let in_memory = self.next_in_memory && self.told.in_memory();
            if in_memory && !self.is_in_memory {
                // the entry speaks of a folder whose file says whose it is
                chain.sync_bytes()?;
            }
            self.is_in_memory = in_memory && self.say_in_memory(next)?;
            chain.held_pieces().take_new(self.is_in_memory);
            for deleted in self.told.take_deleted() {
                chain.deleted(deleted);
            }
            self.name_let_go(chain)?;
        }
        chain.cut()?;
        self.first = None;
        let job = self.folder.clone().zip(chain.take_deletable());
        job.map_or(Ok(()), |(dir, pieces)| self.project.deleter.give(Job::new(dir, pieces, Arc::downgrade(&self.told))))
    }

    /// The pieces let go of that may be named and deleted now. The newest file stays while newer pieces are in memory: a stop
    /// would leave a folder that says nothing of its track.
    fn let_go_now(&self, chain: &Chain) -> Result<Vec<u64>, StoreError> {
        let mut seqs = self.told.take_let_go();
        let Some((dir, held)) = self.folder.as_ref().map(|dir| (dir, chain.held_pieces())) else {
            return Ok(seqs);
        };
        if seqs.is_empty() || held.seqs()?.is_empty() {
            return Ok(seqs);
        }
        let newest = crate::held_pieces::newest_file(dir)?;
        if let Some(at) = seqs.iter().position(|seq| Some(*seq) == newest) {
            self.told.let_go([seqs.swap_remove(at)]);
            seqs.sort_unstable();
        }
        Ok(seqs)
    }

    /// Name the piece files let go of in the piece being written. One that the chain refuses to name waits for the next cut: it
    /// has as many holes as a close names.
    fn name_let_go(&self, chain: &mut Chain) -> Result<(), StoreError> {
        let mut refused = Vec::new();
        for seq in self.let_go_now(chain)? {
            match chain.name_removed(&[seq]) {
                Err(StoreError::Write(WriteError::Input(InputError::Removed(_)))) => refused.push(seq),
                named => named?,
            }
        }
        self.told.let_go(refused);
        Ok(())
    }

    /// Before `chain` is closed: the piece files let go of are named in a close that is on the disk, then deleted. Those whose
    /// delete fails are tried again while the project is open; those the chain refuses wait for the next open to write.
    pub(crate) fn before_close(&self, chain: &mut Chain) -> Result<(), StoreError> {
        let Some(dir) = &self.folder else { return Ok(()) };
        for deleted in self.told.take_deleted() {
            chain.deleted(deleted);
        }
        match chain.remove(&self.let_go_now(chain)?) {
            Ok(None) | Err(StoreError::Write(WriteError::Input(InputError::Removed(_)))) => Ok(()),
            Ok(Some((left, error))) => {
                self.told.not_deleted(left.iter().copied(), &crate::error::with_causes(&error).into());
                self.project.deleter.give(Job::of_closed(dir.clone(), left, Arc::downgrade(&self.told)))
            }
            Err(e) => Err(e),
        }
    }

    fn covers_from(&self, first: i64) -> bool {
        // `None` before any item: every tick is after it
        self.after.is_some_and(|after| first > after || after == i64::MIN)
    }

    /// Have an entry say that the items before number `end` may be in memory only, unless one does. False where no rule holds them
    /// there.
    fn say_in_memory(&mut self, end: u64) -> Result<bool, StoreError> {
        if self.before.is_some_and(|before| end <= before) {
            return Ok(true);
        }
        let items = self.items.0.max(self.items.1);
        let before = end.saturating_add(items.saturating_mul(AHEAD_PIECES).max(AHEAD_ITEMS_MIN));
        let is_said = self.project.hold_in_memory(self.key, Some((before, Tick(self.next_first), Tick(self.newest))))?;
        if is_said {
            self.before = Some(before);
        }
        Ok(is_said)
    }

    /// Before the chunk of the items `next` up to `end`, which starts at `first`, cuts of `chain` made: the rules cover from it on,
    /// when they changed and not once more since the last look.
    pub(crate) fn before_chunk(&mut self, chain: &Chain, (next, end): (u64, u64), first: i64) -> Result<(), StoreError> {
        if self.is_in_memory {
            // one said before holds on whatever became of its rule
            self.say_in_memory(end)?;
        } else if self.before.is_some() && chain.held_pieces().seqs()?.is_empty() {
            self.project.hold_in_memory(self.key, None)?;
            self.before = None;
        }
        if self.covers_from(first) {
            self.seen = self.project.rule_from(self.key, next, self.seen)?;
            self.after = None;
        }
        Ok(())
    }

    /// The chunk of `items` was written into piece `seq`.
    pub(crate) fn wrote(&mut self, seq: u64, items: Items) -> Result<(), StoreError> {
        self.items.0 += items.end - items.first;
        self.first = Some(self.first.map_or(items.starts.0, |f| f.min(items.starts.0)));
        self.project.own_wrote(self.key, seq, Some(items))
    }

    /// The track's writer closed its chain: no rule lets go of anything of it from now on.
    pub(crate) fn closed(&self) -> Result<(), StoreError> {
        self.project.own_chains().closed(self.key)
    }
}
