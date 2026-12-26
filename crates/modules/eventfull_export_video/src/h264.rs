//! The coder of the pictures. One trait hides it, so another one can take its place.

use rusty_h264::{EncoderConfig, Preset, Profile, YuvPlanes};

use crate::VideoError;
use crate::colour::Planes;

/// The most pixels of a frame: 3840 x 2160, upright or flat.
pub const PIXELS_MAX: u32 = 3840 * 2160;

/// The longest side of a frame, in pixels.
pub const SIDE_MAX: u32 = 4096;

/// How coarse the picture is coded, 0 to 51. At 22 thin lines and text stay sharp.
const COARSENESS: u8 = 22;

/// Frames without a key frame where nobody asks for one: the film asks long before.
const KEYLESS_MAX: u32 = 100_000;

/// The side of a macroblock, in pixels.
const BLOCK: u32 = 16;

/// The levels of H.264 (table A-1): the number, the macroblocks of a frame and those of a second.
const LEVELS: [(u8, u32, u32); 9] = [
    (30, 1_620, 40_500),
    (31, 3_600, 108_000),
    (32, 5_120, 216_000),
    (40, 8_192, 245_760),
    (42, 8_704, 522_240),
    (50, 22_080, 589_824),
    (51, 36_864, 983_040),
    (52, 36_864, 2_073_600),
    (60, 139_264, 4_177_920),
];

/// Codes pictures one after another; each call gives the bytes of its picture, with start codes.
pub(crate) trait PictureCoder: Send {
    /// Codes `planes`, so that a player can start there if `key`.
    fn code(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, VideoError>;
}

/// `rusty_h264` at its fastest setting, which was also the smallest on moving lines (README.md).
struct Rusty(rusty_h264::Encoder);

/// A coder for frames of `width` x `height`, at most `rate` a second.
pub(crate) fn coder(width: u32, height: u32, rate: u32) -> Result<Box<dyn PictureCoder>, VideoError> {
    let mut config = EncoderConfig::new(width as usize, height as usize);
    // Main and no B-frames: what the phones of the chat programs play
    config.profile = Profile::Main;
    config.transform_8x8 = false;
    config.bframes = 0;
    config.preset = Preset::Fast;
    config.level_idc = level(width, height, rate);
    config.qp = COARSENESS;
    config.gop_size = KEYLESS_MAX;
    config.framerate = rate as f32;
    config.num_ref_frames = 1;
    // each picture comes out as it goes in
    config.lookahead = 0;
    config.mbtree = false;
    config.scenecut = 0;
    let encoder = rusty_h264::Encoder::new(config).map_err(VideoError::Code)?;
    Ok(Box::new(Rusty(encoder)))
}

impl PictureCoder for Rusty {
    fn code(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, VideoError> {
        if key {
            self.0.request_keyframe();
        }
        let view = YuvPlanes {
            width: planes.width,
            height: planes.height,
            y: &planes.luma,
            u: &planes.blue,
            v: &planes.red,
            stride_y: planes.width,
            stride_c: planes.width / 2,
        };
        self.0.encode_planes(&view).map_err(VideoError::Code)
    }
}

/// The lowest level that takes such frames, the highest where none does.
fn level(width: u32, height: u32, rate: u32) -> u8 {
    let blocks = width.div_ceil(BLOCK) * height.div_ceil(BLOCK);
    let fits = |(_, frame, second): &&(u8, u32, u32)| blocks <= *frame && blocks.saturating_mul(rate) <= *second;
    LEVELS.iter().find(fits).or(LEVELS.last()).map_or(60, |(level, ..)| *level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_is_the_lowest_that_fits() {
        assert_eq!(level(640, 480, 30), 30);
        assert_eq!(level(1920, 1080, 30), 40);
        assert_eq!(level(1920, 1080, 60), 42);
        assert_eq!(level(3840, 2160, 30), 51);
        assert_eq!(level(3840, 2160, 60), 52);
    }
}
