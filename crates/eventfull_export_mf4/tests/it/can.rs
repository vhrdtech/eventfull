//! CAN frames.

use std::collections::BTreeMap;

use eventfull_export_testkit::bus;
use mdf4_rs::blocks::{BlockParse as _, ChannelBlock};
use mdf4_rs::{ChannelGroup, DecodedValue};

use crate::{assert_values, float, read};

/// The text of the block at `at`.
fn text(file: &[u8], at: u64) -> String {
    let text = file[usize::try_from(at).unwrap() + 24..].split(|byte| *byte == 0).next().unwrap();
    String::from_utf8(text.to_vec()).unwrap()
}

/// The parts of the frames of `group`, each with its bytes of every frame. The other reader has the bytes of whole frames
/// and does not follow the link to their parts.
fn parts(group: &ChannelGroup<'_>) -> (String, BTreeMap<String, Vec<Vec<u8>>>) {
    let file = group.mmap();
    let channels = group.channels();
    let [_, frame] = channels.as_slice() else {
        panic!("a time and a frame, not {}", channels.len())
    };
    let frames = frame.values().unwrap().into_iter().map(|value| match value {
        Some(DecodedValue::ByteArray(bytes)) => bytes,
        other => panic!("a frame is bytes, not {other:?}"),
    });
    let frames: Vec<_> = frames.collect();
    let (mut parts, mut next, mut end) = (BTreeMap::new(), frame.block().component_addr, frame.block().byte_offset);
    let name = frame.name().unwrap().unwrap();
    while next != 0 {
        let part = ChannelBlock::from_bytes(&file[usize::try_from(next).unwrap()..]).unwrap();
        assert_eq!(part.byte_offset, end, "the parts stand one after the other");
        end += part.bit_count / 8;
        let at = (part.byte_offset - frame.block().byte_offset) as usize..(end - frame.block().byte_offset) as usize;
        let full = text(file, part.name_addr);
        let short = full.strip_prefix(&format!("{name}.")).expect("the name of the frame in front").to_owned();
        parts.insert(short, frames.iter().map(|frame| frame[at.clone()].to_vec()).collect());
        next = part.next_ch_addr;
    }
    assert_eq!(end - frame.block().byte_offset, frame.block().bit_count / 8, "the parts are the whole frame");
    (name, parts)
}

/// The part `name` as numbers.
fn numbers(parts: &BTreeMap<String, Vec<Vec<u8>>>, name: &str) -> Vec<u64> {
    let number = |bytes: &Vec<u8>| bytes.iter().rev().fold(0, |n, byte| (n << 8) | u64::from(*byte));
    parts[name].iter().map(number).collect()
}

#[test]
fn frames_stand_in_groups_by_length() {
    let mdf = read("bus", bus());
    let groups = mdf.channel_groups();
    assert_eq!(groups.len(), 3, "short, long and remote frames");
    for group in &groups {
        assert_eq!(group.name().unwrap().unwrap(), "Buses");
        assert_eq!(group.raw_channel_group().block.flags, 0b110, "bus events");
        assert!(group.source().unwrap().is_some());
    }
}

#[test]
fn short_frames_are_read_back() {
    let mdf = read("bus_short", bus());
    let groups = mdf.channel_groups();
    let (name, short) = parts(&groups[0]);
    assert_eq!(name, "CAN_DataFrame");
    assert_values(&groups[0].channels()[0], &[0.0, 250_001.0, 500_000.0].map(|ns| float(ns * 1e-9)));
    assert_eq!(numbers(&short, "BusChannel"), [1, 1, 2]);
    assert_eq!(numbers(&short, "ID"), [0x123, 0x18da_f110, 0]);
    assert_eq!(numbers(&short, "IDE"), [0, 1, 0]);
    assert_eq!(numbers(&short, "DLC"), [3, 8, 0]);
    assert_eq!(numbers(&short, "DataLength"), [3, 8, 0]);
    let data = [[0x11, 0x22, 0x33, 0, 0, 0, 0, 0], [0x02, 0x10, 0x03, 0, 0, 0, 0, 0xff], [0; 8]];
    assert_eq!(short["DataBytes"], data);
}

#[test]
fn long_frames_are_read_back() {
    let mdf = read("bus_long", bus());
    let groups = mdf.channel_groups();
    let (name, long) = parts(&groups[1]);
    assert_eq!(name, "CAN_DataFrame");
    assert_values(&groups[1].channels()[0], &[750_999.0, 2_000_000_000.0].map(|ns| float(ns * 1e-9)));
    assert_eq!(numbers(&long, "BusChannel"), [2, 1]);
    assert_eq!(numbers(&long, "ID"), [0x1fff_ffff, 0x100]);
    assert_eq!(numbers(&long, "DLC"), [9, 15]);
    assert_eq!(numbers(&long, "DataLength"), [12, 64]);
    assert_eq!(numbers(&long, "Dir"), [1, 0]);
    assert_eq!(numbers(&long, "EDL"), [1, 1]);
    assert_eq!(numbers(&long, "BRS"), [1, 0]);
    assert_eq!(numbers(&long, "ESI"), [1, 0]);
    assert_eq!(long["DataBytes"][0][..13], [&[0xa5; 12][..], &[0]].concat());
    assert_eq!(long["DataBytes"][1][63], 252);
}

#[test]
fn remote_frames_are_read_back() {
    let mdf = read("bus_remote", bus());
    let (name, remote) = parts(&mdf.channel_groups()[2]);
    assert_eq!(name, "CAN_RemoteFrame");
    assert_eq!(numbers(&remote, "ID"), [0x7ff]);
    assert_eq!(numbers(&remote, "DataLength"), [4]);
    assert!(!remote.contains_key("DataBytes"));
}
