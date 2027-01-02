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

use std::path::PathBuf;
use std::sync::Arc;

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
}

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
        }
    }

    /// Its pieces are files in the folder `dir`.
    pub(crate) fn in_folder(mut self, dir: PathBuf) -> Self {
        self.folder = Some(dir);
        self
    }

    /// Whether its pieces are files.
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
    /// it on, or the piece being written would span more than their age.
    pub(crate) fn cut_due(&mut self, chain: &mut Chain, (first, last): (i64, i64)) -> bool {
        let bytes = self.told.piece_bytes();
        if bytes != self.piece_bytes {
            chain.set_piece_bytes(bytes);
            self.piece_bytes = bytes;
        }
        let Some(from) = self.first else { return false };
        self.covers_from(first) || last.saturating_sub(from) > self.told.piece_ticks()
    }

    /// Cut `chain` here. The close names the piece files let go of, which are deleted after it.
    pub(crate) fn cut(&mut self, chain: &mut Chain) -> Result<(), StoreError> {
        if self.folder.is_some() {
            for deleted in self.told.take_deleted() {
                chain.deleted(deleted);
            }
            self.name_let_go(chain)?;
        }
        chain.cut()?;
        self.first = None;
        let job = self.folder.clone().zip(chain.take_deletable());
        job.map_or(Ok(()), |(dir, pieces)| {
            self.project.deleter.delete(Job::new(dir, pieces, Arc::downgrade(&self.told)))
        })
    }

    /// Name the piece files let go of in the piece being written. One that the chain refuses to name waits for the next cut: it
    /// has as many holes as a close names.
    fn name_let_go(&self, chain: &mut Chain) -> Result<(), StoreError> {
        let mut refused = Vec::new();
        for seq in self.told.take_let_go() {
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
        match chain.remove(&self.told.take_let_go()) {
            Ok(None) | Err(StoreError::Write(WriteError::Input(InputError::Removed(_)))) => Ok(()),
            Ok(Some((left, error))) => {
                self.told.not_deleted(left.iter().copied(), &crate::error::with_causes(&error).into());
                self.project.deleter.delete(Job::of_closed(dir.clone(), left, Arc::downgrade(&self.told)))
            }
            Err(e) => Err(e),
        }
    }

    fn covers_from(&self, first: i64) -> bool {
        // `None` before any item: every tick is after it
        self.after.is_some_and(|after| first > after || after == i64::MIN)
    }

    /// Before the chunk of item `next`, which starts at `first`, cuts made: the rules cover from it on, when they changed
    /// and not once more since the last look.
    pub(crate) fn before_chunk(&mut self, next: u64, first: i64) -> Result<(), StoreError> {
        if self.covers_from(first) {
            self.seen = self.project.rule_from(self.key, next, self.seen)?;
            self.after = None;
        }
        Ok(())
    }

    /// The chunk of `items` was written into piece `seq`.
    pub(crate) fn wrote(&mut self, seq: u64, items: Items) -> Result<(), StoreError> {
        self.first = Some(self.first.map_or(items.starts.0, |f| f.min(items.starts.0)));
        self.project.own_wrote(self.key, seq, Some(items))
    }

    /// The track's writer closed its chain: no rule lets go of anything of it from now on.
    pub(crate) fn closed(&self) -> Result<(), StoreError> {
        self.project.own_chains().closed(self.key)
    }
}
