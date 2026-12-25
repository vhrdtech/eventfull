//! A remux: the file's video and audio copied packet by packet into another file, never re-encoded.

use std::path::Path;

use super::packet_mux::PacketMux;
use crate::error::FfmpegError;
use crate::held::share;
use crate::params::StreamParams;
use crate::pump::{PacketKind, PacketSink, Pump, SourcePacket};

/// The pump's file's best video and audio stream copied into a file whose extension names the container.
///
/// Timestamps are kept. A [`PacketMux`] writes it: a change of a stream's parameters that the container cannot hold,
/// and timestamps that go back, are refused, naming the packet.
pub struct Remux {
    mux: PacketMux,
}

impl Remux {
    /// A remux of `pump`'s file into `path`; the header is written now.
    pub fn create(path: &Path, pump: &Pump) -> Result<Self, FfmpegError> {
        let streams: Vec<StreamParams> = pump
            .streams()
            .filter(|p| matches!(p.kind, PacketKind::Video | PacketKind::Sound))
            .cloned()
            .collect();
        Ok(Self { mux: PacketMux::create(path, &streams, 0)? })
    }
}

impl PacketSink for Remux {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        if self.mux.holds(params.index) {
            self.mux.params(params)
        } else {
            Ok(())
        }
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        if !self.mux.holds(packet.stream()) {
            return Ok(());
        }
        self.mux.write(share(packet.packet)?)
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.mux.finish()
    }
}
