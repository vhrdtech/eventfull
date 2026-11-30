//! FFmpeg's filter graph over video frames, and the conversions the readers and sinks make with it.

use ffmpeg_next::format::Pixel;
use ffmpeg_next::util::mathematics::Rescale;
use ffmpeg_next::{Rational, filter, frame};

use crate::error::{FfmpegError, ff};
use crate::pump::DecodedVideo;

/// What a graph was made for: the input's format, size, colour matrix and range.
type Key = (Pixel, u32, u32, i32, i32);

/// The media clock's time base: frames enter a graph with their start in ns.
const NS: Rational = Rational(1, 1_000_000_000);

/// A video filter graph from a spec, as `ffmpeg -vf` takes it: `scale=640:-2,format=gray`.
///
/// Frames go in with [`push`](Self::push) and come out with [`pull`](Self::pull), none or several per frame in: a
/// filter such as `fps` drops or repeats frames. Times stay on the media clock. The graph is made at the first
/// frame, and made again where a frame's format, size, matrix or range differs from the one before; frames the old
/// graph still held are dropped then.
pub struct FilterGraph {
    spec: String,
    graph: Option<(Key, filter::Graph)>,
    out: frame::Video,
    /// The length of the last frame pushed, ns: a frame's length where the graph gives none.
    length: i64,
}

impl FilterGraph {
    /// A graph of the filters `spec`; it is checked at the first frame.
    pub fn new(spec: &str) -> Self {
        Self {
            spec: spec.to_owned(),
            graph: None,
            out: frame::Video::empty(),
            length: 0,
        }
    }

    /// Put a frame into the graph.
    pub fn push(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.length = frame.end().0.saturating_sub(frame.start().0);
        self.push_frame(frame.frame)
    }

    /// Tell the graph no more frames come: filters that hold frames give them out.
    pub fn end(&mut self) -> Result<(), FfmpegError> {
        match self.graph.as_mut() {
            Some((_, graph)) => add(graph, None),
            None => Ok(()),
        }
    }

    /// The next frame the graph has ready, borrowed until the next call; `None` until more frames go in.
    pub fn pull(&mut self) -> Result<Option<DecodedVideo<'_>>, FfmpegError> {
        let Some((_, graph)) = self.graph.as_mut() else {
            return Ok(None);
        };
        let Some(tb) = pull_into(graph, &mut self.out)? else {
            return Ok(None);
        };
        let start = self.out.pts().map_or(0, |p| p.rescale(tb, NS));
        let length = match self.out.duration() {
            d if d > 0 => d.rescale(tb, NS),
            _ => self.length,
        };
        Ok(Some(DecodedVideo::new(&self.out, start, start.saturating_add(length.max(1)), None)))
    }

    /// Put `frame` in, its start in ns of the media clock as its timestamp.
    pub(crate) fn push_frame(&mut self, frame: &frame::Video) -> Result<(), FfmpegError> {
        let key = (
            frame.format(),
            frame.width(),
            frame.height(),
            ffmpeg_next::ffi::AVColorSpace::from(frame.color_space()) as i32,
            ffmpeg_next::ffi::AVColorRange::from(frame.color_range()) as i32,
        );
        if self.graph.as_ref().is_none_or(|(k, _)| *k != key) {
            self.graph = Some((key, graph(key, &self.spec)?));
        }
        let (_, graph) = self.graph.as_mut().expect("made above when missing");
        add(graph, Some(frame))
    }

    /// The next frame out, into the graph's own frame: false when none is ready.
    pub(crate) fn pull_frame(&mut self) -> Result<Option<&mut frame::Video>, FfmpegError> {
        let Some((_, graph)) = self.graph.as_mut() else {
            return Ok(None);
        };
        Ok(pull_into(graph, &mut self.out)?.map(|_| &mut self.out))
    }
}

/// Put `frame` into the graph's source; `None` tells it no more frames come.
fn add(graph: &mut filter::Graph, frame: Option<&frame::Video>) -> Result<(), FfmpegError> {
    let mut source = graph.get("in").expect("the graph has its source");
    let mut source = source.source();
    match frame {
        Some(f) => source.add(f),
        None => source.flush(),
    }
    .map_err(ff("filter a frame"))
}

/// Pull the sink's next frame into `out`: the sink's time base, `None` where no frame is ready or the graph has ended.
fn pull_into(graph: &mut filter::Graph, out: &mut frame::Video) -> Result<Option<Rational>, FfmpegError> {
    let mut sink = graph.get("out").expect("the graph has its sink");
    let mut sink = sink.sink();
    match sink.frame(out) {
        Ok(()) => Ok(Some(sink.time_base())),
        Err(ffmpeg_next::Error::Eof) => Ok(None),
        Err(ffmpeg_next::Error::Other { errno }) if errno == ffmpeg_next::util::error::EAGAIN => Ok(None),
        Err(e) => Err(ff("filter a frame")(e)),
    }
}

/// A graph from a source of frames like `key` through the filters `spec` to a sink.
fn graph(key: Key, spec: &str) -> Result<filter::Graph, FfmpegError> {
    let (pixel, width, height, space, range) = key;
    let pix = ffmpeg_next::ffi::AVPixelFormat::from(pixel) as i32;
    let args =
        format!("video_size={width}x{height}:pix_fmt={pix}:time_base=1/1000000000:pixel_aspect=1/1:colorspace={space}:range={range}");
    let mut graph = filter::Graph::new();
    let buffer = filter::find("buffer").expect("FFmpeg's filters include the frame source");
    let sink = filter::find("buffersink").expect("FFmpeg's filters include the frame sink");
    graph.add(&buffer, "in", &args).map_err(ff("make a filter graph"))?;
    graph.add(&sink, "out", "").map_err(ff("make a filter graph"))?;
    graph
        .output("in", 0)
        .and_then(|p| p.input("out", 0))
        .and_then(|p| p.parse(spec))
        .map_err(ff("make a filter graph"))?;
    graph.validate().map_err(ff("make a filter graph"))?;
    Ok(graph)
}

/// A conversion to one pixel format, at the input's size or at a given one: one frame out for each frame in.
pub(crate) struct Convert {
    graph: FilterGraph,
}

impl Convert {
    /// A conversion to `pixel` at `size`, the input's size where `None`, in the full range of values where `full`.
    pub(crate) fn new(pixel: Pixel, size: Option<(u32, u32)>, full: bool) -> Self {
        let range = if full { "pc" } else { "tv" };
        let scale = match size {
            Some((w, h)) => format!("scale=w={w}:h={h}:flags=area:out_range={range}"),
            None => format!("scale=flags=area:out_range={range}"),
        };
        let name = pixel.descriptor().map_or("yuv420p", |d| d.name());
        Self {
            graph: FilterGraph::new(&format!("{scale},format=pix_fmts={name}")),
        }
    }

    /// `frame` converted, kept until the next.
    pub(crate) fn run(&mut self, frame: &frame::Video) -> Result<&mut frame::Video, FfmpegError> {
        self.graph.push_frame(frame)?;
        self.graph.pull_frame()?.ok_or(FfmpegError::Ffmpeg {
            step: "convert a frame",
            source: crate::error::FfmpegCause(ffmpeg_next::Error::Bug),
        })
    }

    /// The last frame converted.
    pub(crate) fn out(&self) -> &frame::Video {
        &self.graph.out
    }

    /// The last frame converted, to set its timestamp.
    pub(crate) fn out_mut(&mut self) -> &mut frame::Video {
        &mut self.graph.out
    }
}
