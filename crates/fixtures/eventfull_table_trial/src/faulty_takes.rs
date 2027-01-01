//! Works of authors who write a recording wrong.

use core::iter;

use eventfull_reader_module::api::{
    FileHeadOwned, FoundOwned, FoundTrackOwned, ReaderInfoOwned, RequestOwned, RestOwned, Sure, WantedRecordingOwned,
};
use eventfull_reader_module::signal::{GapCause, Levels};
use eventfull_reader_module::tables::{CellsOwned, ValuesOwned};
use eventfull_reader_module::{Desk, EventItems, Module, Reader, Recording, Result as ReadResult, Work, failed, items};
use eventfull_takes_trial::{BITS, NOTES, Note, SOUND, bank, recording, table};
use eventfull_time::Tick;
use exact_units::Nanos;
use shrink_wrap::prelude::*;
use ww_tape::bank::{SignalDefOwned, SignalLevels};
use ww_tape::{StatePolicy, TrackKindOwned, TrackNum, TrackRepeat};

const PERIOD: Nanos<u64> = Nanos::new(1000);

/// Another type, for an author who mixes them up.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub(crate) struct Mark {
    /// A number.
    pub value: u8,
}

items!(Mark);

/// The samples that the recordings of [faulty_takes] state.
const STATED: u64 = 4;

/// What a work does wrong with its first recording of two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeFault {
    /// It ends without having finished it.
    Forgets,
    /// It opens the second one without having finished it.
    ForgetsBetween,
    /// It gives rows while it is not finished.
    ForgetsForRows,
    /// It gives rows after it.
    RowsAfter,
    /// It opens the second one first.
    OtherOrder,
    /// It opens one that nobody wants.
    Unwanted,
    /// It ends without the second one.
    Skips,
    /// It writes samples of another type.
    OtherNumbers,
    /// It writes half a sample.
    HalfASample,
    /// It writes items for samples.
    ItemsForSamples,
    /// It writes samples for items.
    SamplesForItems,
    /// It writes items of another type.
    OtherItems,
    /// It writes columns that are not of one length.
    UnevenColumns,
    /// It writes an item with an end to a track of instants.
    ItemWithEnd,
    /// It writes for a track that the recording does not have.
    NoTrack,
    /// It writes more than the file states.
    TooMany,
    /// It writes fewer than the file states and does not say why.
    TooFew,
    /// It writes an item before the last one.
    BackInTime,
    /// It starts samples before the last one.
    SamplesBackInTime,
    /// It says a time for samples of a track that has none.
    StartsItems,
    /// It loses more than any track can hold.
    LosesTooMany,
    /// It found a track of a kind that no recording has.
    StateTrack,
    /// It rests for ever.
    Idle,
    /// It changes a signal that the bank does not have.
    NoSignal,
    /// It gives a level of more wires than the signal has.
    WideLevel,
    /// It gives a level that no wire of the signal takes.
    OtherLevel,
    /// It changes a signal at the last tick there is.
    LastTick,
    /// It changes a signal before its last change.
    SignalBackInTime,
    /// It loses a signal before the bank advanced to.
    BeforeAdvance,
    /// It changes signals for ever and never says that they are complete.
    NeverAdvances,
    /// It writes samples for a bank.
    SamplesForBank,
    /// It writes items for a bank.
    ItemsForBank,
    /// It changes a signal of a track of items.
    ChangesItems,
    /// It advances a track of samples.
    AdvancesSamples,
}

/// A module whose one reader does what `fault` says.
pub fn faulty_takes(fault: TakeFault) -> Module {
    Module::new("tech.vhrd.faulty-takes", "Faulty takes", "1.0.0", "MIT").reader(fault)
}

impl Reader for TakeFault {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "faulty".to_owned(),
            label: format!("{self:?}"),
            about: "Breaks the contract.".to_owned(),
            extensions: vec![],
            signatures: vec![],
            settings: vec![],
        }
    }

    fn recognise(&self, _file: &FileHeadOwned) -> Option<(Sure, String)> {
        None
    }

    fn read(&self, _request: RequestOwned, mut desk: Desk) -> Work<ReadResult<RestOwned>> {
        let fault = *self;
        Box::pin(async move {
            let mut recordings = vec![recording(1, 2, PERIOD, STATED)?, recording(2, 2, PERIOD, STATED)?];
            if fault == Self::StateTrack
                && let Some(FoundTrackOwned { def, .. }) = recordings.first_mut().and_then(|first| first.tracks.last_mut())
            {
                def.repeat = TrackRepeat::State(StatePolicy::DEFAULT);
            }
            for recording in &mut recordings {
                recording.tracks.push(wide_bank());
            }
            let found = FoundOwned { parts: vec![table(1)], recordings, ..FoundOwned::default() };
            let wanted = desk.choose(found).await;
            row(&mut desk).await;
            let [first, second] = wanted.recordings.as_slice() else {
                return Err(failed("The trial wants both recordings."));
            };
            fault.first(&mut desk, first, second).await?;
            if !matches!(fault, Self::Skips | Self::Forgets) {
                let mut out = desk.open(second).await?;
                whole(&mut out).await?;
                out.finish().await?;
            }
            Ok(RestOwned::default())
        })
    }
}

impl TakeFault {
    /// All of them.
    pub const ALL: [Self; 34] = [
        Self::Forgets,
        Self::ForgetsBetween,
        Self::ForgetsForRows,
        Self::RowsAfter,
        Self::OtherOrder,
        Self::Unwanted,
        Self::Skips,
        Self::OtherNumbers,
        Self::HalfASample,
        Self::ItemsForSamples,
        Self::SamplesForItems,
        Self::OtherItems,
        Self::UnevenColumns,
        Self::ItemWithEnd,
        Self::NoTrack,
        Self::TooMany,
        Self::TooFew,
        Self::BackInTime,
        Self::SamplesBackInTime,
        Self::StartsItems,
        Self::LosesTooMany,
        Self::StateTrack,
        Self::Idle,
        Self::NoSignal,
        Self::WideLevel,
        Self::OtherLevel,
        Self::LastTick,
        Self::SignalBackInTime,
        Self::BeforeAdvance,
        Self::NeverAdvances,
        Self::SamplesForBank,
        Self::ItemsForBank,
        Self::ChangesItems,
        Self::AdvancesSamples,
    ];

    /// What it does up to the second recording.
    async fn first(self, desk: &mut Desk, first: &WantedRecordingOwned, second: &WantedRecordingOwned) -> ReadResult<()> {
        match self {
            Self::OtherOrder => return desk.open(second).await.map(drop),
            Self::Unwanted => {
                let unwanted = WantedRecordingOwned { recording: 7, tracks: vec![SOUND] };
                return desk.open(&unwanted).await.map(drop);
            }
            _ => {}
        }
        let mut out = desk.open(first).await?;
        if self == Self::TooFew {
            out.samples(SOUND, &[1_i16; 2]).await?;
        } else {
            whole(&mut out).await?;
        }
        match self {
            Self::Forgets | Self::ForgetsBetween => return Ok(()),
            Self::ForgetsForRows => {
                row(desk).await;
                return Ok(());
            }
            Self::Idle => loop {
                out.rest(None).await;
            },
            _ => self.wrong(&mut out).await?,
        }
        out.finish().await?;
        if self == Self::RowsAfter {
            row(desk).await;
        }
        Ok(())
    }

    /// Writes what does not fit the samples, else what does not fit the items.
    async fn wrong(self, out: &mut Recording<'_>) -> ReadResult<()> {
        match self {
            Self::OtherNumbers => out.samples(SOUND, &[1.0_f32; 2]).await,
            Self::HalfASample => out.samples(SOUND, &[1_i16; 3]).await,
            Self::ItemsForSamples => out.items(SOUND, &[(Tick(9), Note { value: 1 })]).await,
            Self::NoTrack => out.samples(TrackNum::new(9), &[1_i16; 2]).await,
            Self::TooMany => out.samples(SOUND, &[1_i16; 2]).await,
            Self::SamplesBackInTime => {
                out.start_samples(SOUND, Tick(0)).await?;
                out.samples(SOUND, &[1_i16; 2]).await
            }
            _ => self.wrong_items(out).await,
        }
    }

    async fn wrong_items(self, out: &mut Recording<'_>) -> ReadResult<()> {
        match self {
            Self::SamplesForItems => out.samples(NOTES, &[1_i16; 2]).await,
            Self::OtherItems => out.items(NOTES, &[(Tick(9), Mark { value: 1 })]).await,
            Self::UnevenColumns => out.item_columns(NOTES, columns(vec![9, 9], vec![9])).await,
            Self::ItemWithEnd => out.item_columns(NOTES, columns(vec![9], vec![12])).await,
            Self::BackInTime => out.items(NOTES, &[(Tick(3), Note { value: 1 })]).await,
            Self::StartsItems => out.start_samples(NOTES, Tick(9)).await,
            Self::LosesTooMany => out.gap(NOTES, u64::MAX).await,
            _ => self.wrong_signals(out).await,
        }
    }

    async fn wrong_signals(self, out: &mut Recording<'_>) -> ReadResult<()> {
        match self {
            Self::NoSignal => out.change(BITS, 9, Tick(0), Levels::of_bits(&[1])).await,
            Self::WideLevel => out.change(BITS, 0, Tick(0), Levels::of_bits(&[2])).await,
            Self::OtherLevel => {
                let floating = Levels { other: Some(&[1]), ..Levels::of_bits(&[0]) };
                out.change(BITS, 0, Tick(0), floating).await
            }
            Self::LastTick => out.change(BITS, 0, Tick(i64::MAX), Levels::of_bits(&[1])).await,
            Self::SamplesForBank => out.samples(BITS, &[1_i16; 2]).await,
            Self::ItemsForBank => out.items(BITS, &[(Tick(9), Note { value: 1 })]).await,
            Self::ChangesItems => out.change(NOTES, 0, Tick(9), Levels::of_bits(&[1])).await,
            Self::AdvancesSamples => out.advance(SOUND, Tick(9)).await,
            _ => self.wrong_order(out).await,
        }
    }

    /// Writes changes that are right alone, and wrong after each other.
    async fn wrong_order(self, out: &mut Recording<'_>) -> ReadResult<()> {
        match self {
            Self::SignalBackInTime => {
                out.change(BITS, 0, Tick(9), Levels::of_bits(&[1])).await?;
                // the order of other signals is free
                out.change(BITS, 1, Tick(3), Levels::of_bits(&[1])).await?;
                out.change(BITS, 0, Tick(3), Levels::of_bits(&[0])).await
            }
            Self::BeforeAdvance => {
                out.change(BITS, 0, Tick(1), Levels::of_bits(&[1])).await?;
                out.advance(BITS, Tick(20)).await?;
                out.lose(BITS, 0, Tick(19), GapCause::Lost).await
            }
            Self::NeverAdvances => {
                for (at, word) in (0..).zip(iter::repeat([0, 1]).flatten()) {
                    out.change(BITS, WIDE, Tick(at), Levels::of_bits(&[word; WIDE_WORDS])).await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// The signal that [wide_bank] adds: a change of it takes 8 KiB.
pub const WIDE: u32 = 4;
/// The words of a level of it.
pub const WIDE_WORDS: usize = 1024;

/// The bank of a take with a very wide signal more.
pub fn wide_bank() -> FoundTrackOwned {
    let mut found = bank();
    if let TrackKindOwned::Levels(signals) = &mut found.def.kind {
        signals.signals.push(SignalDefOwned {
            // no signal may have more
            width: UNib32(65_535),
            levels: SignalLevels::Two,
            type_name: String::new(),
            value_names: UNib32(0),
        });
    }
    found
}

/// Items of four bytes each.
fn columns(starts: Vec<i64>, ends: Vec<i64>) -> EventItems {
    EventItems {
        flags: vec![0; starts.len()],
        lengths: vec![4; starts.len()],
        payload: vec![0; starts.len() * 4],
        relations: vec![],
        starts,
        ends,
    }
}

/// The row of the table.
async fn row(desk: &mut Desk) {
    desk.give(0, vec![CellsOwned { missing: vec![], values: ValuesOwned::U16(vec![1]) }]).await;
}

/// Writes all that a recording states, and a note.
async fn whole(out: &mut Recording<'_>) -> ReadResult<()> {
    out.samples(SOUND, &[1_i16; 2 * STATED as usize]).await?;
    out.items(NOTES, &[(Tick(5), Note { value: 1 })]).await
}
