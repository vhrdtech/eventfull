//! A synthetic video frame (TL-38): colour bars, a box that moves with the frame number and the number in binary, as
//! I420 planes in BT.709 limited range.
//!
//! The same frame number and size always give the same bytes, at any size, so a thumbnail is the full frame made
//! smaller. The box crosses the picture in [BOX_PERIOD_FRAMES] frames, so motion shows at any rate.

/// Frames the moving box takes to cross the picture.
pub const BOX_PERIOD_FRAMES: u64 = 60;
/// Bits of the frame number drawn along the bottom, lowest on the right.
pub const COUNTER_BITS: u32 = 12;

/// The bars, left to right, as RGB at 75 %: white, yellow, cyan, green, magenta, red, blue.
const BARS: [[f64; 3]; 7] = [
    [0.75, 0.75, 0.75],
    [0.75, 0.75, 0.0],
    [0.0, 0.75, 0.75],
    [0.0, 0.75, 0.0],
    [0.75, 0.0, 0.75],
    [0.75, 0.0, 0.0],
    [0.0, 0.0, 0.75],
];

/// An I420 frame: Y at full size, U and V at half size rounded up, each plane packed (stride = width).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I420 {
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// Luma, `width × height`.
    pub y: Vec<u8>,
    /// Cb, `⌈width/2⌉ × ⌈height/2⌉`.
    pub u: Vec<u8>,
    /// Cr, as `u`.
    pub v: Vec<u8>,
}

/// BT.709 limited range of an RGB colour in 0..1.
pub fn yuv709(rgb: [f64; 3]) -> [u8; 3] {
    let [r, g, b] = rgb;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let cb = (b - y) / 1.8556;
    let cr = (r - y) / 1.5748;
    let q = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    [q(16.0 + 219.0 * y), q(128.0 + 224.0 * cb), q(128.0 + 224.0 * cr)]
}

/// The RGB at pixel `x, y` of frame `n` at `width × height`.
pub fn rgb_at(n: u64, (width, height): (u32, u32), (x, y): (u32, u32)) -> [f64; 3] {
    let (w, h) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (x, y) = (u64::from(x), u64::from(y));
    // the counter's band: the bottom eighth
    if y * 8 >= h * 7 {
        let bit = (COUNTER_BITS as u64 - 1).saturating_sub(x * u64::from(COUNTER_BITS) / w);
        let on = (n >> bit) & 1 == 1;
        return if on { [1.0; 3] } else { [0.0; 3] };
    }
    // the box: a sixth of the picture wide, across its middle third
    let box_w = (w / 6).max(1);
    let box_x = (n % BOX_PERIOD_FRAMES) * (w - box_w.min(w)) / BOX_PERIOD_FRAMES.max(1);
    if (h / 3..2 * h / 3).contains(&y) && (box_x..box_x + box_w).contains(&x) {
        return [1.0; 3];
    }
    let bar = (x * BARS.len() as u64 / w) as usize;
    BARS.get(bar).copied().unwrap_or([0.0; 3])
}

/// Frame `n` at `width × height` (each at least 1).
pub fn frame(n: u64, width: u32, height: u32) -> I420 {
    let (width, height) = (width.max(1), height.max(1));
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    let mut y = Vec::with_capacity(width as usize * height as usize);
    for py in 0..height {
        for px in 0..width {
            y.push(yuv709(rgb_at(n, (width, height), (px, py)))[0]);
        }
    }
    let mut u = Vec::with_capacity(cw as usize * ch as usize);
    let mut v = Vec::with_capacity(cw as usize * ch as usize);
    for cy in 0..ch {
        for cx in 0..cw {
            // the mean of the 2 × 2 pixels the chroma sample covers
            let mut sum = [0.0; 3];
            let mut count = 0.0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (px, py) = (cx * 2 + dx, cy * 2 + dy);
                if px < width && py < height {
                    let c = rgb_at(n, (width, height), (px, py));
                    for (s, c) in sum.iter_mut().zip(c) {
                        *s += c;
                    }
                    count += 1.0;
                }
            }
            let [_, cb, cr] = yuv709(sum.map(|s| s / count));
            u.push(cb);
            v.push(cr);
        }
    }
    I420 { width, height, y, u, v }
}

#[cfg(test)]
mod tests {
    use super::{BOX_PERIOD_FRAMES, frame, yuv709};

    #[test]
    fn white_and_black_sit_at_the_ends_of_limited_range() {
        assert_eq!(yuv709([1.0; 3]), [235, 128, 128]);
        assert_eq!(yuv709([0.0; 3]), [16, 128, 128]);
    }

    #[test]
    fn frames_differ_by_number_and_repeat_by_size() {
        let a = frame(3, 64, 36);
        assert_eq!((a.y.len(), a.u.len(), a.v.len()), (64 * 36, 32 * 18, 32 * 18));
        assert_eq!(a, frame(3, 64, 36));
        assert_ne!(a.y, frame(4, 64, 36).y, "the box moves and the counter counts");
        let odd = frame(BOX_PERIOD_FRAMES, 5, 3);
        assert_eq!((odd.u.len(), odd.v.len()), (3 * 2, 3 * 2), "chroma rounds up");
    }
}
