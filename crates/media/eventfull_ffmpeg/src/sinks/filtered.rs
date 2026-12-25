//! A frame sink behind filter graphs.

use eventfull_time::Tick;

use crate::error::FfmpegError;
use crate::filter::{FilterGraph, SoundGraph};
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::skip::SkippedPacket;

/// A frame sink whose video goes through a [`FilterGraph`] first, and its sound through a [`SoundGraph`] where one
/// is given; else the sound goes on as it is.
pub struct Filtered<S> {
    graph: FilterGraph,
    sound: Option<SoundGraph>,
    sink: S,
}

impl<S: FrameSink> Filtered<S> {
    /// `sink` behind a graph of the video filters `spec`.
    pub fn new(spec: &str, sink: S) -> Self {
        Self { graph: FilterGraph::new(spec), sound: None, sink }
    }

    /// The same, the sound also through a graph of the sound filters `spec`.
    pub fn with_sound(mut self, spec: &str) -> Self {
        self.sound = Some(SoundGraph::new(spec));
        self
    }

    /// The sink.
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// The sink, the graphs dropped.
    pub fn into_sink(self) -> S {
        self.sink
    }

    /// Give every frame the video graph has ready to the sink.
    fn drain(&mut self) -> Result<(), FfmpegError> {
        while let Some(frame) = self.graph.pull()? {
            self.sink.video(&frame)?;
        }
        Ok(())
    }

    /// Give all the sound the sound graph has ready to the sink.
    fn drain_sound(&mut self) -> Result<(), FfmpegError> {
        let Some(graph) = self.sound.as_mut() else {
            return Ok(());
        };
        while let Some(sound) = graph.pull()? {
            self.sink.sound(&sound)?;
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
        match self.sound.as_mut() {
            Some(graph) => {
                graph.push(sound)?;
                self.drain_sound()
            }
            None => self.sink.sound(sound),
        }
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.sink.span(from, end)
    }

    fn skipped(&mut self, packet: &SkippedPacket) -> Result<(), FfmpegError> {
        self.sink.skipped(packet)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        self.graph.end()?;
        self.drain()?;
        if let Some(graph) = self.sound.as_mut() {
            graph.end()?;
        }
        self.drain_sound()?;
        self.sink.finish(pumped)
    }
}
