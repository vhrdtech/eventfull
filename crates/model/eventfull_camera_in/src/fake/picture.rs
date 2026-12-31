//! The fake camera's pictures: a counter and a lamp, as a JPEG any decoder reads or as raw YUYV.
//!
//! The upper half holds the frame's number in 32 cells side by side, the highest bit first, white for 1. The lower half
//! is white while the lamp is on. Everything is gray.

use exact_units::units::{Item, Pixel};
use exact_units::{Bytes, Count, Index};

use crate::format::{Format, FourCc};

/// Luma of a white cell.
const WHITE: u8 = 235;

/// Luma of a black cell.
const BLACK: u8 = 16;

/// Luma a cell counts as white from.
const HALF: u8 = 128;

/// Cells of the number: its bits.
const CELLS: u32 = 32;

/// A JPEG block's side.
const BLOCK: u32 = 8;

/// What a fake camera's picture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// The frame's number, as the camera counts.
    pub counter: Index<Item, u32>,
    /// Whether the lamp was on.
    pub lit: bool,
}

impl Reading {
    /// Reads a decoded picture of `width` × `height` whose luma at column x and row y `luma` gives.
    pub fn of_luma(width: Count<Pixel, u32>, height: Count<Pixel, u32>, luma: impl Fn(u32, u32) -> u8) -> Self {
        let (width, height) = (width.get(), height.get());
        let counter = (0..CELLS).fold(0, |bits: u32, cell| {
            let x = middle(cell, width);
            bits << 1 | u32::from(luma(x, height / 4) >= HALF)
        });
        Self {
            counter: Index::new(counter),
            lit: luma(width / 2, height / 4 * 3) >= HALF,
        }
    }

    /// The luma at column `x` and row `y` of a picture of `width` × `height`.
    fn luma(self, x: u32, y: u32, width: u32, height: u32) -> u8 {
        let white = if y < height / 2 {
            let cell = u64::from(x) * u64::from(CELLS) / u64::from(width.max(1));
            self.counter.get() << cell >> (CELLS - 1) == 1
        } else {
            self.lit
        };
        if white { WHITE } else { BLACK }
    }
}

/// The middle column of cell `cell` in a picture `width` wide.
fn middle(cell: u32, width: u32) -> u32 {
    let twice = (u64::from(cell) * 2 + 1) * u64::from(width) / u64::from(CELLS * 2);
    u32::try_from(twice).unwrap_or(0)
}

/// The picture that shows `reading`, as a frame of `format`: a JPEG, or YUYV for that format.
pub(super) fn picture(reading: Reading, format: &Format) -> Vec<u8> {
    let (width, height) = (format.width.get(), format.height.get());
    if format.pixels == FourCc::YUYV {
        let row = |y| (0..width).flat_map(move |x| [reading.luma(x, y, width, height), HALF]);
        return (0..height).flat_map(row).collect();
    }
    jpeg(reading, width, height)
}

/// Reads what a frame of `format` from a fake camera shows, without a decoder: a JPEG carries it in a comment too.
/// `None` for a frame that is none of its pictures, or cut before its content.
pub fn read_picture(format: &Format, bytes: &[u8]) -> Option<Reading> {
    if format.pixels == FourCc::YUYV {
        let stride = format.stride.unwrap_or(Bytes::new(0)).get();
        let whole = format.pixels.raw_bytes(Bytes::new(stride), format.height)?;
        if (bytes.len() as u64) < whole.get() {
            return None;
        }
        let at = |x: u32, y: u32| {
            let place = u64::from(y) * u64::from(stride) + u64::from(x) * 2;
            usize::try_from(place).ok().and_then(|place| bytes.get(place)).copied().unwrap_or(0)
        };
        return Some(Reading::of_luma(format.width, format.height, at));
    }
    let rest = bytes.strip_prefix(&COMMENT_HEAD)?;
    let (counter, rest) = rest.split_first_chunk::<4>()?;
    Some(Reading {
        counter: Index::new(u32::from_be_bytes(*counter)),
        lit: rest.first()? == &1,
    })
}

/// A JPEG's start, then a comment of nine bytes: a name, the counter and the lamp.
const COMMENT_HEAD: [u8; 10] = [0xff, 0xd8, 0xff, 0xfe, 0, 11, b'f', b'a', b'k', b'e'];

/// The quantisation table's one step: it makes a block's coded value its luma less 128.
const QUANT: u8 = 8;

/// The standard luminance table of the DC differences: how many codes of each length, then the categories in order.
const DC_COUNTS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];

/// The code and its length of each category of a DC difference up to 8, by [DC_COUNTS].
const DC_CODES: [(u32, u32); 9] = [
    (0b00, 2),
    (0b010, 3),
    (0b011, 3),
    (0b100, 3),
    (0b101, 3),
    (0b110, 3),
    (0b1110, 4),
    (0b1_1110, 5),
    (0b11_1110, 6),
];

/// A gray baseline JPEG of one brightness a block.
fn jpeg(reading: Reading, width: u32, height: u32) -> Vec<u8> {
    let mut out = COMMENT_HEAD.to_vec();
    out.extend_from_slice(&reading.counter.get().to_be_bytes());
    out.push(u8::from(reading.lit));
    // the quantisation table 0
    out.extend_from_slice(&[0xff, 0xdb, 0, 67, 0]);
    out.extend_from_slice(&[QUANT; 64]);
    // the frame: baseline, 8 bits, one component
    out.extend_from_slice(&[0xff, 0xc0, 0, 11, 8]);
    for side in [height, width] {
        let side = u16::try_from(side).unwrap_or(u16::MAX);
        out.extend_from_slice(&side.to_be_bytes());
    }
    out.extend_from_slice(&[1, 1, 0x11, 0]);
    // the DC table 0
    out.extend_from_slice(&[0xff, 0xc4, 0, 31, 0]);
    out.extend_from_slice(&DC_COUNTS);
    out.extend(0..12);
    // the AC table 0: one code, the end of the block, as the bit 0
    out.extend_from_slice(&[0xff, 0xc4, 0, 20, 0x10, 1]);
    out.extend_from_slice(&[0; 16]);
    // the scan
    out.extend_from_slice(&[0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    let mut bits = Bits { out, held: 0, count: 0 };
    let mut before = 0;
    for row in 0..height.div_ceil(BLOCK) {
        for column in 0..width.div_ceil(BLOCK) {
            let luma = reading.luma(column * BLOCK + BLOCK / 2, row * BLOCK + BLOCK / 2, width, height);
            let level = i32::from(luma) - 128;
            bits.block(level - before);
            before = level;
        }
    }
    bits.end()
}

/// Bits into bytes, a zero byte after each 0xff.
struct Bits {
    out: Vec<u8>,
    held: u32,
    count: u32,
}

impl Bits {
    /// Writes a block whose DC value differs by `difference` from the block before, and which has nothing else.
    fn block(&mut self, difference: i32) {
        let size = difference.unsigned_abs();
        let category = size.bit_width();
        let (code, length) = DC_CODES.get(category as usize).copied().expect("two lumas differ by less than 256");
        self.put(code, length);
        // a negative difference is written as its size's complement
        let low = if difference < 0 { (1 << category) - 1 - size } else { size };
        self.put(low, category);
        self.put(0, 1);
    }

    fn put(&mut self, bits: u32, count: u32) {
        self.held = self.held << count | bits;
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8; // the low byte, on purpose: the rest is written already
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0);
            }
        }
    }

    /// Fills the last byte with ones and ends the picture.
    fn end(mut self) -> Vec<u8> {
        self.put(0x7f, 7);
        self.out.extend_from_slice(&[0xff, 0xd9]);
        self.out
    }
}
