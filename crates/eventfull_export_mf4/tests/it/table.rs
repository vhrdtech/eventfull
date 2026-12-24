//! Tables.

use eventfull_export_module::Cell;
use eventfull_export_module::api::{Kind, LossKind, Place};
use eventfull_export_testkit::{Recorded, Table, column, every_kind};
use mdf4_rs::DecodedValue;

use crate::{assert_values, float, read, told};

/// The type of a channel that is the time axis.
const MASTER: u8 = 2;
/// The flag of a channel with an invalidation bit.
const HAS_MARK: u32 = 1 << 1;

#[expect(clippy::unnecessary_wraps, reason = "compared with values that may be not recorded")]
fn whole(n: u64) -> Option<DecodedValue> {
    Some(DecodedValue::UnsignedInteger(n))
}

#[expect(clippy::unnecessary_wraps, reason = "compared with values that may be not recorded")]
fn text(text: &str) -> Option<DecodedValue> {
    Some(DecodedValue::String(text.to_owned()))
}

#[expect(clippy::unnecessary_wraps, reason = "compared with values that may be not recorded")]
fn bytes(bytes: &[u8]) -> Option<DecodedValue> {
    Some(DecodedValue::ByteArray(bytes.to_vec()))
}

#[test]
fn a_column_of_every_kind_is_read_back() {
    let mdf = read("every_kind", Recorded::of(every_kind()));
    let groups = mdf.channel_groups();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].name().unwrap().unwrap(), "Table");
    let channels = groups[0].channels();
    let named: Vec<_> = channels
        .iter()
        .map(|c| (c.name().unwrap().unwrap(), c.unit().unwrap().unwrap_or_default()))
        .collect();
    let want = [
        ("Time", "s"),
        ("Frame", ""),
        ("Voltage", "V"),
        ("Step", "Hz"),
        ("Level", "dBFS"),
        ("Mean", ""),
        ("Ack", ""),
        ("Note", ""),
        ("Data", ""),
    ];
    assert_eq!(named, want.map(|(name, unit)| (name.to_owned(), unit.to_owned())));
    assert_eq!(channels[2].comment().unwrap().unwrap(), "The Voltage.");

    assert_values(&channels[0], &[float(0.0), float(250_001.0 * 1e-6), float(1_000_000.0 * 1e-6), None, None]);
    assert_values(&channels[1], &[whole(1), whole(u64::MAX), None, None, None]);
    assert_values(&channels[2], &["3.300", "-12345678901234.567890", "", "", ""].map(text));
    assert_values(&channels[3], &[float(11.718_75), float(1.0 / 3.0), None, None, None]);
    let level = [float(f64::from(-60.1_f32)), float(f64::NEG_INFINITY), None, float(f64::NAN), None];
    assert_values(&channels[4], &level);
    assert_values(&channels[5], &[float(0.1), float(5e-324), None, float(-0.0), None]);
    assert_values(&channels[6], &[whole(1), whole(0), None, None, None]);
    assert_values(&channels[7], &["plain", "=SUM(A1;\"B, C\")\nnext", "", "n/a", ""].map(text));
    assert_values(&channels[8], &[&[0x0a, 0xff][..], &[], &[], &[], &[]].map(bytes));
}

/// The other reader does not apply the bits of texts, so they are read from the records here.
#[test]
fn a_text_not_recorded_is_marked_and_an_empty_one_is_not() {
    let mdf = read("marked_text", Recorded::of(every_kind()));
    let groups = mdf.channel_groups();
    let group = groups[0].raw_channel_group();
    let note = groups[0].channels()[7].block().clone();
    assert_eq!(note.flags & HAS_MARK, HAS_MARK);
    let (width, marks) = (group.block.record_size as usize, group.block.invalidation_size as usize);
    let at = usize::try_from(groups[0].raw_data_group().block.data_block_addr).unwrap();
    let records = &groups[0].mmap()[at + 24..][..5 * (width + marks)];
    let bit = note.pos_invalidation_bit as usize;
    let marked: Vec<_> = records.chunks(width + marks).map(|record| (record[width + bit / 8] >> (bit % 8)) & 1).collect();
    assert_eq!(marked, [0, 0, 1, 0, 0]);
}

#[test]
fn rows_with_a_time_each_have_a_time_axis() {
    let table = |ticks: [i64; 2]| {
        let columns = vec![column("N", "", Kind::Int { min: -8, max: 7 }), column("At", "", Kind::Time)];
        Recorded::of(Table::new(columns, ticks.map(|at| vec![Cell::Int(-8), Cell::Time(at)]).to_vec()))
    };
    let mdf = read("time_axis", table([1_500_000, 3_000_000]));
    let channels = mdf.channel_groups()[0].channels();
    assert_eq!(channels[0].name().unwrap().unwrap(), "At", "the axis stands first");
    assert_eq!((channels[0].block().channel_type, channels[0].block().sync_type), (MASTER, 1));
    assert_values(&channels[0], &[float(500_000.0 * 1e-6), float(2_000_000.0 * 1e-6)]);
    assert_values(&channels[1], &[Some(DecodedValue::SignedInteger(-8)), Some(DecodedValue::SignedInteger(-8))]);

    let mdf = read("time_goes_back", table([3_000_000, 1_500_000]));
    let channels = mdf.channel_groups()[0].channels();
    assert_eq!((channels[0].block().channel_type, channels[0].block().sync_type), (0, 0));
    assert_values(&channels[0], &[float(2_000_000.0 * 1e-6), float(500_000.0 * 1e-6)]);
}

#[test]
fn losses_are_told_before() {
    let losses: Vec<_> = told(Recorded::of(every_kind())).into_iter().map(|loss| (loss.place, loss.kind)).collect();
    let part = |part| Place::Part { track: 0, part };
    let want = [
        (Place::Export, LossKind::Filled),
        (part(0), LossKind::Rounded),
        (part(1), LossKind::ReadRounded),
        (part(2), LossKind::AsText),
        (part(3), LossKind::Rounded),
    ];
    assert_eq!(losses, want);
}
