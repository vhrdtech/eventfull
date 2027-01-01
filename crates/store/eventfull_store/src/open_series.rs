//! A series' open frames, or a grid's open time steps, each a frame of every cell: those its writer holds until a seal writes them as a chunk, shared with its readers in the
//! process.
//!
//! The writer appends to [Frames] under a short lock. A reader takes an [OpenSeries]: the full blocks of frames are
//! shared, the tail is copied, at most [BLOCK_SCALARS] scalars. A seal writes the frames as a chunk first and clears
//! them after: a reader that takes the open frames before it opens the chain sees every frame at least once, and
//! [OpenSeries::after] leaves out those the chain holds.

use std::ops::Range;
use std::sync::Arc;

use ww_tape::{BlockKind, ChunkHead, EndMode, Ratio64, Sample, SampleError, SampleShape, SeriesGrid};

use ww_tape_codecs::samples::SampleError as SampleColumnError;

use crate::error::{CodecError, StoreError};
use crate::sync::Mutex;

/// Scalars of a block of open frames frozen for sharing: a reader copies at most this many.
pub(crate) const BLOCK_SCALARS: usize = 4096;

/// The open frames of a series of scalar type `T`, from sample `first_item` on `grid`.
#[derive(Clone)]
pub(crate) struct Frames<T> {
    first_item: u64,
    grid: SeriesGrid,
    shape: SampleShape,
    /// Scalars per frame
    lanes: usize,
    /// Full blocks of [BLOCK_SCALARS] scalars each, shared with readers
    blocks: Vec<Arc<[T]>>,
    /// The scalars after the blocks, fewer than [BLOCK_SCALARS]
    tail: Vec<T>,
    /// The flags of the scalars held, shared with readers; copied on write only while a reader still holds them
    flags: FlagEnds,
}

/// The flags of open scalars as runs (scalars up to, flags), the last run's end the scalars held; empty while every
/// frame has flags 0. At most [FLAG_RUNS_MAX](crate::series::FLAG_RUNS_MAX) runs: the writer seals before one more.
pub(crate) type FlagEnds = Arc<Vec<(usize, u32)>>;

impl<T: Sample + Send + Sync + 'static> Frames<T> {
    /// No frames yet, of `shape` with `lanes` scalars per frame.
    pub fn new(shape: SampleShape, lanes: usize) -> Self {
        Self {
            first_item: 0,
            grid: SeriesGrid::start(0, 0, ww_tape::Magnitude::ONE),
            shape,
            lanes,
            blocks: Vec::new(),
            tail: Vec::new(),
            flags: FlagEnds::default(),
        }
    }

    /// Scalars held.
    pub fn len(&self) -> usize {
        self.blocks.len() * BLOCK_SCALARS + self.tail.len()
    }

    /// Append `values`, whole frames, handed with `flags`.
    pub fn extend_flagged(&mut self, values: &[T], flags: u32) {
        let before = self.len();
        self.append(values);
        let end = self.len();
        // frames with flags 0 so far need no run
        if end == before || (flags == 0 && self.flags.is_empty()) {
            return;
        }
        let runs = Arc::make_mut(&mut self.flags);
        match runs.last_mut() {
            Some((last, f)) if *f == flags => *last = end,
            Some(_) => runs.push((end, flags)),
            None => {
                if before > 0 {
                    runs.push((before, 0));
                }
                runs.push((end, flags));
            }
        }
    }

    /// The flags of the scalars held, see [FlagEnds].
    pub fn flag_ends(&self) -> &FlagEnds {
        &self.flags
    }

    /// Append the scalars `values`, their flags left to the caller.
    fn append(&mut self, mut values: &[T]) {
        while !values.is_empty() {
            let take = (BLOCK_SCALARS - self.tail.len()).min(values.len());
            let (now, later) = values.split_at(take);
            self.tail.extend_from_slice(now);
            values = later;
            if self.tail.len() == BLOCK_SCALARS {
                self.blocks.push(Arc::from(self.tail.as_slice()));
                self.tail.clear();
            }
        }
    }

    /// The scalars `range` (of those held), a slice at a time to `f`.
    fn visit(&self, range: Range<usize>, mut f: impl FnMut(&[T])) {
        let mut at = range.start;
        while at < range.end {
            let (part, offset) = match self.blocks.get(at / BLOCK_SCALARS) {
                Some(b) => (&b[..], at % BLOCK_SCALARS),
                None => (&self.tail[..], at - self.blocks.len() * BLOCK_SCALARS),
            };
            let n = (part.len() - offset).min(range.end - at);
            f(part.get(offset..offset + n).expect("a range inside the scalars held"));
            at += n;
        }
    }

    /// Every scalar held, in one list: what a seal encodes.
    pub fn gathered(&self) -> Vec<T> {
        let mut out = Vec::with_capacity(self.len());
        self.visit(0..self.len(), |part| out.extend_from_slice(part));
        out
    }

    /// No frames, the next from sample `first_item` on `grid`.
    pub fn restart(&mut self, first_item: u64, grid: SeriesGrid) {
        self.blocks.clear();
        self.tail.clear();
        if !self.flags.is_empty() {
            self.flags = FlagEnds::default();
        }
        self.first_item = first_item;
        self.grid = grid;
    }
}

impl<T> core::fmt::Debug for Frames<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let scalars = self.blocks.len() * BLOCK_SCALARS + self.tail.len();
        f.debug_struct("Frames")
            .field("first_item", &self.first_item)
            .field("scalars", &scalars)
            .finish_non_exhaustive()
    }
}

/// Frames taken for a reader, whatever their sample type: their scalars as bits, and their flags.
trait FrameBits: Send + Sync {
    /// The flags of the scalars held, see [FlagEnds].
    fn flag_runs(&self) -> &[(usize, u32)];
    /// The bits of the scalars `range` (of those held), after what `out` holds.
    fn copy_bits(&self, range: Range<usize>, out: &mut Vec<u64>);
    /// The lowest bit of each of the scalars `range` (of those held), eight to a byte from its lowest bit on, after what
    /// `out` holds.
    fn pack_bits(&self, range: Range<usize>, out: &mut Vec<u8>);
}

impl<T: Sample + Send + Sync + 'static> FrameBits for Frames<T> {
    fn flag_runs(&self) -> &[(usize, u32)] {
        self.flags.as_slice()
    }

    fn copy_bits(&self, range: Range<usize>, out: &mut Vec<u64>) {
        self.visit(range, |part| out.extend(part.iter().map(|v| v.to_bits())));
    }

    fn pack_bits(&self, range: Range<usize>, out: &mut Vec<u8>) {
        let mut held = 0;
        self.visit(range, |part| {
            for v in part {
                let bit = u8::from(v.to_bits() & 1 == 1) << (held % 8);
                match out.last_mut().filter(|_| held % 8 != 0) {
                    Some(byte) => *byte |= bit,
                    None => out.push(bit),
                }
                held += 1;
            }
        });
    }
}

/// The open frames of a series whatever its sample type, as its run keeps them for readers.
pub(crate) trait AnyFrames: Send + Sync + core::fmt::Debug {
    /// The open frames now.
    fn open_series(&self) -> OpenSeries;
    /// One past the last sample written, sealed or open.
    fn end(&self) -> u64;
}

impl<T: Sample + Send + Sync + 'static> AnyFrames for Mutex<Frames<T>> {
    fn open_series(&self) -> OpenSeries {
        let f = self.held("no panic holds a series' open frames");
        let frames = (f.len() / f.lanes.max(1)) as u64;
        OpenSeries {
            first_item: f.first_item,
            frames,
            skip: 0,
            grid: f.grid,
            shape: f.shape,
            lanes: f.lanes,
            scalar: T::SCALAR,
            values: Arc::new(f.clone()),
        }
    }

    fn end(&self) -> u64 {
        let f = self.held("no panic holds a series' open frames");
        f.first_item + (f.len() / f.lanes.max(1)) as u64
    }
}

/// A series' open frames as a reader took them: samples a seal has not written yet, on the series' current grid.
#[derive(Clone)]
pub struct OpenSeries {
    pub(crate) first_item: u64,
    frames: u64,
    /// Frames left out at the front: the chain holds them
    skip: u64,
    grid: SeriesGrid,
    shape: SampleShape,
    lanes: usize,
    scalar: ww_tape::samples::Scalar,
    values: Arc<dyn FrameBits>,
}

impl core::fmt::Debug for OpenSeries {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OpenSeries")
            .field("samples", &self.samples())
            .field("grid", &self.grid)
            .finish_non_exhaustive()
    }
}

impl OpenSeries {
    /// The samples held, by index: from the first open one to one past the last.
    pub fn samples(&self) -> Range<u64> {
        self.first_item + self.skip..self.first_item + self.frames
    }

    /// Bytes of the frames it holds in memory, those the chain holds too: kept until its writer lets them go.
    pub fn held_bytes(&self) -> u64 {
        let scalar = u64::from(self.scalar.bits().div_ceil(8));
        self.frames.saturating_mul(self.lanes as u64).saturating_mul(scalar)
    }

    /// Whether it holds no sample.
    pub fn is_empty(&self) -> bool {
        self.skip >= self.frames
    }

    /// The grid and scale of its samples.
    pub fn grid(&self) -> SeriesGrid {
        self.grid
    }

    /// The samples from `start` on: those before it are in the chain. None when none is left.
    pub(crate) fn after(mut self, start: u64) -> Option<Self> {
        self.skip = self.skip.max(start.saturating_sub(self.first_item)).min(self.frames);
        (!self.is_empty()).then_some(self)
    }

    /// The samples of `range` it holds, every channel of each (a complex value as its two parts), into `out`, cleared
    /// first; returns the index of the first. `T` is the scalar of the track's element.
    ///
    /// # Panics
    ///
    /// When the open frames held don't fit in memory's address range: they are in memory.
    pub fn read<T: Sample>(&self, range: Range<u64>, out: &mut Vec<T>) -> Result<u64, StoreError> {
        out.clear();
        self.check_scalar::<T>()?;
        let held = self.samples();
        let (a, b) = (range.start.max(held.start), range.end.min(held.end));
        if a < b {
            let at = |i: u64| usize::try_from(i - self.first_item).expect("open frames fit in memory") * self.lanes;
            let mut bits = Vec::with_capacity(at(b) - at(a));
            self.values.copy_bits(at(a)..at(b), &mut bits);
            out.extend(bits.into_iter().map(T::from_bits));
        }
        Ok(a)
    }

    /// The samples of `range` it holds, of a series of bits, packed into `out`, cleared first: every channel of each
    /// sample side by side, the lowest bit of a byte first. Returns their indexes.
    pub(crate) fn pack_bits(&self, range: Range<u64>, out: &mut Vec<u8>) -> Range<u64> {
        out.clear();
        let held = self.samples();
        let items = range.start.max(held.start)..range.end.min(held.end);
        if !items.is_empty() {
            let at = |i: u64| usize::try_from(i - self.first_item).expect("open frames fit in memory") * self.lanes;
            self.values.pack_bits(at(items.start)..at(items.end), out);
        }
        items
    }

    /// The flagged runs of the samples of `range` it holds, in order and cut to it, to `f`: the samples by index and
    /// their flags, never 0. Runs that touch have other flags.
    pub fn visit_flags(&self, range: Range<u64>, f: &mut dyn FnMut(Range<u64>, u32)) {
        let held = self.samples();
        let (a, b) = (range.start.max(held.start), range.end.min(held.end));
        let mut from = self.first_item;
        for &(end, flags) in self.values.flag_runs() {
            let to = self.first_item + (end / self.lanes.max(1)) as u64;
            let run = from.max(a)..to.min(b);
            if flags != 0 && !run.is_empty() {
                f(run, flags);
            }
            from = to;
        }
    }

    /// The scalars `parts` of each of the samples `range`, all held, a sample after another. `T` is the scalar of the
    /// track's element.
    pub(crate) fn read_parts<T: Sample>(&self, range: Range<u64>, parts: &[Range<usize>]) -> Result<Vec<T>, StoreError> {
        self.check_scalar::<T>()?;
        let mut bits = Vec::new();
        for i in range {
            let at = usize::try_from(i - self.first_item).expect("open frames fit in memory") * self.lanes;
            for part in parts {
                self.values.copy_bits(at + part.start..at + part.end, &mut bits);
            }
        }
        Ok(bits.into_iter().map(T::from_bits).collect())
    }

    /// Refused when `T` is not the scalar of the samples.
    fn check_scalar<T: Sample>(&self) -> Result<(), StoreError> {
        if T::SCALAR == self.scalar {
            return Ok(());
        }
        Err(StoreError::Codec(CodecError::Samples(SampleError::Column {
            shape: self.shape,
            error: SampleColumnError::WrongType { column: self.scalar, asked: T::SCALAR },
        })))
    }

    /// A chunk head for its samples, as a seal would write it now: what a series timeline takes them by. None for no
    /// sample, or one whose ticks don't fit.
    pub(crate) fn head(&self, track_id: u64, number: u32, period: Ratio64) -> Option<ChunkHead> {
        let held = self.samples();
        let count = u32::try_from(held.end - held.start).ok().filter(|c| *c > 0)?;
        let (first_tick, last_tick) = self.grid.chunk_ticks(period, ww_tape::ItemNum::new(held.start), count).ok()?;
        Some(ChunkHead {
            kind: BlockKind::Series,
            track_id: ww_tape::TrackId::new(track_id),
            track_number: ww_tape::TrackNum::new(number),
            first_item: ww_tape::ItemNum::new(held.start),
            count,
            first_tick,
            last_tick,
            latest_end: last_tick,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: Some(self.grid),
            tile: ww_tape::TileCoords::NONE,
            level: 0,
        })
    }
}
