//! Samples.

use eventfull_export_module::api::{Scale, ShapeOwned, Stored, ValuesOwned};
use eventfull_export_testkit::{channel, clip, samples};
use mdf4_rs::DecodedValue;

use crate::{assert_values, float, read};

#[expect(clippy::unnecessary_wraps, reason = "compared with values that may be not recorded")]
fn signed(n: i64) -> Option<DecodedValue> {
    Some(DecodedValue::SignedInteger(n))
}

#[test]
fn the_ends_of_a_gap_are_marked() {
    let mdf = read("gap", clip(Stored::I16));
    let groups = mdf.channel_groups();
    assert_eq!(groups[0].name().unwrap().unwrap(), "Tone & \"gap\"");
    let channels = groups[0].channels();
    let step = 1.0 / 48_000.0;
    // frames 3 to 7 are missing
    assert_values(&channels[0], &[0.0, 1.0, 2.0, 3.0, 7.0, 8.0, 9.0].map(|frame| float(frame * step)));
    let left = [signed(i16::MIN.into()), signed(0), signed(1), None, None, signed(3), signed(5)];
    assert_values(&channels[1], &left);
    let right = [signed(i16::MAX.into()), signed(-1), signed(2), None, None, signed(4), signed(6)];
    assert_values(&channels[2], &right);
    assert_eq!(channels[1].unit().unwrap().unwrap(), "V");
}

#[test]
fn numbers_keep_their_own_width() {
    let ends = |stored| {
        let mdf = read(&format!("clip_{stored:?}"), clip(stored));
        let channels = mdf.channel_groups()[0].channels();
        let first = |n: usize| channels[n].values().unwrap()[0].clone();
        (channels[1].block().bit_count, first(1), first(2))
    };
    let unsigned = |n| Some(DecodedValue::UnsignedInteger(n));
    assert_eq!(ends(Stored::I8), (8, signed(-128), signed(127)));
    assert_eq!(ends(Stored::U16), (16, unsigned(0), unsigned(0xffff)));
    assert_eq!(ends(Stored::I24), (24, signed(-(1 << 23)), signed((1 << 23) - 1)));
    assert_eq!(ends(Stored::I64), (64, signed(i64::MIN), signed(i64::MAX)));
    assert_eq!(ends(Stored::U64), (64, unsigned(0), unsigned(u64::MAX)));
    assert_eq!(ends(Stored::F32), (32, float(-1.0), float(1.0)));
}

#[test]
fn a_scale_is_the_conversion_of_the_stored_numbers() {
    let mut volts = channel("Voltage", "V");
    volts.scale = Some(Scale { factor_num: 1, factor_den: 4, offset_num: -1, offset_den: 2 });
    let clip = samples(vec![volts], Stored::I16, 1000, vec![(0, ValuesOwned::I16(vec![-4, 0, 7, i16::MAX]))]);
    assert!(matches!(clip.track.shape, ShapeOwned::Samples { missing: Some(0), .. }));
    let mdf = read("scale", clip);
    let channels = mdf.channel_groups()[0].channels();
    assert_eq!(channels[1].block().bit_count, 16);
    assert_eq!(channels[1].block().flags, 0, "no frame is missing, so none can be marked");
    assert_values(&channels[1], &[-1.5, -0.5, 1.25, 8191.25].map(float));
}

/// More records than one block holds, so the blocks are listed.
#[test]
fn long_samples_are_read_back_from_many_blocks() {
    let values: Vec<i16> = (i16::MIN..=i16::MAX).cycle().take(300_000).collect();
    let blocks = values.chunks(100_000).map(|values| (0, ValuesOwned::I16(values.to_vec()))).collect();
    let mdf = read("long", samples(vec![channel("Left", "V")], Stored::I16, 1, blocks));
    let channels = mdf.channel_groups()[0].channels();
    let got = channels[1].values().unwrap();
    assert!(got.into_iter().eq(values.iter().map(|value| signed((*value).into()))), "another sample");
    let times = channels[0].values().unwrap();
    assert!(times.into_iter().eq((0..300_000).map(|frame| float(f64::from(frame)))), "another time");
}
