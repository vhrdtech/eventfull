//! Samples of every type, with a gap.

use eventfull_export_host::{Source, SourceError};
use eventfull_export_module::api::{ChannelOwned, Clock, DataOwned, Ratio, ScalarOwned, ShapeOwned, Stored, TrackOwned, ValuesOwned};

use crate::table::fact;

/// Samples held in memory, given block by block.
#[derive(Debug, Clone)]
pub struct Clip {
    /// What they are.
    pub track: TrackOwned,
    /// The blocks not given yet.
    pub blocks: std::vec::IntoIter<DataOwned>,
}

impl Clip {
    /// `stored` samples of `channels` at `rate` frames a second, whose first frame is tick 0 of a clock of that rate. Each of
    /// `blocks` is the frames missing before it and its samples.
    pub fn new(channels: Vec<ChannelOwned>, stored: Stored, rate: u64, blocks: Vec<(u64, ValuesOwned)>) -> Self {
        let parts = channels.len().max(1) as u64;
        let missing: u64 = blocks.iter().map(|(missing, _)| missing).sum();
        let held: u64 = blocks.iter().map(|(_, values)| values.len() as u64 / parts).sum();
        let rate = Ratio { num: rate, den: 1 };
        let track = TrackOwned {
            name: "Clip".to_owned(),
            source: String::new(),
            clock: Clock { ticks_per_second: rate, start: 0, wall_zero: None },
            facts: Vec::new(),
            shape: ShapeOwned::Samples {
                channels,
                stored,
                rate,
                first: 0,
                frames: Some(missing + held),
                missing: Some(missing),
            },
        };
        let blocks: Vec<_> = blocks.into_iter().map(|(missing, values)| DataOwned::Samples { missing, values }).collect();
        Self { track, blocks: blocks.into_iter() }
    }
}

impl Source for Clip {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        Ok(self.blocks.next())
    }
}

/// Two channels of `stored` samples at 48 kHz with a date and facts: 3 frames, 5 missing, 2 frames. The first frame
/// holds the ends of the type's range, a float's a NaN and an infinity among the rest.
pub fn clip(stored: Stored) -> Clip {
    let (first, second) = values(stored);
    let channels = vec![channel("Left", "V"), channel("Right", "V")];
    let mut clip = Clip::new(channels, stored, 48_000, vec![(0, first), (5, second)]);
    clip.track.name = "Tone & \"gap\"".to_owned();
    clip.track.clock.wall_zero = Some(1_763_200_000_000_000_000);
    clip.track.facts = vec![
        fact("Artist", ScalarOwned::Text("Znahar".to_owned()), ""),
        fact("Gain", ScalarOwned::Int(-6), "dB"),
        fact("Note", ScalarOwned::NotRecorded, ""),
    ];
    clip
}

/// A channel with its unit, whose samples are its values; its description names it.
pub fn channel(name: &str, unit: &str) -> ChannelOwned {
    ChannelOwned {
        name: name.to_owned(),
        unit: unit.to_owned(),
        description: format!("The {name}."),
        scale: None,
    }
}

/// The ends of a signed 24-bit integer.
const I24_MIN: i32 = -(1 << 23);
const I24_MAX: i32 = (1 << 23) - 1;

/// The samples before the gap and behind it.
fn values(stored: Stored) -> (ValuesOwned, ValuesOwned) {
    match stored {
        Stored::I8 => (ValuesOwned::I8(vec![i8::MIN, i8::MAX, 0, -1, 1, 2]), ValuesOwned::I8(vec![3, 4, 5, 6])),
        Stored::U8 => (ValuesOwned::U8(vec![0, u8::MAX, 128, 127, 1, 2]), ValuesOwned::U8(vec![3, 4, 5, 6])),
        Stored::I16 => (ValuesOwned::I16(vec![i16::MIN, i16::MAX, 0, -1, 1, 2]), ValuesOwned::I16(vec![3, 4, 5, 6])),
        Stored::U16 => (ValuesOwned::U16(vec![0, u16::MAX, 32768, 32767, 1, 2]), ValuesOwned::U16(vec![3, 4, 5, 6])),
        Stored::I24 => (ValuesOwned::I32(vec![I24_MIN, I24_MAX, 0, -1, 1, 2]), ValuesOwned::I32(vec![3, 4, 5, 6])),
        Stored::I32 => (ValuesOwned::I32(vec![i32::MIN, i32::MAX, 0, -1, 1, 2]), ValuesOwned::I32(vec![3, 4, 5, 6])),
        Stored::U32 => (ValuesOwned::U32(vec![0, u32::MAX, 1 << 31, 7, 1, 2]), ValuesOwned::U32(vec![3, 4, 5, 6])),
        Stored::I64 => (ValuesOwned::I64(vec![i64::MIN, i64::MAX, 0, -1, 1, 2]), ValuesOwned::I64(vec![3, 4, 5, 6])),
        Stored::U64 => (ValuesOwned::U64(vec![0, u64::MAX, 1 << 63, 7, 1, 2]), ValuesOwned::U64(vec![3, 4, 5, 6])),
        Stored::F32 => (
            ValuesOwned::F32(vec![-1.0, 1.0, -0.0, f32::NAN, 0.1, f32::INFINITY]),
            ValuesOwned::F32(vec![0.3, 0.4, 0.5, f32::MIN_POSITIVE]),
        ),
        Stored::F64 => (
            ValuesOwned::F64(vec![-1.0, 1.0, -0.0, f64::NAN, 0.1, f64::INFINITY]),
            ValuesOwned::F64(vec![0.3, 0.4, 0.5, f64::MIN_POSITIVE]),
        ),
        Stored::Unknown(n) => (ValuesOwned::Unknown(n), ValuesOwned::Unknown(n)),
    }
}
