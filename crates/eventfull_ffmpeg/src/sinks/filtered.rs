//! A frame sink behind a filter graph.

use crate::error::FfmpegError;
use crate::filter::FilterGraph;
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};

/// A frame sink whose video goes through a [`FilterGraph`] first; its sound goes on as it is.
pub struct Filtered<S> {
    graph: FilterGraph,
    sink: S,
}

impl<S: FrameSink> Filtered<S> {
    /// `sink` behind a graph of the filters `spec`.
    pub fn new(spec: &str, sink: S) -> Self {
        Self { graph: FilterGraph::new(spec), sink }
    }

    /// The sink.
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// The sink, the graph dropped.
    pub fn into_sink(self) -> S {
        self.sink
    }

    /// Give every frame the graph has ready to the sink.
    fn drain(&mut self) -> Result<(), FfmpegError> {
        while let Some(frame) = self.graph.pull()? {
            self.sink.video(&frame)?;
        }
        Ok(())
    }
}

impl<S: FrameSink> FrameSink for Filtered<S> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.graph.push(frame)?;
        self.drain()
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sink.sound(sound)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        self.graph.end()?;
        self.drain()?;
        self.sink.finish(pumped)
    }
}
