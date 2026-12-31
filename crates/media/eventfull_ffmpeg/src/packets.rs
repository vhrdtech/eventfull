//! Errors of packet tracks as FFmpeg's (feature `packets`): the crate `eventfull_packets_ffmpeg` cannot say it, as neither
//! type is its own.

use eventfull_packets::PacketTrackError;

use crate::FfmpegError;

impl From<PacketTrackError> for FfmpegError {
    fn from(e: PacketTrackError) -> Self {
        Self::Sink(Box::new(e))
    }
}
