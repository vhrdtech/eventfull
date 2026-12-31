//! [TapePackets]: a run's packet tracks as FFmpeg's [`PacketSource`](ff::PacketSource), each packet a slice of
//! its mapped stream file.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::RunId;
use eventfull_ffmpeg as ff;
use eventfull_packets::{HeldBytes, NextPacket, PacketReader, PacketTrackError, ReadPacket, TrackIds, own_side_data};
use eventfull_store::Store;
use eventfull_time::{Tick, TickSpan, Ticks};

use super::params::from_owned;

/// A packet's bytes: a slice of the item that holds it, padding included.
struct Slice {
    bytes: HeldBytes,
    range: Range<usize>,
}

impl core::ops::Deref for Slice {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes.get(self.range.clone()).expect("a range checked when the slice was made")
    }
}

/// A run's packet tracks as a [`PacketSource`](ff::PacketSource): a [PacketReader] whose packets a decoder takes with no
/// copy of their bytes.
///
/// Each packet goes to the decoder as a [`PacketBytes`](ff::PacketBytes) over the slice of the mapping that holds
/// it, with the mapping's hold. Seeks, gaps and a run that is still written go as [PacketReader] tells.
#[derive(Debug)]
pub struct TapePackets {
    reader: PacketReader,
    streams: Vec<ff::StreamParams>,
}

impl TapePackets {
    /// The packet tracks `tracks` of run `run` of `store`, from their first packets ([PacketReader::open]).
    pub fn open(store: Arc<Store>, run: RunId, tracks: &[TrackIds]) -> Result<Self, PacketTrackError> {
        Self::over(PacketReader::open(store, run, tracks)?)
    }

    /// The tracks `reader` reads.
    pub(crate) fn over(reader: PacketReader) -> Result<Self, PacketTrackError> {
        let streams = reader.streams().iter().cloned().map(from_owned).collect::<Result<_, _>>()?;
        Ok(Self { reader, streams })
    }

    /// The stretches each track recorded nothing over, by stream index, as the store said at the last refresh.
    pub fn gaps(&self) -> Vec<(usize, TickSpan)> {
        self.reader.gaps().into_iter().map(|(stream, gap)| (stream as usize, gap)).collect()
    }
}

/// The packet `p` as a decoder takes it.
fn held(p: ReadPacket) -> Result<ff::HeldPacket, PacketTrackError> {
    let ReadPacket { stream, item } = p;
    let packet = item.packet()?;
    let padded = packet.padded.as_slice();
    let at = (padded.as_ptr() as usize)
        .checked_sub(item.bytes.as_ptr() as usize)
        .expect("the packet's bytes lie in its item");
    let range = at..at + padded.len();
    let (pts, dts, duration, keyframe) = (packet.pts, packet.dts, packet.duration, packet.keyframe);
    let side_data = own_side_data(&packet.side_data)?.into_iter().map(|d| (d.kind, d.bytes)).collect();
    let bytes = ff::PacketBytes::new(Slice { bytes: item.bytes, range }).map_err(|e| PacketTrackError::Bytes(Box::new(e)))?;
    Ok(ff::HeldPacket {
        stream: stream as usize,
        bytes,
        pts,
        dts,
        duration,
        keyframe,
        side_data,
    })
}

impl ff::PacketSource for TapePackets {
    fn streams(&self) -> &[ff::StreamParams] {
        &self.streams
    }

    fn origin_ns(&self) -> i128 {
        self.reader.origin_ns()
    }

    fn length(&self) -> Option<Ticks> {
        self.reader.length()
    }

    fn seek(&mut self, at: Tick) -> Result<(), ff::SourceError> {
        Ok(self.reader.seek(at)?)
    }

    fn next(&mut self) -> Result<ff::Next, ff::SourceError> {
        Ok(match self.reader.next()? {
            NextPacket::Packet(p) => ff::Next::Packet(held(p)?),
            NextPacket::Params(p) => ff::Next::Params(from_owned(p)?),
            NextPacket::Pending => ff::Next::Pending,
            NextPacket::End => ff::Next::End,
        })
    }

    fn wait(&mut self, max: Duration) -> Result<(), ff::SourceError> {
        Ok(self.reader.wait(max)?)
    }

    fn name(&self) -> String {
        format!("the packet tracks of run {:?}", self.reader.run())
    }
}
