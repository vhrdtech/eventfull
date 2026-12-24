//! A file written by `mdf4-rs` alone: a scaled series, a table and CAN frames. It is left in the tests' own folder of the
//! target directory, to be opened by other readers.

use mdf4_rs::blocks::SourceBlock;
use mdf4_rs::writer::VecWriter;
use mdf4_rs::{DataType, DecodedValue, MDF, MdfWriter, Result};

/// Where the link to a channel's next one stands in its block, and the link to the first of its parts.
const NEXT_AT: u64 = 24;
const PARTS_AT: u64 = 32;
/// The group holds bus events, one per record.
const PLAIN_BUS_EVENTS: u16 = 0b110;

type Mdf = MdfWriter<VecWriter>;

/// A group called `name` whose first channel is its time, in nanoseconds as a whole number.
fn group(mdf: &mut Mdf, name: &str, flags: u16) -> Result<(String, String)> {
    let group = mdf.add_channel_group(None, |cg| cg.flags = flags)?;
    mdf.set_channel_group_name(&group, name)?;
    let time = channel(mdf, &group, None, ("t", DataType::SignedIntegerLE, 0, 64))?;
    mdf.set_time_channel(&time)?;
    mdf.set_channel_unit(&time, "s")?;
    mdf.add_linear_conversion(&time, 0.0, 1e-9)?;
    Ok((group, time))
}

/// A channel after `previous`: its name, type, first byte (0: the next free one) and bits.
fn channel(mdf: &mut Mdf, group: &str, previous: Option<&str>, of: (&str, DataType, u32, u32)) -> Result<String> {
    let (name, data_type, byte_offset, bit_count) = of;
    mdf.add_channel(group, previous, |ch| {
        ch.name = Some(name.to_owned());
        ch.data_type = data_type;
        ch.byte_offset = byte_offset;
        ch.bit_count = bit_count;
    })
}

fn records(mdf: &mut Mdf, group: &str, records: &[Vec<DecodedValue>]) -> Result<()> {
    mdf.start_data_block_for_cg(group, 0)?;
    for record in records {
        mdf.write_record(group, record)?;
    }
    mdf.finish_data_block(group)
}

fn series(mdf: &mut Mdf) -> Result<()> {
    let (group, time) = group(mdf, "Supply", 0)?;
    let volts = channel(mdf, &group, Some(&time), ("Voltage", DataType::SignedIntegerLE, 0, 16))?;
    mdf.set_channel_unit(&volts, "V")?;
    mdf.set_channel_comment(&volts, "The voltage at the input.")?;
    mdf.add_linear_conversion(&volts, -0.5, 0.25)?;
    let samples = [-4_i64, 0, 7, 32_767];
    let rows = (0_i64..).zip(samples);
    let rows: Vec<_> = rows
        .map(|(n, volts)| vec![DecodedValue::SignedInteger(n * 1_000_000), DecodedValue::SignedInteger(volts)])
        .collect();
    records(mdf, &group, &rows)
}

fn table(mdf: &mut Mdf) -> Result<()> {
    let (group, time) = group(mdf, "Bursts", 0)?;
    let count = channel(mdf, &group, Some(&time), ("Count", DataType::UnsignedIntegerLE, 0, 32))?;
    let level = channel(mdf, &group, Some(&count), ("Level", DataType::FloatLE, 0, 64))?;
    mdf.set_channel_unit(&level, "dB")?;
    let rows = [(5, 3, -60.5), (1_500_000_000, u64::from(u32::MAX), 0.1)];
    let rows = rows.map(|(ns, count, level)| {
        vec![
            DecodedValue::SignedInteger(ns),
            DecodedValue::UnsignedInteger(count),
            DecodedValue::Float(level),
        ]
    });
    records(mdf, &group, &rows)
}

/// Frames as the bus logging of ASAM lays them out: `CAN_DataFrame` spans the bytes of its parts.
fn frames(mdf: &mut Mdf) -> Result<()> {
    let (group, time) = group(mdf, "CAN", PLAIN_BUS_EVENTS)?;
    mdf.set_channel_group_source(&group, &SourceBlock::can_bus(), Some("CAN"))?;
    let frame = channel(mdf, &group, Some(&time), ("CAN_DataFrame", DataType::ByteArray, 8, 16 * 8))?;
    let mut last = frame.clone();
    let mut first = None;
    for part in [
        ("CAN_DataFrame.BusChannel", DataType::UnsignedIntegerLE, 8, 8),
        ("CAN_DataFrame.ID", DataType::UnsignedIntegerLE, 9, 32),
        ("CAN_DataFrame.IDE", DataType::UnsignedIntegerLE, 13, 8),
        ("CAN_DataFrame.DLC", DataType::UnsignedIntegerLE, 14, 8),
        ("CAN_DataFrame.DataLength", DataType::UnsignedIntegerLE, 15, 8),
        ("CAN_DataFrame.DataBytes", DataType::ByteArray, 16, 64),
    ] {
        last = channel(mdf, &group, Some(&last), part)?;
        first.get_or_insert_with(|| last.clone());
    }
    let at = |id: &str| mdf.get_block_position(id).expect("a block just written");
    let (frame, first) = (at(&frame), at(&first.expect("a frame has parts")));
    mdf.update_link(frame + NEXT_AT, 0)?;
    mdf.update_link(frame + PARTS_AT, first)?;
    let number = DecodedValue::UnsignedInteger;
    let rows = [(10_000, 1, 0x123, 0, vec![1, 2, 3]), (10_001, 2, 0x1abc_def0, 1, vec![0xff; 8])];
    let rows = rows.map(|(ns, bus, id, extended, data)| {
        let len = data.len() as u64;
        let head = [DecodedValue::SignedInteger(ns), DecodedValue::ByteArray(Vec::new())];
        let parts = [
            number(bus),
            number(id),
            number(extended),
            number(len),
            number(len),
            DecodedValue::ByteArray(data),
        ];
        head.into_iter().chain(parts).collect()
    });
    records(mdf, &group, &rows)
}

#[test]
fn a_file_of_mdf4_rs_is_read_back() -> Result<()> {
    let mut mdf = MdfWriter::in_memory();
    mdf.init_mdf_file()?;
    series(&mut mdf)?;
    table(&mut mdf)?;
    frames(&mut mdf)?;
    mdf.finalize()?;
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/mdf4_rs_first.mf4");
    std::fs::write(path, mdf.into_inner().into_inner())?;

    let file = MDF::from_file(path)?;
    let groups = file.channel_groups();
    let names: Vec<_> = groups.iter().map(|group| group.name()).collect::<Result<_>>()?;
    assert_eq!(names, ["Supply", "Bursts", "CAN"].map(|name| Some(name.to_owned())));
    let volts = groups.first().expect("the series").channels().get(1).expect("its channel").values()?;
    assert_eq!(volts, [-1.5, -0.5, 1.25, 8191.25].map(|volts| Some(DecodedValue::Float(volts))));
    Ok(())
}
