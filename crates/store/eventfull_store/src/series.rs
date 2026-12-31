//! The open chunk and summaries of one series track, over the sample type its element stores.
//!
//! A series track's numbers stay in their element's own type from the caller to the file: integers for fixed-point
//! samples (the default), floats only for a float element. [SeriesOpen] holds the open chunk's frames, [AnySummaries]
//! the summary builder of the current stretch; the two traits let the writer keep tracks of different types side by
//! side. A series with a chain of its own keeps both in its handle; one in the shared chain keeps its summaries under
//! that chain's lock, so a cut of the chain ends them in the piece they belong to.
//!
//! The flags a producer hands samples with go into the chunk beside them, as runs of flagged frames
//! ([FlagRuns](ww_tape::FlagRuns)), and into the summaries. A chunk without a flagged frame has no such column.

use std::any::Any;
use std::sync::Arc;

use ww_tape::chunk::{ColumnKind, ColumnSpec};
use ww_tape::flag_runs::FlagRunsBuilder;
use ww_tape::samples::Scalar as SampleScalar;
use ww_tape::{BlockKind, ChunkHead, Codec, ElementDesc, EndMode, Sample, SampleShape, SeriesGrid};
use ww_tape_summary::{BuildError, Scalar, SeriesStart, SeriesSummaries, SeriesSummarySpec};

use ww_tape_mux::{Leaves, SummaryBlockBytes};

use crate::marks::Marks;
use crate::project::run::TrackOut;
use crate::sink::Out;

use crate::error::{CodecError, StoreError};
use crate::open_series::{AnyFrames, FlagEnds, Frames};
use crate::sync::Mutex;
use crate::write::by_level;

/// A summary builder of one stretch of a series.
trait Summarizer<T>: Send {
    fn push(&mut self, samples: &[T], flags: u32) -> Result<(), BuildError>;
    fn set_grid(&mut self, g: SeriesGrid) -> Result<(), BuildError>;
    fn finish(&mut self) -> Result<(), BuildError>;
    fn take_blocks(&mut self) -> Vec<Vec<u8>>;
    fn set_max_block_bytes(&mut self, bytes: SummaryBlockBytes) -> Result<(), BuildError>;
}

impl<T: Scalar + Send> Summarizer<T> for SeriesSummaries<T> {
    fn push(&mut self, samples: &[T], flags: u32) -> Result<(), BuildError> {
        Self::push(self, samples, flags)
    }
    fn set_grid(&mut self, g: SeriesGrid) -> Result<(), BuildError> {
        Self::set_grid(self, g)
    }
    fn finish(&mut self) -> Result<(), BuildError> {
        Self::finish(self)
    }
    fn take_blocks(&mut self) -> Vec<Vec<u8>> {
        Self::take_blocks(self)
    }
    fn set_max_block_bytes(&mut self, bytes: SummaryBlockBytes) -> Result<(), BuildError> {
        self.set_max_block_bytes_by_level(bytes)
    }
}

/// Makes the summary builder of a stretch: statistics of numbers, bit summaries of bits.
type MakeSummaries<T> = fn(SeriesStart, SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, BuildError>;

#[expect(
    clippy::large_types_passed_by_value,
    reason = "moved into ww_tape's SeriesSummaries::new, which takes it by value"
)]
fn summaries_of<T: Scalar + Send>(start: SeriesStart, spec: SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, BuildError> {
    Ok(Box::new(SeriesSummaries::<T>::new(start, spec)?))
}

/// A series chunk to write: which samples, where on the grid, in which codec.
pub(crate) struct SealAt {
    pub track_id: u64,
    pub track_number: u32,
    pub first_item: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    /// The samples' grid and scale, carried in the chunk's head
    pub grid: SeriesGrid,
    pub codec: Codec,
}

/// A series chunk encoded, written under its chain's lock: its columns are the open frames' [AnyOpen::column] and,
/// when a frame is flagged, [AnyOpen::flag_column].
pub(crate) struct EncodedChunk {
    head: ChunkHead,
    spec: ColumnSpec,
    /// The flag runs column; None when no frame is flagged
    flags: Option<ColumnSpec>,
}

impl EncodedChunk {
    /// Write the chunk whose columns `open` holds since it encoded it.
    pub fn write(&self, out: &mut Out<'_>, open: &dyn AnyOpen) -> Result<(), StoreError> {
        let samples = (self.spec, open.column());
        match self.flags {
            None => out.write_chunk(&self.head, &[samples])?,
            Some(flags) => out.write_chunk(&self.head, &[samples, (flags, open.flag_column())])?,
        };
        Ok(())
    }

    /// Send the chunk whose columns `open` holds since it encoded it through `out`, with its summary leaves, and wait
    /// until it is placed: a reader in this process reads it from the file from then on.
    pub fn send(&self, out: &mut TrackOut, open: &dyn AnyOpen) -> Result<(), StoreError> {
        let mut head = self.head;
        head.track_number = out.number();
        let leaves = open.leaves(out, head.first_item.get(), head.grid.expect("a series chunk has its grid"))?;
        let mut columns = vec![(self.spec, open.column().to_vec())];
        if let Some(flags) = self.flags {
            columns.push((flags, open.flag_column().to_vec()));
        }
        out.send(&head, columns, leaves)?;
        Ok(())
    }
}

/// Most runs of frames of different flags in one open chunk, those of flags 0 counted: one more seals it. So a chunk
/// never has more flagged runs than its column may hold.
pub(crate) const FLAG_RUNS_MAX: usize = ww_tape::flag_runs::FLAG_RUNS_MAX;

/// One series track's open frames, whatever its sample type.
pub(crate) trait AnyOpen: Send {
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn as_any(&self) -> &dyn Any;
    /// Frames (samples of every channel) in the open chunk.
    fn open_frames(&self) -> u64;
    /// Encode the open frames as one chunk into the column buffers, kept from one chunk to the next.
    fn encode(&mut self, at: &SealAt) -> Result<EncodedChunk, StoreError>;
    /// The column the last [Self::encode] made.
    fn column(&self) -> &[u8];
    /// The flag runs column the last [Self::encode] made; empty when no frame was flagged.
    fn flag_column(&self) -> &[u8];
    /// Runs of frames of different flags in the open chunk.
    fn flag_runs(&self) -> usize;
    /// No open frames, the next from sample `first_item` on `grid`: after a seal wrote them, or a new grid.
    fn restart(&mut self, first_item: u64, grid: SeriesGrid);
    /// The open frames as the run shares them with its readers.
    fn frames(&self) -> Arc<dyn AnyFrames>;
    /// The summary leaves of the open frames as one chunk from sample `first_item` on `grid`, for `out`'s tree;
    /// None when its track keeps no summaries.
    fn leaves(&self, out: &TrackOut, first_item: u64, grid: SeriesGrid) -> Result<Option<Leaves>, StoreError>;
}

/// Makes the summary leaves of a chunk of open frames of type `T`, see [AnyOpen::leaves].
type MakeLeaves<T> = fn(&SeriesOpen<T>, &TrackOut, u64, SeriesGrid) -> Result<Option<Leaves>, StoreError>;

fn leaves_of<T: Scalar + Sample + Send + Sync + 'static>(
    open: &SeriesOpen<T>,
    out: &TrackOut,
    first_item: u64,
    grid: SeriesGrid,
) -> Result<Option<Leaves>, StoreError> {
    let summary_err = |e| StoreError::Codec(CodecError::Summary(e));
    let Some(mut leaves) = out.sample_leaves::<T>(first_item, grid)? else {
        return Ok(None);
    };
    for (run, flags) in open.runs() {
        leaves.push(run, flags).map_err(summary_err)?;
    }
    Leaves::series(leaves).map(Some).map_err(summary_err)
}

/// The summaries of one series track, whatever its sample type: fed the open frames of each chunk as it is sealed.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "moved into ww_tape's SeriesSummaries::new, which takes it by value"
)]
pub(crate) trait AnySummaries: Send {
    /// Take the frames of `open` (an [AnyOpen] of the same type) with their flags, deferring finished nodes to
    /// `out`.
    fn push(&mut self, out: &mut Out<'_>, open: &dyn AnyOpen) -> Result<(), StoreError>;
    /// Start the first stretch's summaries at `next`; nothing is written.
    fn begin(&mut self, next: SeriesStart) -> Result<(), StoreError>;
    /// End the current stretch's summaries, deferring their blocks, and start the next one at `next` (None: no next).
    fn restart(&mut self, out: &mut Out<'_>, next: Option<SeriesStart>) -> Result<(), StoreError>;
    /// Go on with grid `g` from the next sample; summaries restart at `start` only when the new scale has no common
    /// scale with the ones before.
    fn set_grid(&mut self, out: &mut Out<'_>, g: SeriesGrid, start: SeriesStart) -> Result<(), StoreError>;
}

/// The open frames of a series track of scalar type `T`.
pub(crate) struct SeriesOpen<T: Sample> {
    pub shape: SampleShape,
    /// Scalars per frame: channels times the element's parts
    pub lanes: usize,
    /// The open scalars, shared with readers in the process
    open: Arc<Mutex<Frames<T>>>,
    /// The open scalars in one list while a seal encodes them and feeds the summaries; empty otherwise
    sealing: Vec<T>,
    /// The flags of the scalars in [Self::sealing]
    sealing_flags: FlagEnds,
    /// The column of the chunk last encoded; its capacity stays for the next one
    column: Vec<u8>,
    /// The flag runs column of the chunk last encoded; its capacity stays for the next one
    flag_column: Vec<u8>,
    leaves: MakeLeaves<T>,
}

impl<T: Sample + Send + Sync + 'static> SeriesOpen<T> {
    /// Append `values`, whole frames, handed with `flags`.
    pub fn extend(&mut self, values: &[T], flags: u32) {
        self.open.held("no panic holds a series' open frames").extend_flagged(values, flags);
    }

    /// The scalars of a seal's flagged frames as the flag runs column, in [Self::flag_column]; its description, None
    /// when no frame is flagged.
    fn encode_flags(&mut self) -> Option<ColumnSpec> {
        self.flag_column.clear();
        if self.sealing_flags.is_empty() {
            return None;
        }
        let mut runs = FlagRunsBuilder::new();
        let mut from = 0;
        for &(end, flags) in self.sealing_flags.iter() {
            let frames = u32::try_from((end - from) / self.lanes).expect("a chunk counts at most u32::MAX frames");
            runs.push(frames, flags).expect("an open chunk is sealed before a run past FLAG_RUNS_MAX");
            from = end;
        }
        runs.write(&mut self.flag_column);
        Some(ColumnSpec {
            kind: ColumnKind::Flags,
            codec: Codec::FLAG_RUNS,
            param: 0,
            len: self.flag_column.len(),
        })
    }

    /// The open scalars as runs of the same flags, in order: of a seal, which gathered them.
    fn runs(&self) -> impl Iterator<Item = (&[T], u32)> {
        let all = (self.sealing_flags.is_empty()).then_some((self.sealing.as_slice(), 0));
        let mut from = 0;
        let runs = self.sealing_flags.iter().map(move |&(end, f)| {
            let run = self.sealing.get(from..end).expect("flag runs end inside the open scalars, ascending");
            from = end;
            (run, f)
        });
        all.into_iter().chain(runs)
    }
}

impl<T: Sample + Send + Sync + 'static> AnyOpen for SeriesOpen<T> {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn open_frames(&self) -> u64 {
        (self.open.held("no panic holds a series' open frames").len() / self.lanes) as u64
    }

    fn encode(&mut self, at: &SealAt) -> Result<EncodedChunk, StoreError> {
        let frames = self.open_frames();
        let count = u32::try_from(frames).map_err(|_e| StoreError::Refused(crate::Refused::TooMany))?;
        let codec_err = |e| StoreError::Codec(CodecError::Samples(e));
        let max = ww_tape::samples::max_encoded_len(at.codec, self.shape, frames as usize).map_err(codec_err)?;
        // the codec writes every byte it reports; what is left from the last chunk past that is cut off below
        self.column.resize(max, 0);
        {
            let open = self.open.held("no panic holds a series' open frames");
            self.sealing = open.gathered();
            self.sealing_flags = FlagEnds::clone(open.flag_ends());
        }
        let len = ww_tape::samples::encode(at.codec, self.shape, &self.sealing, &mut self.column).map_err(codec_err)?;
        self.column.truncate(len);
        let head = ChunkHead {
            kind: BlockKind::Series,
            track_id: ww_tape::TrackId::new(at.track_id),
            track_number: ww_tape::TrackNum::new(at.track_number),
            first_item: ww_tape::ItemNum::new(at.first_item),
            count,
            first_tick: at.first_tick,
            last_tick: at.last_tick,
            latest_end: at.last_tick,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: Some(at.grid),
            tile: ww_tape::TileCoords::NONE,
            level: 0,
        };
        let spec = ColumnSpec { kind: ColumnKind::Samples, codec: at.codec, param: 0, len };
        let flags = self.encode_flags();
        Ok(EncodedChunk { head, spec, flags })
    }

    fn column(&self) -> &[u8] {
        &self.column
    }

    fn flag_column(&self) -> &[u8] {
        &self.flag_column
    }

    fn flag_runs(&self) -> usize {
        self.open.held("no panic holds a series' open frames").flag_ends().len()
    }

    fn restart(&mut self, first_item: u64, grid: SeriesGrid) {
        self.open.held("no panic holds a series' open frames").restart(first_item, grid);
        self.sealing = Vec::new();
        self.sealing_flags = FlagEnds::default();
    }

    fn frames(&self) -> Arc<dyn AnyFrames> {
        Arc::clone(&self.open) as Arc<dyn AnyFrames>
    }

    fn leaves(&self, out: &TrackOut, first_item: u64, grid: SeriesGrid) -> Result<Option<Leaves>, StoreError> {
        (self.leaves)(self, out, first_item, grid)
    }
}

/// The summaries of a series track of scalar type `T`, over one stretch at a time.
struct SeriesSums<T> {
    spec: Option<SeriesSummarySpec>,
    /// Bytes a summary block holds at most
    block_bytes: u32,
    summaries: Option<Box<dyn Summarizer<T>>>,
    make: MakeSummaries<T>,
}

impl<T> SeriesSums<T> {
    /// The summary builder of a stretch from `start`, its blocks of level 0 within [Self::block_bytes] ([by_level]).
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "moved into ww_tape's SeriesSummaries::new, which takes it by value"
    )]
    fn made(&self, start: SeriesStart, spec: SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, StoreError> {
        let mut s = (self.make)(start, spec).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        let bytes = by_level(exact_units::Bytes::new(self.block_bytes));
        s.set_max_block_bytes(bytes).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        Ok(s)
    }
}

impl<T: Sample + Send + Sync + 'static> AnySummaries for SeriesSums<T> {
    fn push(&mut self, out: &mut Out<'_>, open: &dyn AnyOpen) -> Result<(), StoreError> {
        let Some(s) = self.summaries.as_mut() else { return Ok(()) };
        let open = open
            .as_any()
            .downcast_ref::<SeriesOpen<T>>()
            .expect("a track's open frames and summaries are made together");
        for (run, flags) in open.runs() {
            s.push(run, flags).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        }
        for b in s.take_blocks() {
            out.defer_block(b)?;
        }
        Ok(())
    }

    fn begin(&mut self, next: SeriesStart) -> Result<(), StoreError> {
        if let Some(spec) = self.spec {
            self.summaries = Some(self.made(next, spec)?);
        }
        Ok(())
    }

    fn restart(&mut self, out: &mut Out<'_>, next: Option<SeriesStart>) -> Result<(), StoreError> {
        let summary_err = |e| StoreError::Codec(CodecError::Summary(e));
        if let Some(mut s) = self.summaries.take() {
            s.finish().map_err(summary_err)?;
            for b in s.take_blocks() {
                out.defer_block(b)?;
            }
        }
        if let (Some(spec), Some(start)) = (self.spec, next) {
            self.summaries = Some(self.made(start, spec)?);
        }
        Ok(())
    }

    fn set_grid(&mut self, out: &mut Out<'_>, g: SeriesGrid, start: SeriesStart) -> Result<(), StoreError> {
        let Some(summaries) = self.summaries.as_mut() else { return Ok(()) };
        match summaries.set_grid(g) {
            Ok(()) => Ok(()),
            // no scale both are whole multiples of: the refused grid left the summaries as they were
            Err(BuildError::Scale(_)) => self.restart(out, Some(start)),
            Err(e) => Err(StoreError::Codec(CodecError::Summary(e))),
        }
    }
}

/// The open frames and the summaries of a series of `shape` with summaries `spec`, its blocks of level 0 of at most `block_bytes`;
/// None for an element this writer doesn't know or a shape with no lanes.
pub(crate) fn series_buf(
    shape: SampleShape,
    spec: Option<SeriesSummarySpec>,
    (block_bytes, marks): (u32, Marks),
) -> Option<(Box<dyn AnyOpen>, Box<dyn AnySummaries>)> {
    fn of<T: Sample + Send + Sync + 'static>(
        shape: SampleShape,
        (spec, block_bytes, marks): (Option<SeriesSummarySpec>, u32, Marks),
        (make, leaves): (MakeSummaries<T>, MakeLeaves<T>),
    ) -> Option<(Box<dyn AnyOpen>, Box<dyn AnySummaries>)> {
        let lanes = usize::try_from(shape.lanes()?).ok().filter(|l| *l > 0)?;
        Some((
            Box::new(SeriesOpen::<T> {
                shape,
                lanes,
                open: Arc::new(Mutex::new(marks.lock("series.open"), Frames::new(shape, lanes))),
                sealing: Vec::new(),
                sealing_flags: FlagEnds::default(),
                column: Vec::new(),
                flag_column: Vec::new(),
                leaves,
            }),
            Box::new(SeriesSums::<T> { spec, block_bytes, summaries: None, make }),
        ))
    }
    match shape.element.scalar() {
        SampleScalar::I8 => of::<i8>(shape, (spec, block_bytes, marks), (summaries_of::<i8>, leaves_of::<i8>)),
        SampleScalar::I16 => of::<i16>(shape, (spec, block_bytes, marks), (summaries_of::<i16>, leaves_of::<i16>)),
        SampleScalar::I32 => of::<i32>(shape, (spec, block_bytes, marks), (summaries_of::<i32>, leaves_of::<i32>)),
        SampleScalar::I64 => of::<i64>(shape, (spec, block_bytes, marks), (summaries_of::<i64>, leaves_of::<i64>)),
        SampleScalar::U8 => of::<u8>(shape, (spec, block_bytes, marks), (summaries_of::<u8>, leaves_of::<u8>)),
        SampleScalar::U16 => of::<u16>(shape, (spec, block_bytes, marks), (summaries_of::<u16>, leaves_of::<u16>)),
        SampleScalar::U32 => of::<u32>(shape, (spec, block_bytes, marks), (summaries_of::<u32>, leaves_of::<u32>)),
        SampleScalar::U64 => of::<u64>(shape, (spec, block_bytes, marks), (summaries_of::<u64>, leaves_of::<u64>)),
        SampleScalar::F32 => of::<f32>(shape, (spec, block_bytes, marks), (summaries_of::<f32>, leaves_of::<f32>)),
        SampleScalar::F64 => of::<f64>(shape, (spec, block_bytes, marks), (summaries_of::<f64>, leaves_of::<f64>)),
        SampleScalar::Bool => of::<bool>(shape, (spec, block_bytes, marks), (summaries_of::<bool>, leaves_of::<bool>)),
    }
}

/// The shape of series track `def`'s samples: its items' element by its definition's channels; None for an events
/// track or items that are no numbers.
pub(crate) fn series_shape(def: &ww_tape::TrackDefOwned) -> Option<SampleShape> {
    match (&def.items, &def.kind) {
        (ww_tape::ItemsOwned::Numbers { element, .. }, ww_tape::TrackKindOwned::Series(s)) => {
            Some(SampleShape::new(*element, s.channels.0))
        }
        _ => None,
    }
}

/// The sample codec a series track in the shared chain gets by default: delta for integers (fixed point), ALP for
/// floats, plain bits for `Bool`.
///
/// A series with a chain of its own stores its samples raw by default ([crate::RunWriter::add_series_track]).
pub fn default_codec(element: ElementDesc) -> Codec {
    let scalar = element.scalar();
    if scalar == SampleScalar::Bool {
        Codec::RAW
    } else if scalar.is_float() {
        Codec::ALP
    } else {
        Codec::DELTA
    }
}

#[cfg(test)]
mod tests {
    use ww_tape::Element;

    use super::*;

    /// Every sample codec ww_tape has: a caller may name any of them.
    const CODECS: [Codec; 11] = [
        Codec::RAW,
        Codec::BIG_ENDIAN,
        Codec::PACKED10_LSB,
        Codec::PACKED10_MSB,
        Codec::PACKED12_LSB,
        Codec::PACKED12_MSB,
        Codec::PACKED24_LSB,
        Codec::PACKED24_MSB,
        Codec::ALP,
        Codec::DELTA,
        Codec::DELTA2,
    ];

    /// The columns of `values` encoded by `codec` into a fresh buffer and into one left full of 0xFF bytes by a
    /// larger chunk; None when the codec doesn't take the element.
    fn both<T: Sample + Send + Sync + 'static>(shape: SampleShape, codec: Codec, values: &[T]) -> Option<(Vec<u8>, Vec<u8>)> {
        let lanes = usize::try_from(shape.lanes()?).ok()?;
        let at = SealAt {
            track_id: 1,
            track_number: 1,
            first_item: 0,
            first_tick: 0,
            last_tick: 0,
            grid: SeriesGrid::start(0, 0, ww_tape::Magnitude::ONE),
            codec,
        };
        let mut out = Vec::new();
        for fill in [0x00, 0xFF] {
            let mut open = SeriesOpen::<T> {
                shape,
                lanes,
                open: Arc::new(Mutex::new(Marks::On.lock("series.open"), Frames::new(shape, lanes))),
                sealing: Vec::new(),
                sealing_flags: FlagEnds::default(),
                column: vec![fill; 1 << 20],
                flag_column: Vec::new(),
                leaves: |_, _, _, _| Ok(None),
            };
            open.extend(values, 0);
            open.encode(&at).ok()?;
            out.push(open.column().to_vec());
        }
        let dirty = out.pop()?;
        Some((out.pop()?, dirty))
    }

    /// `n` values of `T` from small signed numbers, so the packed widths take them.
    fn values<T: Sample>(n: usize, of: impl Fn(i64) -> T) -> Vec<T> {
        (0..(n as u64).cast_signed()).map(|i| of((i * 37) % 401 - 200)).collect()
    }

    #[test]
    fn an_encoded_column_is_the_same_whatever_the_buffer_held() {
        let mut took = std::collections::BTreeSet::new();
        for frames in [1, 3, 7, 127, 129, 1001] {
            let mut check = |name: &str, r: Option<(Vec<u8>, Vec<u8>)>, codec: Codec| {
                if let Some((clean, dirty)) = r {
                    assert_eq!(clean, dirty, "{name}, {codec:?}, {frames} frames");
                    took.insert(codec.0);
                }
            };
            for codec in CODECS {
                let s = |e| SampleShape::scalar(ElementDesc::of(e));
                check("i8", both(s(Element::I8), codec, &values(frames, |v| v as i8)), codec);
                check("i16", both(s(Element::I16), codec, &values(frames, |v| v as i16)), codec);
                check("i32", both(s(Element::I32), codec, &values(frames, |v| v as i32)), codec);
                check("i64", both(s(Element::I64), codec, &values(frames, |v| v)), codec);
                check("u8", both(s(Element::U8), codec, &values(frames, |v| (v + 200) as u8)), codec);
                check("u16", both(s(Element::U16), codec, &values(frames, |v| (v + 200) as u16)), codec);
                check("u32", both(s(Element::U32), codec, &values(frames, |v| (v + 200) as u32)), codec);
                check("f32", both(s(Element::F32), codec, &values(frames, |v| v as f32 * 0.25)), codec);
                check("f64", both(s(Element::F64), codec, &values(frames, |v| v as f64 * 0.1)), codec);
                check("bool", both(s(Element::Bool), codec, &values(frames, |v| v % 3 == 0)), codec);
                let iq = SampleShape::new(ElementDesc::of(Element::ComplexI16), 3);
                check("complex i16 x3", both(iq, codec, &values(frames * 6, |v| v as i16)), codec);
            }
        }
        // every codec was checked on some element
        assert_eq!(took.len(), CODECS.len(), "{took:?}");
    }
}
