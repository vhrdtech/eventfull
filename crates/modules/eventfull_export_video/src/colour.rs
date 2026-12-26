//! RGBA to the planes H.264 codes and back: BT.709, limited range, colour at half the resolution each way.

/// The bytes of a pixel of RGBA.
pub(crate) const RGBA_BYTES: usize = 4;

/// A picture as H.264 codes it: brightness for each pixel, the two colours for every four.
#[derive(Debug, Clone)]
pub(crate) struct Planes {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) luma: Vec<u8>,
    pub(crate) blue: Vec<u8>,
    pub(crate) red: Vec<u8>,
}

impl Planes {
    /// A black picture; both sides are even.
    pub(crate) fn black(width: usize, height: usize) -> Self {
        let quarter = (width / 2) * (height / 2);
        Self {
            width,
            height,
            luma: vec![16; width * height],
            blue: vec![128; quarter],
            red: vec![128; quarter],
        }
    }

    /// Takes in `rgba`, rows from the top without gaps. The film has no transparency: the alpha is left out.
    pub(crate) fn fill(&mut self, rgba: &[u8]) {
        let row = self.width * RGBA_BYTES;
        let half = self.width / 2;
        let pairs = rgba.chunks_exact(row * 2);
        let lumas = self.luma.chunks_exact_mut(self.width * 2);
        let colours = self.blue.chunks_exact_mut(half).zip(self.red.chunks_exact_mut(half));
        for ((pair, luma), (blue, red)) in pairs.zip(lumas).zip(colours) {
            let (upper, lower) = pair.split_at(row);
            let (above, below) = luma.split_at_mut(self.width);
            brightness(upper, above);
            brightness(lower, below);
            let blocks = upper.as_chunks::<8>().0.iter().zip(lower.as_chunks::<8>().0);
            for ((blue, red), (upper, lower)) in blue.iter_mut().zip(red.iter_mut()).zip(blocks) {
                let [r, g, bl] = sums(upper, lower);
                // four pixels are summed, so two bits more are shifted out; 128 is the middle
                *blue = ((-6_596 * r - 22_188 * g + 28_784 * bl + (128 << 18) + (1 << 17)) >> 18) as u8;
                *red = ((28_784 * r - 26_145 * g - 2_639 * bl + (128 << 18) + (1 << 17)) >> 18) as u8;
            }
        }
    }
}

/// The red, the green and the blue of four pixels, two above two, each summed.
fn sums(upper: &[u8; 8], lower: &[u8; 8]) -> [i32; 3] {
    let [r0, g0, b0, _, r1, g1, b1, _] = upper.map(i32::from);
    let [r2, g2, b2, _, r3, g3, b3, _] = lower.map(i32::from);
    [r0 + r1 + r2 + r3, g0 + g1 + g2 + g3, b0 + b1 + b2 + b3]
}

/// The brightness of a row of pixels, 16 for black and 235 for white.
fn brightness(rgba: &[u8], luma: &mut [u8]) {
    for (luma, [r, g, b, _]) in luma.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let sum = 11_966 * u32::from(*r) + 40_254 * u32::from(*g) + 4_064 * u32::from(*b);
        *luma = ((sum + (16 << 16) + (1 << 15)) >> 16) as u8;
    }
}

/// A decoded picture as RGBA, rows from the top without gaps. A plane that is too short leaves black.
pub(crate) fn rgba(frame: &rusty_h264::YuvFrame) -> Vec<u8> {
    let half = frame.width / 2;
    let mut out = Vec::with_capacity(frame.width * frame.height * RGBA_BYTES);
    for y in 0..frame.height {
        for x in 0..frame.width {
            let luma = frame.y.get(y * frame.width + x).copied().unwrap_or(16);
            let at = (y / 2) * half + x / 2;
            let blue = frame.u.get(at).copied().unwrap_or(128);
            let red = frame.v.get(at).copied().unwrap_or(128);
            let bright = 76_309 * (i32::from(luma) - 16);
            let (blue, red) = (i32::from(blue) - 128, i32::from(red) - 128);
            let part = |sum: i32| ((bright + sum + (1 << 15)) >> 16).clamp(0, 255) as u8;
            out.extend([part(117_489 * red), part(-13_975 * blue - 34_925 * red), part(138_438 * blue), 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(colour: [u8; 3]) -> [u8; 3] {
        let [r, g, b] = colour;
        let mut planes = Planes::black(4, 2);
        planes.fill(&[r, g, b, 255].repeat(8));
        let frame = rusty_h264::YuvFrame {
            width: 4,
            height: 2,
            y: planes.luma,
            u: planes.blue,
            v: planes.red,
        };
        *rgba(&frame).first_chunk().expect("a pixel")
    }

    #[test]
    fn a_colour_comes_back_within_two_steps() {
        for colour in [
            [0, 0, 0],
            [255, 255, 255],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [18, 130, 77],
            [250, 200, 60],
        ] {
            let back = there_and_back(colour);
            let off = colour.iter().zip(back).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off <= Some(2), "{colour:?} came back as {back:?}");
        }
    }

    #[test]
    fn black_and_white_are_the_ends_of_the_limited_range() {
        let mut planes = Planes::black(2, 2);
        planes.fill(&[255; 16]);
        assert_eq!(planes.luma, [235; 4]);
        assert_eq!([planes.blue, planes.red].concat(), [128, 128], "white has no colour");
        let mut planes = Planes::black(2, 2);
        planes.fill(&[0; 16]);
        assert_eq!(planes.luma, [16; 4]);
    }
}
