//! A remux: the file's video and audio copied packet by packet into another file, never re-encoded.

use std::path::Path;

use ffmpeg_next::{Packet, Rational, codec, encoder, format};

use crate::error::{FfmpegError, ff};
use crate::held::share;
use crate::pump::{PacketSink, Pump, SourcePacket};

/// The pump's file's best video and audio stream copied into a file whose extension names the container.
pub struct Remux {
    output: format::context::Output,
    /// For each stream of the file, its stream in the output and its time base; none for a stream not copied.
    map: Vec<Option<(usize, Rational)>>,
    scratch: Packet,
    finished: bool,
}

impl Remux {
    /// A remux of `pump`'s file into `path`; the header is written now.
    pub fn create(path: &Path, pump: &Pump) -> Result<Self, FfmpegError> {
        let input = pump.input();
        let kept = [input.video, input.audio];
        let mut output = format::output(path).map_err(ff("create the remux"))?;
        let mut map = vec![None; input.stream_count()];
        for index in (0..input.stream_count()).filter(|i| kept.contains(&Some(*i))) {
            let Some(params) = input.parameters(index) else {
                continue;
            };
            let mut out = output.add_stream(encoder::find(codec::Id::None)).map_err(ff("add a stream to the remux"))?;
            out.set_parameters(params);
            if let Some(slot) = map.get_mut(index) {
                *slot = Some((out.index(), input.time_base(index)));
            }
        }
        output.write_header().map_err(ff("write the remux's header"))?;
        Ok(Self { output, map, scratch: Packet::empty(), finished: false })
    }
}

impl PacketSink for Remux {
    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let Some(Some((stream, itb))) = self.map.get(packet.stream()).copied() else {
            return Ok(());
        };
        let otb = self.output.stream(stream).map_or(itb, |s| s.time_base());
        self.scratch = share(packet.packet)?;
        self.scratch.rescale_ts(itb, otb);
        self.scratch.set_position(-1);
        self.scratch.set_stream(stream);
        self.scratch.write_interleaved(&mut self.output).map_err(ff("write the remux"))
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        self.output.write_trailer().map_err(ff("finish the remux"))
    }
}
