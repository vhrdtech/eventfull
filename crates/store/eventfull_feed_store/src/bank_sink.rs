//! What a feed brings of a bank of digital signals, into a run of a store.

use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_feed::{BankLevels, LevelsBatch, cause_of_gap, planes_of, tape_cause_of};
use eventfull_feed_api::{Gap, GapCause as FeedCause};
use eventfull_signal::GapCause;
use eventfull_store::{BankOptions, BankWriter, Instants, StoreError, StoreWriter};
use eventfull_time::Tick;
use ww_tape::levels::{BankShape, LevelBuf};
use ww_tape::{ItemNum, TrackDefOwned};

use crate::sink::{ItemRefused, SinkError, refused};

/// A bank of a sink: it goes on by its time, and the run has no list of its numbers.
pub(crate) struct SinkBank {
    writer: BankWriter,
    id: TrackId,
    label: String,
    /// The levels in force in the run where it is known up to
    now: BankLevels,
    /// The number of the next change in the feed
    next_item: ItemNum,
    /// Whether anything of it came
    is_begun: bool,
    /// Why nothing is known since the last batch; None while its levels hold
    gap: Option<FeedCause>,
    ended: bool,
}

impl SinkBank {
    /// The bank of `own` in the run of `writer`, its first change number `first` in the feed.
    pub fn add(writer: &mut StoreWriter, own: &TrackDefOwned, shape: Arc<BankShape>, first: ItemNum) -> Result<Self, StoreError> {
        // what was told of one instant is kept as it was told
        let options = BankOptions { instants: Instants::Every, ..BankOptions::default() };
        // the first batch says the tick it begins at
        let bank = writer.add_bank_track(own, Tick(0), options)?;
        Ok(Self {
            id: bank.id(),
            writer: bank,
            label: own.label.clone(),
            now: BankLevels::unknown(shape),
            next_item: first,
            is_begun: false,
            gap: None,
            ended: false,
        })
    }

    pub fn id(&self) -> TrackId {
        self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_ended(&self) -> bool {
        self.ended
    }

    /// Begins at change `first_item` where nothing came yet; the number it goes on at.
    pub fn begin(&mut self, first_item: ItemNum) -> ItemNum {
        if !self.is_begun {
            self.next_item = first_item;
        }
        self.next_item
    }

    /// Whether `batch` begins a stretch of its own in the run.
    pub fn breaks(&self, batch: &LevelsBatch) -> bool {
        !self.is_begun || self.gap.is_some() || batch.from > self.writer.known_to()
    }

    /// Writes `batch`, which is refused whole where it does not follow what came.
    pub fn push(&mut self, batch: &LevelsBatch) -> Result<(), SinkError> {
        let refused = |why| refused(batch.track, batch.first_item, why);
        let count = u64::try_from(batch.len()).unwrap_or(u64::MAX);
        let next_item = batch.first_item.checked_add(count).filter(|_| batch.first_item == self.next_item);
        let next_item = next_item.ok_or(refused(ItemRefused::Number))?;
        let known_to = self.writer.known_to();
        let leaves_hole = self.gap.is_none() && batch.from > known_to;
        if batch.from > batch.to || (self.is_begun && (batch.from < known_to || leaves_hole)) {
            return Err(refused(ItemRefused::Order));
        }
        let cause = self.gap.map_or(GapCause::NotRecorded, cause_of_gap);
        if !self.is_begun || batch.from > known_to {
            self.writer.restart(batch.from, tape_cause_of(cause))?;
            self.now = BankLevels::unknown(Arc::clone(self.now.shape()));
        }
        self.is_begun = true;
        self.gap = None;
        self.state(batch, cause)?;
        for run in &batch.runs {
            let changes = run.changes.changes();
            if !changes.is_empty() {
                self.writer.push(run.signal, changes.ticks, eventfull_feed::planes_of_changes(changes))?;
            }
            if let Some((at, cause)) = run.gap {
                self.writer.gap(run.signal, at, tape_cause_of(cause))?;
            }
        }
        self.writer.advance(batch.to)?;
        self.now = batch.levels_at_end();
        self.next_item = next_item;
        Ok(())
    }

    /// Writes the levels that `batch` starts with where the run has others.
    fn state(&mut self, batch: &LevelsBatch, cause: GapCause) -> Result<(), StoreError> {
        let (mut held, mut given) = (LevelBuf::default(), LevelBuf::default());
        let signals = u32::try_from(self.now.shape().signals().len()).unwrap_or(u32::MAX);
        for signal in 0..signals {
            let (held, given) = (self.now.level(signal, &mut held), batch.start.level(signal, &mut given));
            if held == given {
                continue;
            }
            if held.is_some() {
                // it changed where nobody saw it
                self.writer.gap(signal, batch.from, tape_cause_of(cause))?;
            }
            if let Some(level) = given {
                self.writer.push(signal, &[batch.from.0], planes_of(level))?;
            }
        }
        Ok(())
    }

    /// Nothing is known from here on until the next batch.
    pub fn gap(&mut self, gap: &Gap) -> Result<(), SinkError> {
        if gap.items != 0 || gap.first_item != self.next_item {
            return Err(refused(gap.track, gap.first_item, ItemRefused::Number));
        }
        // the first is why it broke off
        self.gap.get_or_insert(gap.cause);
        Ok(())
    }

    /// Its levels hold up to `until`. Behind a gap that says nothing that the run can keep.
    pub fn mark(&mut self, until: Tick) -> Result<(), StoreError> {
        if self.gap.is_some() || !self.is_begun {
            return Ok(());
        }
        self.writer.advance(until)
    }

    /// Writes what is open; nothing follows.
    pub fn end(&mut self) -> Result<(), StoreError> {
        self.ended = true;
        self.writer.seal()
    }
}
