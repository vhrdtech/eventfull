//! The open chunk and summaries of one series track, over the sample type its element stores.
//!
//! A series track's numbers stay in their element's own type from the caller to the file: integers for fixed-point
//! samples (the default), floats only for a float element. [SeriesOpen] holds the open chunk's frames, [AnySummaries]
//! the summary builder of the current stretch; the two traits let the writer keep tracks of different types side by
//! side. A series with a chain of its own keeps both in its handle; one in the shared chain keeps its summaries under
//! that chain's lock, so a cut of the chain ends them in the piece they belong to.

use std::any::Any;

use ww_tape::chunk::{ColumnKind, ColumnSpec};
use ww_tape::summary::{Scalar, SeriesStart, SeriesSummaries, SeriesSummarySpec};
use ww_tape::{BlockKind, ChunkHead, Codec, Element, EndMode, Sample, SampleShape, SeriesSegment, SummaryError, TapeWriter};

use crate::error::{CodecError, StoreError};

/// A summary builder of one stretch of a series.
trait Summarizer<T>: Send {
    fn push(&mut self, samples: &[T]) -> Result<(), SummaryError>;
    fn segment(&mut self, s: SeriesSegment) -> Result<(), SummaryError>;
    fn finish(&mut self) -> Result<(), SummaryError>;
    fn take_blocks(&mut self) -> Vec<Vec<u8>>;
}

impl<T: Scalar + Send> Summarizer<T> for SeriesSummaries<T> {
    fn push(&mut self, samples: &[T]) -> Result<(), SummaryError> {
        SeriesSummaries::push(self, samples, 0)
    }
    fn segment(&mut self, s: SeriesSegment) -> Result<(), SummaryError> {
        SeriesSummaries::segment(self, s)
    }
    fn finish(&mut self) -> Result<(), SummaryError> {
        SeriesSummaries::finish(self)
    }
    fn take_blocks(&mut self) -> Vec<Vec<u8>> {
        SeriesSummaries::take_blocks(self)
    }
}

/// Makes the summary builder of a stretch; refuses for a type ww_tape keeps no summaries of.
type MakeSummaries<T> = fn(SeriesStart, SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, SummaryError>;

fn summaries_of<T: Scalar + Send>(start: SeriesStart, spec: SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, SummaryError> {
    Ok(Box::new(SeriesSummaries::<T>::new(start, spec)?))
}

fn no_summaries<T>(_start: SeriesStart, _spec: SeriesSummarySpec) -> Result<Box<dyn Summarizer<T>>, SummaryError> {
    Err(SummaryError::Invalid("no summaries of a series of bits"))
}

/// A series chunk to write: which samples, where on the grid, in which codec.
pub(crate) struct SealAt {
    pub track_id: u64,
    pub track_number: u32,
    pub first_item: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub codec: Codec,
}

/// A series chunk encoded, written under its chain's lock.
pub(crate) struct EncodedChunk {
    head: ChunkHead,
    spec: ColumnSpec,
    column: Vec<u8>,
}

impl EncodedChunk {
    pub fn write(&self, writer: &mut TapeWriter) -> Result<(), StoreError> {
        writer.write_chunk(&self.head, &[(self.spec, &self.column)])?;
        Ok(())
    }
}

/// One series track's open frames, whatever its sample type.
pub(crate) trait AnyOpen: Send {
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn as_any(&self) -> &dyn Any;
    /// Frames (samples of every channel) in the open chunk.
    fn open_frames(&self) -> u64;
    /// The open frames as one chunk.
    fn encode(&self, at: &SealAt) -> Result<EncodedChunk, StoreError>;
    fn clear(&mut self);
}

/// The summaries of one series track, whatever its sample type: fed the open frames of each chunk as it is sealed.
pub(crate) trait AnySummaries: Send {
    /// Take the frames of `open` (an [AnyOpen] of the same type), deferring finished nodes to `writer`.
    fn push(&mut self, writer: &mut TapeWriter, open: &dyn AnyOpen) -> Result<(), StoreError>;
    /// Start the first stretch's summaries at `next`; nothing is written.
    fn begin(&mut self, next: SeriesStart) -> Result<(), StoreError>;
    /// End the current stretch's summaries, deferring their blocks, and start the next one at `next` (None: no next).
    fn restart(&mut self, writer: &mut TapeWriter, next: Option<SeriesStart>) -> Result<(), StoreError>;
    /// Go on with segment `s` from the next sample; summaries restart at `start` only when the new scale has no
    /// common scale with the ones before.
    fn segment(&mut self, writer: &mut TapeWriter, s: SeriesSegment, start: SeriesStart) -> Result<(), StoreError>;
}

/// The open frames of a series track of scalar type `T`.
pub(crate) struct SeriesOpen<T: Sample> {
    pub shape: SampleShape,
    /// Scalars per frame: channels times the element's parts
    pub lanes: usize,
    pub open: Vec<T>,
}

impl<T: Sample + Send + 'static> AnyOpen for SeriesOpen<T> {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn open_frames(&self) -> u64 {
        (self.open.len() / self.lanes) as u64
    }

    fn encode(&self, at: &SealAt) -> Result<EncodedChunk, StoreError> {
        let frames = self.open_frames();
        let count = u32::try_from(frames).map_err(|_e| StoreError::Refused(crate::Refused::TooMany))?;
        let codec_err = |e| StoreError::Codec(CodecError::Samples(e));
        let max = ww_tape::samples::max_encoded_len(at.codec, self.shape, frames as usize).map_err(codec_err)?;
        let mut column = vec![0u8; max];
        let len = ww_tape::samples::encode(at.codec, self.shape, &self.open, &mut column).map_err(codec_err)?;
        column.truncate(len);
        let head = ChunkHead {
            kind: BlockKind::Series,
            track_id: at.track_id,
            track_number: at.track_number,
            first_item: at.first_item,
            count,
            first_tick: at.first_tick,
            last_tick: at.last_tick,
            latest_end: at.last_tick,
            time_mode: 0,
            end_mode: EndMode::Absent,
        };
        let spec = ColumnSpec { kind: ColumnKind::Samples, codec: at.codec, param: 0, len };
        Ok(EncodedChunk { head, spec, column })
    }

    fn clear(&mut self) {
        self.open.clear();
    }
}

/// The summaries of a series track of scalar type `T`, over one stretch at a time.
struct SeriesSums<T> {
    spec: Option<SeriesSummarySpec>,
    summaries: Option<Box<dyn Summarizer<T>>>,
    make: MakeSummaries<T>,
}

impl<T: Sample + Send + 'static> AnySummaries for SeriesSums<T> {
    fn push(&mut self, writer: &mut TapeWriter, open: &dyn AnyOpen) -> Result<(), StoreError> {
        let Some(s) = self.summaries.as_mut() else { return Ok(()) };
        let open = open
            .as_any()
            .downcast_ref::<SeriesOpen<T>>()
            .expect("a track's open frames and summaries are made together");
        s.push(&open.open).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        for b in s.take_blocks() {
            writer.defer_block(b)?;
        }
        Ok(())
    }

    fn begin(&mut self, next: SeriesStart) -> Result<(), StoreError> {
        if let Some(spec) = self.spec {
            self.summaries = Some((self.make)(next, spec).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?);
        }
        Ok(())
    }

    fn restart(&mut self, writer: &mut TapeWriter, next: Option<SeriesStart>) -> Result<(), StoreError> {
        let summary_err = |e| StoreError::Codec(CodecError::Summary(e));
        if let Some(mut s) = self.summaries.take() {
            s.finish().map_err(summary_err)?;
            for b in s.take_blocks() {
                writer.defer_block(b)?;
            }
        }
        if let (Some(spec), Some(start)) = (self.spec, next) {
            self.summaries = Some((self.make)(start, spec).map_err(summary_err)?);
        }
        Ok(())
    }

    fn segment(&mut self, writer: &mut TapeWriter, s: SeriesSegment, start: SeriesStart) -> Result<(), StoreError> {
        let Some(summaries) = self.summaries.as_mut() else { return Ok(()) };
        match summaries.segment(s) {
            Ok(()) => Ok(()),
            // no scale both are whole multiples of: the refused segment left the summaries as they were
            Err(SummaryError::Scale(_)) => self.restart(writer, Some(start)),
            Err(e) => Err(StoreError::Codec(CodecError::Summary(e))),
        }
    }
}

/// The open frames and the summaries of a series of `shape` with summaries `spec`; None for an element this writer
/// doesn't know or a shape with no lanes.
pub(crate) fn series_buf(shape: SampleShape, spec: Option<SeriesSummarySpec>) -> Option<(Box<dyn AnyOpen>, Box<dyn AnySummaries>)> {
    fn of<T: Sample + Send + 'static>(
        shape: SampleShape,
        spec: Option<SeriesSummarySpec>,
        make: MakeSummaries<T>,
    ) -> Option<(Box<dyn AnyOpen>, Box<dyn AnySummaries>)> {
        let lanes = usize::try_from(shape.lanes()?).ok().filter(|l| *l > 0)?;
        Some((
            Box::new(SeriesOpen::<T> { shape, lanes, open: Vec::new() }),
            Box::new(SeriesSums::<T> { spec, summaries: None, make }),
        ))
    }
    match shape.element.scalar() {
        Element::I8 => of::<i8>(shape, spec, summaries_of::<i8>),
        Element::I16 => of::<i16>(shape, spec, summaries_of::<i16>),
        Element::I32 => of::<i32>(shape, spec, summaries_of::<i32>),
        Element::I64 => of::<i64>(shape, spec, summaries_of::<i64>),
        Element::U8 => of::<u8>(shape, spec, summaries_of::<u8>),
        Element::U16 => of::<u16>(shape, spec, summaries_of::<u16>),
        Element::U32 => of::<u32>(shape, spec, summaries_of::<u32>),
        Element::U64 => of::<u64>(shape, spec, summaries_of::<u64>),
        Element::F32 => of::<f32>(shape, spec, summaries_of::<f32>),
        Element::F64 => of::<f64>(shape, spec, summaries_of::<f64>),
        Element::Bool => of::<bool>(shape, spec, no_summaries::<bool>),
        _ => None,
    }
}

/// The sample codec a series track gets by default: delta for integers (fixed point), ALP for floats, plain bits for
/// `Bool`.
pub fn default_codec(element: Element) -> Codec {
    let scalar = element.scalar();
    if scalar == Element::Bool {
        Codec::RAW
    } else if scalar.is_float() {
        Codec::ALP
    } else {
        Codec::DELTA
    }
}
