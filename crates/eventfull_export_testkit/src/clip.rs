//! Samples of every type, with a gap.

use eventfull_export_host::{Block, Kind, SampleHead, SampleType, SampleValues, Samples, SourceError, Value};
use exact_units::Ratio64;

use crate::table::{column, fact};

/// Samples held in memory, given block by block.
#[derive(Debug, Clone)]
pub struct Clip {
    /// What they are.
    pub head: SampleHead,
    /// The blocks not given yet.
    pub blocks: std::vec::IntoIter<Block>,
}

impl Clip {
    /// `blocks` under `head`, whose frames and missing frames are counted from them.
    pub fn new(mut head: SampleHead, blocks: Vec<Block>) -> Self {
        let channels = head.channels.len().max(1) as u64;
        let missing: u64 = blocks.iter().map(|b| b.missing).sum();
        let held: u64 = blocks.iter().map(|b| b.values.len() as u64 / channels).sum();
        head.missing = Some(missing);
        head.frames = Some(missing + held);
        Self { head, blocks: blocks.into_iter() }
    }
}

impl Samples for Clip {
    fn head(&self) -> &SampleHead {
        &self.head
    }

    fn next(&mut self) -> Result<Option<Block>, SourceError> {
        Ok(self.blocks.next())
    }
}

/// Two channels of `stored` samples at 48 kHz with a date and facts: 3 frames, 5 missing, 2 frames. The first frame
/// holds the ends of the type's range, a float's a NaN and an infinity among the rest.
///
/// # Panics
///
/// Never: its rate is a constant.
pub fn clip(stored: SampleType) -> Clip {
    let kind = kind(stored);
    let head = SampleHead {
        title: "Tone & \"gap\"".to_owned(),
        channels: vec![column("Left", "V", kind), column("Right", "V", kind)],
        stored,
        rate: Ratio64::int(48_000).expect("a whole rate"),
        wall_zero: Some(1_763_200_000_000_000_000),
        frames: None,
        missing: None,
        facts: vec![
            fact("Artist", Value::Text("Znahar".to_owned()), ""),
            fact("Gain", Value::Int(-6), "dB"),
            fact("Note", Value::NotRecorded, ""),
        ],
    };
    let (first, second) = values(stored);
    Clip::new(head, vec![Block { missing: 0, values: first }, Block { missing: 5, values: second }])
}

/// What a column of `stored` samples holds.
fn kind(stored: SampleType) -> Kind {
    let (min, max) = match stored {
        SampleType::I8 => (i128::from(i8::MIN), i128::from(i8::MAX)),
        SampleType::U8 => (0, i128::from(u8::MAX)),
        SampleType::I16 => (i128::from(i16::MIN), i128::from(i16::MAX)),
        SampleType::U16 => (0, i128::from(u16::MAX)),
        SampleType::I24 => (i128::from(I24_MIN), i128::from(I24_MAX)),
        SampleType::I32 => (i128::from(i32::MIN), i128::from(i32::MAX)),
        SampleType::U32 => (0, i128::from(u32::MAX)),
        SampleType::I64 => (i128::from(i64::MIN), i128::from(i64::MAX)),
        SampleType::U64 => (0, i128::from(u64::MAX)),
        SampleType::F32 => return Kind::F32,
        SampleType::F64 => return Kind::F64,
    };
    Kind::Int { min, max }
}

/// The ends of a signed 24-bit integer.
const I24_MIN: i32 = -(1 << 23);
const I24_MAX: i32 = (1 << 23) - 1;

/// The samples before the gap and behind it.
fn values(stored: SampleType) -> (SampleValues, SampleValues) {
    match stored {
        SampleType::I8 => (SampleValues::I8(vec![i8::MIN, i8::MAX, 0, -1, 1, 2]), SampleValues::I8(vec![3, 4, 5, 6])),
        SampleType::U8 => (SampleValues::U8(vec![0, u8::MAX, 128, 127, 1, 2]), SampleValues::U8(vec![3, 4, 5, 6])),
        SampleType::I16 => (SampleValues::I16(vec![i16::MIN, i16::MAX, 0, -1, 1, 2]), SampleValues::I16(vec![3, 4, 5, 6])),
        SampleType::U16 => (SampleValues::U16(vec![0, u16::MAX, 32768, 32767, 1, 2]), SampleValues::U16(vec![3, 4, 5, 6])),
        SampleType::I24 => (SampleValues::I32(vec![I24_MIN, I24_MAX, 0, -1, 1, 2]), SampleValues::I32(vec![3, 4, 5, 6])),
        SampleType::I32 => (SampleValues::I32(vec![i32::MIN, i32::MAX, 0, -1, 1, 2]), SampleValues::I32(vec![3, 4, 5, 6])),
        SampleType::U32 => (SampleValues::U32(vec![0, u32::MAX, 1 << 31, 7, 1, 2]), SampleValues::U32(vec![3, 4, 5, 6])),
        SampleType::I64 => (SampleValues::I64(vec![i64::MIN, i64::MAX, 0, -1, 1, 2]), SampleValues::I64(vec![3, 4, 5, 6])),
        SampleType::U64 => (SampleValues::U64(vec![0, u64::MAX, 1 << 63, 7, 1, 2]), SampleValues::U64(vec![3, 4, 5, 6])),
        SampleType::F32 => (
            SampleValues::F32(vec![-1.0, 1.0, -0.0, f32::NAN, 0.1, f32::INFINITY]),
            SampleValues::F32(vec![0.3, 0.4, 0.5, f32::MIN_POSITIVE]),
        ),
        SampleType::F64 => (
            SampleValues::F64(vec![-1.0, 1.0, -0.0, f64::NAN, 0.1, f64::INFINITY]),
            SampleValues::F64(vec![0.3, 0.4, 0.5, f64::MIN_POSITIVE]),
        ),
    }
}
