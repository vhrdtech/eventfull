//! Frames scaled and converted through FFmpeg's filter graph, which honours each frame's colour matrix and range.

use ffmpeg_next::format::Pixel;
use ffmpeg_next::{filter, frame};

use crate::error::{FfmpegError, ff};

/// What a graph was made for: the input's format, size, colour matrix and range.
type Key = (Pixel, u32, u32, i32, i32);

/// A conversion to one pixel format, at the input's size or at a given one, made again when the input changes.
pub(crate) struct Convert {
    /// The filters after the source: `scale=...,format=...`.
    spec: String,
    graph: Option<(Key, filter::Graph)>,
    pub(crate) out: frame::Video,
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
            spec: format!("{scale},format=pix_fmts={name}"),
            graph: None,
            out: frame::Video::empty(),
        }
    }

    /// `frame` converted.
    pub(crate) fn run(&mut self, frame: &frame::Video) -> Result<&frame::Video, FfmpegError> {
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
        graph
            .get("in")
            .expect("the graph has its source")
            .source()
            .add(frame)
            .map_err(ff("convert a frame"))?;
        graph
            .get("out")
            .expect("the graph has its sink")
            .sink()
            .frame(&mut self.out)
            .map_err(ff("convert a frame"))?;
        Ok(&self.out)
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
    graph.add(&buffer, "in", &args).map_err(ff("make a frame conversion"))?;
    graph.add(&sink, "out", "").map_err(ff("make a frame conversion"))?;
    graph
        .output("in", 0)
        .and_then(|p| p.input("out", 0))
        .and_then(|p| p.parse(spec))
        .map_err(ff("make a frame conversion"))?;
    graph.validate().map_err(ff("make a frame conversion"))?;
    Ok(graph)
}
