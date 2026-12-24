//! Tracks of a store's runs as the source of a feed.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_feed::{Begin, Cut, CutError, CutLimits, Cutter, EventItems, FormError, SampleValues, Source, Supply, TrackForm, TrackShape};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, REASON_MAX};
use eventfull_store::{CursorHeld, CursorItems, OpenItems, OpenSeries, Pressure, RunCursor, RunEnd, Store, StoreError};
use ww_tape::samples::Scalar;
use ww_tape::{DescribeError, ItemNum, TrackNum};

use crate::define::Definer;

/// A track of a run to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreTrack {
    /// Its number in the feed.
    pub number: TrackNum,
    /// The run.
    pub run: RunId,
    /// The track of the run.
    pub id: TrackId,
    /// Its first item in the feed.
    pub first_item: ItemNum,
}

/// Sends tracks of a store's runs, written now or closed.
///
/// How far behind the other side may be is the [Pressure]'s to say. A [Gap] names each item that does not go: one the
/// policy left out, or one the store no longer has.
pub struct StoreSource {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    pressure: Pressure,
    runs: Vec<Run>,
    /// The run to look at first, so that none waits for another
    turn: usize,
    cutter: Cutter,
    ready: VecDeque<Supply>,
    delay_max: Duration,
    /// Since when an open item waits
    waits_since: Option<Duration>,
}

/// The tracks of one run.
struct Run {
    cursor: RunCursor,
    forms: BTreeMap<TrackId, TrackForm>,
}

/// Why a store cannot supply a feed.
#[derive(Debug)]
pub enum SourceError {
    /// The store does not read.
    Store(StoreError),
    /// The run does not define the track.
    NoTrack(StoreTrack),
    /// The other side asks for an item past those there are.
    Ahead {
        /// The track.
        track: StoreTrack,
        /// The item it asked for.
        asked: ItemNum,
    },
    /// A feed does not carry the track.
    Form(FormError),
    /// A map of the track's clock has no form in a feed.
    Map(StoreTrack),
    /// A definition does not encode.
    Record(shrink_wrap::Error),
    /// The definitions do not go together.
    Definition(Box<DescribeError>),
    /// Items do not go into blocks.
    Cut(CutError),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store does not read"),
            Self::NoTrack(t) => write!(f, "track {}: its run does not define it", t.number.get()),
            Self::Ahead { track, asked } => write!(f, "track {}: item {} is not there yet", track.number.get(), asked.get()),
            Self::Form(_) => f.write_str("a feed does not carry the track"),
            Self::Map(t) => write!(f, "track {}: a map of its clock has no form in a feed", t.number.get()),
            Self::Record(_) => f.write_str("a definition does not encode"),
            Self::Definition(_) => f.write_str("the definitions do not go together"),
            Self::Cut(_) => f.write_str("items do not go into blocks"),
        }
    }
}

impl Error for SourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Definition(e) => Some(e),
            Self::Cut(e) => Some(e),
            Self::NoTrack(_) | Self::Ahead { .. } | Self::Map(_) => None,
        }
    }
}

impl StoreSource {
    /// A source of `tracks` of `store`, each number once, that goes on under `pressure` when the other side is slow.
    pub fn new(store: Arc<Store>, tracks: Vec<StoreTrack>, pressure: Pressure) -> Self {
        Self {
            store,
            tracks,
            pressure,
            runs: Vec::new(),
            turn: 0,
            cutter: Cutter::new(CutLimits::of(&eventfull_feed_api::Limits::DEFAULT)),
            ready: VecDeque::new(),
            delay_max: Duration::ZERO,
            waits_since: None,
        }
    }

    /// The next items of any run; None once every run has ended.
    fn poll_runs(&mut self, cx: &mut Context<'_>, open: OpenItems) -> Poll<Result<Option<(usize, CursorItems)>, SourceError>> {
        let count = self.runs.len();
        let mut ended = 0;
        for i in 0..count {
            let at = (self.turn + i) % count;
            let run = self.runs.get_mut(at).expect("a run below the count");
            match run.cursor.poll_next(cx, open) {
                Poll::Ready(Ok(Some(items))) => {
                    self.turn = (at + 1) % count;
                    return Poll::Ready(Ok(Some((at, items))));
                }
                Poll::Ready(Ok(None)) => ended += 1,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(SourceError::Store(e))),
                Poll::Pending => {}
            }
        }
        if ended == count { Poll::Ready(Ok(None)) } else { Poll::Pending }
    }

    /// Makes `items` of run `at` ready to send.
    fn supply(&mut self, at: usize, items: CursorItems) -> Result<(), SourceError> {
        let run = self.runs.get(at).expect("a run that gave items");
        let form = run.forms.get(&items.track).expect("a form for each track of the cursor");
        let first_item = ItemNum::new(items.items.start);
        let gap = |cause| {
            let count = items.items.end - items.items.start;
            Supply::Gap(Gap { track: form.number, first_item, items: count, cause })
        };
        let blocks = match items.what {
            CursorHeld::Chunk(bytes) => match self.cutter.chunk(form, first_item, &bytes) {
                Err(CutError::Chunk(_)) => {
                    self.ready.push_back(gap(GapCause::Damaged));
                    return Ok(());
                }
                cut => cut,
            },
            CursorHeld::Events(open) => {
                let open = EventItems {
                    starts: open.starts,
                    ends: open.ends,
                    flags: open.flags,
                    payload: open.payload,
                    lengths: open.lengths,
                    relations: open.relations,
                };
                self.cutter.events(form, first_item, &open)
            }
            CursorHeld::Samples(open) => {
                let values = samples(&open, form, items.items)?;
                self.cutter.values(form, (first_item, open.grid()), &values, 0)
            }
            CursorHeld::Skipped => {
                self.ready.push_back(gap(GapCause::FellBehind));
                return Ok(());
            }
            CursorHeld::Dropped => {
                self.ready.push_back(gap(GapCause::MemoryLimit));
                return Ok(());
            }
            CursorHeld::Missing => {
                self.ready.push_back(gap(GapCause::Damaged));
                return Ok(());
            }
            CursorHeld::End => {
                let how = how(run.cursor.end());
                self.ready.push_back(Supply::End(EndOwned { track: form.number, items: first_item, how }));
                return Ok(());
            }
        };
        let blocks: Cut = blocks.map_err(SourceError::Cut)?;
        self.ready.extend(blocks.into_iter().map(Supply::Block));
        Ok(())
    }
}

impl Source for StoreSource {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.runs.clear();
        self.ready.clear();
        self.turn = 0;
        self.waits_since = None;
        self.delay_max = begin.delay_max;
        self.cutter = Cutter::new(CutLimits::of(&begin.limits));
        let mut definer = Definer::default();
        let mut runs: BTreeMap<RunId, Vec<StoreTrack>> = BTreeMap::new();
        for track in &self.tracks {
            runs.entry(track.run).or_default().push(*track);
        }
        for (run, tracks) in runs {
            let described = self.store.described(run).map_err(SourceError::Store)?;
            let mut forms = BTreeMap::new();
            let mut from = Vec::new();
            for track in &tracks {
                let defined = definer.track(track, &described)?;
                self.ready.extend(defined.records.into_iter().map(Supply::Define));
                forms.insert(track.id, TrackForm::read(&defined.track).map_err(SourceError::Form)?);
                let next = begin.go_on.iter().find(|n| n.track == track.number);
                from.push((track.id, next.map_or(track.first_item, |n| n.item).get()));
            }
            let cursor = RunCursor::new(Arc::clone(&self.store), run, &from, self.pressure).map_err(SourceError::Store)?;
            for (track, (id, next)) in tracks.iter().zip(&from) {
                let there = cursor.final_items(*id).map_err(SourceError::Store)?;
                if there.is_none_or(|n| *next > n) {
                    return Err(SourceError::Ahead { track: *track, asked: ItemNum::new(*next) });
                }
            }
            self.runs.push(Run { cursor, forms });
        }
        Ok(())
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        loop {
            if let Some(supply) = self.ready.pop_front() {
                return Poll::Ready(Ok(Some(supply)));
            }
            let due = self.wake_at().is_some_and(|at| at <= now);
            match self.poll_runs(cx, if due { OpenItems::Take } else { OpenItems::Leave }) {
                Poll::Ready(Ok(Some((at, items)))) => self.supply(at, items)?,
                Poll::Ready(Ok(None)) => return Poll::Ready(Ok(None)),
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {
                    let waits = self.runs.iter().any(|r| r.cursor.has_open());
                    self.waits_since = waits.then(|| self.waits_since.filter(|_| !due).unwrap_or(now));
                    if self.wake_at().is_none_or(|at| at > now) {
                        return Poll::Pending;
                    }
                }
            }
        }
    }

    fn wake_at(&self) -> Option<Duration> {
        self.waits_since.map(|since| since.saturating_add(self.delay_max))
    }

    /// Nothing: the store keeps no item for a feed.
    fn taken(&mut self, _: TrackNum, _: ItemNum) {}
}

/// The samples `items` of `open`, which holds them.
fn samples(open: &OpenSeries, form: &TrackForm, items: std::ops::Range<u64>) -> Result<SampleValues, SourceError> {
    let TrackShape::Series { shape, .. } = &form.shape else {
        return Err(SourceError::Cut(CutError::Kind(form.number)));
    };
    macro_rules! read {
        ($($name:ident $t:ty),*) => {
            match shape.element.scalar() {
                $(Scalar::$name => {
                    let mut out: Vec<$t> = Vec::new();
                    open.read(items, &mut out).map_err(SourceError::Store)?;
                    Ok(out.into())
                })*
            }
        };
    }
    read!(I8 i8, I16 i16, I32 i32, I64 i64, U8 u8, U16 u16, U32 u32, U64 u64, F32 f32, F64 f64, Bool bool)
}

/// How a track ended whose run ended so.
fn how(end: Option<RunEnd>) -> HowOwned {
    match end {
        Some(RunEnd::Closed) => HowOwned::Finished,
        Some(RunEnd::Aborted(mut why)) => {
            why.truncate(why.floor_char_boundary(REASON_MAX));
            HowOwned::Failed(why)
        }
        Some(RunEnd::Cut) | None => HowOwned::Failed("its writer stopped without closing the run".into()),
    }
}
