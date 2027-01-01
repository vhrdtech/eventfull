//! A track counted a piece at a time: [Counter].

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_field::FieldError;
use eventfull_follow::InputError;
use eventfull_store::{ChainReader, Late, PieceSources, StoreError};
use exact_units::{Magnitude, Ratio64};
use ww_tape::TrackKindOwned;

use crate::cells::Cells;
use crate::detail::Detail;
use crate::fields::Fields;
use crate::samples::Samples;
use crate::spread::Spread;

/// Spreads one [Counter] holds at most: fields, or values of a sample.
pub const SPREADS_MAX: usize = 64;

/// The values of a sample or a cell that are counted: each channel's parts in turn, a complex number as its two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lanes {
    /// Every one, refused past [SPREADS_MAX].
    All,
    /// Those of these numbers, from 0.
    These(Range<usize>),
}

/// What of a track is counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// The numeric fields at these paths (`frame.id.Standard`) of an events track's items, a spread each; with none,
    /// the items' times alone.
    Fields(Vec<String>),
    /// The samples of a series, or the cells of a grid all together: a spread for each of these values of a sample.
    Numbers(Lanes),
}

/// Why a track is not counted, or no longer.
#[derive(Debug)]
pub enum Error {
    /// The track is not one that `What` names.
    Input(InputError),
    /// The field at this path is not read from the track's items.
    Field {
        /// The path asked for.
        path: String,
        /// Why it is not read.
        why: FieldError,
    },
    /// Nothing is to be counted: no value of a sample.
    Nothing,
    /// The sample holds `held` values, fewer than asked for.
    Lanes {
        /// Values of a sample.
        held: usize,
    },
    /// More than [SPREADS_MAX] spreads.
    TooMany {
        /// Spreads asked for.
        asked: usize,
    },
    /// The store refused a read.
    Store(StoreError),
    /// The counting thread did not start.
    Thread(std::io::Error),
    /// The counting thread broke off without a word.
    Broken,
}

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<InputError> for Error {
    fn from(e: InputError) -> Self {
        Self::Input(e)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Input(e) => write!(f, "input: {e}"),
            Self::Field { path, why } => write!(f, "field `{path}`: {why}"),
            Self::Nothing => f.write_str("no channel to count"),
            Self::Lanes { held } => write!(f, "a sample holds {held} values, fewer than asked for"),
            Self::TooMany { asked } => write!(f, "{asked} spreads asked for, {SPREADS_MAX} at most"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Thread(e) => write!(f, "the counting thread did not start: {e}"),
            Self::Broken => f.write_str("the counting thread broke off"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(e) => Some(e),
            Self::Field { why, .. } => Some(why),
            Self::Store(e) => Some(e),
            Self::Thread(e) => Some(e),
            Self::Nothing | Self::Lanes { .. } | Self::TooMany { .. } | Self::Broken => None,
        }
    }
}

/// How far a track is counted, in its items: events, samples, or time steps of a grid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Items passed, from the track's first.
    pub passed: u64,
    /// Items to pass: those the track held at the last look.
    pub held: u64,
}

impl Progress {
    /// Whether everything held is counted.
    pub fn is_whole(&self) -> bool {
        self.passed >= self.held
    }

    /// The part counted, from 0 to 1; 1 for a track without items.
    #[expect(clippy::cast_precision_loss, reason = "a share to show")]
    pub fn share(&self) -> f64 {
        if self.is_whole() {
            1.0
        } else {
            self.passed as f64 / self.held as f64
        }
    }
}

/// How a kind of track is read.
#[derive(Debug)]
enum Kind {
    Fields(Box<Fields>),
    Samples(Box<Samples>),
    Cells(Box<Cells>),
}

/// Counts what [What] names of one track, a piece of a bounded size at a time.
///
/// Give each call the same run's reader, read on in between for a run being written: what a call counted is not read
/// again. Items of an events track count once they are sealed or the run is closed, as late ones are still sorted in
/// before; a series' and a grid's open samples count at once.
#[derive(Debug)]
pub struct Counter {
    kind: Kind,
    spreads: Vec<Spread>,
    progress: Progress,
    dropped: u64,
    /// The run's own items passed
    own: u64,
    /// Late items counted
    late: u64,
}

/// What a piece's read works on: the items passed, and the spreads.
pub(crate) struct Tally<'a> {
    pub spreads: &'a mut [Spread],
    /// The next item to count
    pub at: &'a mut u64,
    /// Items a run kept in memory dropped before they were counted
    pub dropped: &'a mut u64,
}

impl Tally<'_> {
    /// Pass the items before `first`, dropped from the run.
    pub fn skip_dropped(&mut self, first: u64) {
        *self.dropped += first.saturating_sub(*self.at);
        *self.at = first.max(*self.at);
    }

    /// Pass what a keep rule let go of at the next item: `holes` are in order. Where the next of them starts, at most `held`.
    pub fn skip_holes(&mut self, holes: &[Range<u64>], held: u64) -> u64 {
        for hole in holes.iter().filter(|h| h.start < held) {
            if *self.at < hole.start {
                return hole.start;
            }
            self.skip_dropped(hole.end.min(held));
        }
        held
    }

    /// Count `times` values of each spread as not read.
    pub fn unread(&mut self, times: u64) {
        for s in &mut *self.spreads {
            s.add_unread(times);
        }
    }

    /// Pass the next `items` items, one value of each spread, as not read.
    pub fn pass_unread(&mut self, items: u64) {
        self.unread(items);
        *self.at += items;
    }
}

/// The lanes counted of `held` values a sample holds.
pub(crate) fn lanes_of(lanes: Lanes, held: usize) -> Result<Range<usize>, Error> {
    let lanes = match lanes {
        Lanes::All => 0..held,
        Lanes::These(these) => these,
    };
    match lanes.len() {
        0 => Err(Error::Nothing),
        _ if lanes.end > held => Err(Error::Lanes { held }),
        asked if asked > SPREADS_MAX => Err(Error::TooMany { asked }),
        _ => Ok(lanes),
    }
}

impl Counter {
    /// A counter of `what` of track `track` that `reader` holds, nothing counted yet; no value is read.
    ///
    /// `resolve` finds the snapshots an item type's bundle refers to, as [Field::new](eventfull_field::Field::new)
    /// takes it; [ww_self::signature::no_resolve] where none is known.
    pub fn new<P: PieceSources>(
        reader: &ChainReader<P>,
        track: TrackId,
        what: What,
        resolve: ww_self::signature::Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let def = reader.described().track_by_id(track).ok_or(InputError::NoTrack)?;
        let (kind, spreads) = match (what, &def.kind) {
            (What::Fields(paths), _) => {
                let count = paths.len();
                (Kind::Fields(Box::new(Fields::new(reader, track, paths, resolve)?)), count)
            }
            (What::Numbers(_), TrackKindOwned::Series(s)) if s.media.is_some() => return Err(InputError::Media.into()),
            (What::Numbers(lanes), TrackKindOwned::Series(s)) if s.axes.is_empty() => {
                let samples = Samples::new(def, lanes)?;
                let count = samples.lanes().len();
                (Kind::Samples(Box::new(samples)), count)
            }
            (What::Numbers(lanes), TrackKindOwned::Series(_)) => {
                let cells = Cells::new(def, lanes)?;
                let count = cells.lanes().len();
                (Kind::Cells(Box::new(cells)), count)
            }
            (What::Numbers(_), _) => return Err(InputError::NotSeries.into()),
        };
        Ok(Self {
            kind,
            spreads: vec![Spread::default(); spreads],
            progress: Progress::default(),
            dropped: 0,
            own: 0,
            late: 0,
        })
    }

    /// Count the next piece of what `reader` holds; how far the count is after it. `open` says whether the run is
    /// still written, so an events track's open items are left for later.
    ///
    /// # Errors
    ///
    /// The store's. Damage is none: what it holds is counted as [Spread::unread].
    pub fn read_piece<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, open: Open) -> Result<Progress, Error> {
        let mut tally = Tally {
            spreads: &mut self.spreads,
            at: &mut self.own,
            dropped: &mut self.dropped,
        };
        let held = match &mut self.kind {
            Kind::Fields(f) => f.read_piece(reader, open, &mut tally)?,
            Kind::Samples(s) => s.read_piece(reader, &mut tally)?,
            Kind::Cells(c) => c.read_piece(reader, &mut tally)?,
        };
        self.progress = Progress { passed: self.own + self.late, held: held + self.late };
        Ok(self.progress)
    }

    /// Count the next piece of the late items of run `run`, those its backfill runs hold; whether that is all there is
    /// now. Call it once [Self::read_piece] is through, with `late` as [Store::late](eventfull_store::Store::late) gives
    /// it, read whole.
    ///
    /// Late items that do not read, or are too many to sort, are counted as [Spread::unread]. Once the run is closed the
    /// quiet between its items is that between all of them. A series and a grid have no late items.
    ///
    /// # Errors
    ///
    /// The store's.
    pub fn read_late<P: PieceSources + Sync>(
        &mut self,
        (reader, run): (&ChainReader<P>, RunId),
        late: Option<&Arc<Late>>,
        open: Open,
    ) -> Result<bool, Error> {
        let Kind::Fields(fields) = &mut self.kind else {
            return Ok(true);
        };
        let mut tally = Tally {
            spreads: &mut self.spreads,
            at: &mut self.own,
            dropped: &mut self.dropped,
        };
        let piece = fields.read_late((reader, run), late, open, &mut tally)?;
        self.late += piece.counted;
        self.progress.passed += piece.counted;
        self.progress.held = self.progress.passed + piece.left;
        Ok(piece.is_whole)
    }

    /// Whether it counts an events track, which alone has late items.
    pub(crate) fn is_of_items(&self) -> bool {
        matches!(self.kind, Kind::Fields(_))
    }

    /// What is counted so far beside the spreads.
    pub fn detail(&self) -> Detail {
        match &self.kind {
            Kind::Fields(f) => Detail::Items(Box::new(f.detail().clone())),
            Kind::Samples(s) => Detail::Samples(s.detail().clone()),
            Kind::Cells(c) => Detail::Cells(c.detail().clone()),
        }
    }

    /// What is counted so far: a spread for each field in the order asked for, or each value of a sample.
    pub fn spreads(&self) -> &[Spread] {
        &self.spreads
    }

    /// How far the count was after the last piece.
    pub fn progress(&self) -> Progress {
        self.progress
    }

    /// Items a run kept in memory dropped before they were counted.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// What 1 of the counted numbers is worth in the unit of the track's items; 1 for fields.
    pub fn worth(&self) -> Magnitude {
        match &self.kind {
            Kind::Fields(_) => Magnitude::ONE,
            Kind::Samples(s) => s.worth(),
            Kind::Cells(c) => c.worth(),
        }
    }
}

/// Whether a run is still written, for the items of its events tracks not yet sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    /// Its writer is at work: open items are left until they are sealed.
    Leave,
    /// It is closed, or its writer is gone: they count too.
    Count,
}

/// Whole ticks from one item of `period` ticks to the next, rounded up.
pub(crate) fn ticks_of(period: Ratio64) -> u64 {
    let (ticks, items) = period.parts();
    ticks.div_ceil(items.max(1))
}

/// What a number at scale `scale` is worth at `worth`.
pub(crate) fn factor(scale: Magnitude, worth: Magnitude) -> f64 {
    if scale == worth { 1.0 } else { scale.to_f64() / worth.to_f64() }
}
