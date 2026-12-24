//! The logs, against golden files and read back.
//!
//! The readers here are written from the descriptions of the formats, not from the writers. `UPDATE_SNAPSHOTS=1` writes
//! the golden files from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::io::Cursor;
use std::path::Path;

use eventfull_export_can::{Asc, Candump, Pcapng};
use eventfull_export_host::{Done, ExportError, Exporter, Output, Source};
use eventfull_export_module::api::{CanFlags, DataOwned, LossKind, LossOwned, Place, ScalarOwned, ShapeOwned};
use eventfull_export_module::settings::OriginSettings;
use eventfull_export_module::{Module, losses};
use eventfull_export_testkit::{Frame, Recorded, bus, check, check_module, fact, frames, on, order, text, with, written};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

/// The three formats of this crate.
fn module() -> Module {
    Module::new("tech.vhrd.can", "CAN logs", "1.0.0", "MIT").format(Candump).format(Asc).format(Pcapng)
}

/// Compares `got` with the golden file `name`.
fn golden(name: &str, got: &[u8]) {
    eventfull_export_testkit::golden(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name), got);
}

/// `source` as `format` writes it, as text.
fn log(format: &str, source: Recorded) -> String {
    text(&module(), &order(&module(), format, "Test"), source)
}

/// What `format` tells of `source` before it is written.
fn told(format: &str, source: Recorded) -> Vec<LossOwned> {
    check(&module(), &order(&module(), format, "Test"), source).unwrap().losses
}

/// What an export of `source` in `format` ends with.
fn done<'a>(format: &str, source: impl Source + 'a) -> Result<Done, ExportError> {
    let (module, cx) = (module(), CallContext::local());
    let mut file = Cursor::new(Vec::new());
    let output: Box<dyn Output + '_> = Box::new(&mut file);
    block_on(Exporter::new(&module, &cx).export_to(&order(&module, format, "Test"), &mut [Box::new(source)], vec![output], &on))
}

/// A frame as a log holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    /// Nanoseconds from the Unix epoch.
    time: u64,
    bus: usize,
    id: u32,
    flags: CanFlags,
    len: usize,
    data: Vec<u8>,
}

/// Nanoseconds from the Unix epoch to tick 0 of [bus], whose ticks are nanoseconds.
const WALL_ZERO: u64 = 1_763_200_000_000_000_000;

/// The frames of [bus], their times in steps of `step` nanoseconds.
fn recorded(step: u64) -> Vec<Read> {
    let mut read = Vec::new();
    for block in bus().blocks {
        let DataOwned::CanFrames(block) = block else {
            panic!("a block of frames")
        };
        let mut start = 0;
        for n in 0..block.ticks.len() {
            let time = WALL_ZERO + u64::try_from(block.ticks[n]).unwrap();
            let end = usize::try_from(block.ends[n]).unwrap();
            read.push(Read {
                time: time / step * step,
                bus: block.buses[n].into(),
                id: block.ids[n],
                flags: block.flags[n],
                len: block.lens[n].into(),
                data: block.bytes[start..end].to_vec(),
            });
            start = end;
        }
    }
    read
}

/// `SECONDS.MICROS` in nanoseconds.
fn nanoseconds(time: &str) -> u64 {
    let (seconds, micros) = time.split_once('.').unwrap();
    assert_eq!(micros.len(), 6, "{time}");
    seconds.parse::<u64>().unwrap() * 1_000_000_000 + micros.parse::<u64>().unwrap() * 1000
}

#[test]
fn the_module_keeps_the_contract() {
    check_module(&module());
}

#[test]
fn golden_files_of_every_kind_of_frame() {
    golden("buses.log", log("candump", bus()).as_bytes());
    golden("buses.asc", log("asc", bus()).as_bytes());
    golden("buses.pcapng", &written(&module(), &order(&module(), "pcapng", "Test"), bus()));
}

/// Reads a line of candump, `(SECONDS.MICROS) BUS ID#DATA DIRECTION`, whose bus is one of `names`.
fn read_candump(line: &str, names: &[&str]) -> Read {
    let [time, bus, frame, direction] = line.split(' ').collect::<Vec<_>>()[..] else {
        panic!("four fields: {line}")
    };
    let (id, rest) = frame.split_once('#').unwrap();
    let mut flags = CanFlags { extended: id.len() == 8, ..CanFlags::default() };
    assert!(flags.extended || id.len() == 3, "{line}");
    assert!(matches!(direction, "R" | "T"), "{line}");
    flags.sent = direction == "T";
    let mut hex = rest;
    if let Some(fd) = rest.strip_prefix('#') {
        let bits = u8::from_str_radix(&fd[..1], 16).unwrap();
        (flags.fd, flags.rate_switch, flags.error_state) = (true, bits & 1 != 0, bits & 2 != 0);
        hex = &fd[1..];
    }
    let remote = rest.strip_prefix('R').map(|len| len.parse().unwrap());
    flags.remote = remote.is_some();
    let data = if flags.remote { Vec::new() } else { bytes(hex) };
    Read {
        time: nanoseconds(time.strip_prefix('(').unwrap().strip_suffix(')').unwrap()),
        bus: names.iter().position(|name| *name == bus).unwrap(),
        id: u32::from_str_radix(id, 16).unwrap(),
        flags,
        len: remote.unwrap_or(data.len()),
        data,
    }
}

/// The bytes of `hex`, two digits each.
fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2), "{hex}");
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

#[test]
fn candump_reads_back() {
    let log = log("candump", bus());
    let start = "(1763200001.000000) can0 123#112233 R\n(1763200001.000250) can0 18DAF110#02100300000000FF R\n\
        (1763200001.000500) can0 7FF#R4 R\n(1763200001.000500) Body_CAN 000# R\n(1763200001.000750) Body_CAN 1FFFFFFF##3A5A5";
    assert!(log.starts_with(start), "{log}");
    let read: Vec<Read> = log.lines().map(|line| read_candump(line, &["can0", "Body_CAN"])).collect();
    assert_eq!(read, recorded(1000));
}

#[test]
fn candump_tells_what_it_does_not_hold() {
    let place = Place::Track(0);
    let expected = [
        losses::time_steps(place, "1 µs"),
        losses::not_held(place, "where the data is from and what was not recorded"),
        losses::names_changed(Place::Part { track: 0, part: 1 }),
    ];
    assert_eq!(told("candump", bus()), expected);
    let done = done("candump", bus()).unwrap();
    assert_eq!((done.rows, done.losses), (6, vec![]));
}

/// [bus] with `held` as its only frames.
fn bus_with(held: &[Frame<'_>]) -> Recorded {
    let mut source = bus();
    if let ShapeOwned::CanFrames { frames, .. } = &mut source.track.shape {
        *frames = Some(held.len() as u64);
    }
    Recorded::new(source.track, vec![frames(held)])
}

/// A frame of the first bus with identifier 1.
fn frame(tick: i64, flags: CanFlags, data: &[u8]) -> Frame<'_> {
    Frame {
        tick,
        bus: 0,
        id: 1,
        flags,
        len: u8::try_from(data.len()).unwrap(),
        data,
    }
}

/// Reads a line of an ASC log, whose frames count from `zero`.
fn read_asc(line: &str, zero: u64) -> Read {
    let mut fields = line.split_whitespace();
    let mut next = || fields.next().unwrap_or_else(|| panic!("a field more: {line}"));
    let time = zero + nanoseconds(next());
    let first = next();
    let fd = first == "CANFD";
    let channel = if fd { next() } else { first };
    // the direction comes before the identifier on a CANFD line and behind it on a classic one
    let (a, b) = (next(), next());
    let (id, direction) = if fd { (b, a) } else { (a, b) };
    let mut flags = CanFlags {
        extended: id.ends_with('x'),
        fd,
        sent: direction == "Tx",
        ..CanFlags::default()
    };
    assert!(flags.sent || direction == "Rx", "{line}");
    let len: usize = if fd {
        (flags.rate_switch, flags.error_state) = (next() == "1", next() == "1");
        let code = usize::from_str_radix(next(), 16).unwrap();
        let len = next().parse().unwrap();
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64][code], len, "{line}");
        len
    } else {
        flags.remote = next() == "r";
        usize::from_str_radix(next(), 16).unwrap()
    };
    let held = if flags.remote { 0 } else { len };
    let data = (0..held).map(|_| u8::from_str_radix(next(), 16).unwrap()).collect();
    if fd {
        assert_eq!((next(), next()), ("0", "0"), "the duration and the bits");
        let bits = u32::from_str_radix(next(), 16).unwrap();
        let want = 0x1000 | (u32::from(flags.rate_switch) << 13) | (u32::from(flags.error_state) << 14);
        assert_eq!(bits, want, "{line}");
        assert_eq!([next(), next(), next(), next(), next()], ["0"; 5], "the checksum and the bit timing");
    }
    assert_eq!(fields.next(), None, "{line}");
    Read {
        time,
        bus: channel.parse::<usize>().unwrap() - 1,
        id: u32::from_str_radix(id.trim_end_matches('x'), 16).unwrap(),
        flags,
        len,
        data,
    }
}

#[test]
fn asc_reads_back() {
    let log = log("asc", bus());
    let head = "date Sat Nov 15 09:46:41.000 2025\nbase hex  timestamps absolute\ninternal events logged\n\
        // Channel 1: can0\n// Channel 2: Body CAN\n// Not recorded: 1.5 s to 2.5 s\n\
        Begin Triggerblock Sat Nov 15 09:46:41.000 2025\n 0.000000 Start of measurement\n";
    let body = log.strip_prefix(head).unwrap_or_else(|| panic!("another head: {log}"));
    let body = body.strip_suffix("End TriggerBlock\n").unwrap();
    let read: Vec<Read> = body.lines().map(|line| read_asc(line, WALL_ZERO + 1_000_000_000)).collect();
    assert_eq!(read, recorded(1000));
}

#[test]
fn asc_counts_from_the_milliseconds_its_head_holds() {
    let mut late = bus_with(&[1_000_250_001, 1_001_000_000].map(|tick| frame(tick, CanFlags::default(), &[])));
    late.track.clock.start = 1_000_250_001;
    let log = log("asc", late);
    assert!(log.starts_with("date Sat Nov 15 09:46:41.000 2025\n"), "{log}");
    assert!(log.contains("\n 0.000250 1  1 "), "{log}");
    assert!(log.contains("\n 0.001000 1  1 "), "{log}");
}

#[test]
fn asc_tells_what_it_fills_in() {
    let kinds = |source| told("asc", source).into_iter().map(|loss| loss.kind).collect::<Vec<_>>();
    assert_eq!(kinds(bus()), [LossKind::NotHeld, LossKind::Rounded]);
    let mut undated = bus();
    undated.track.clock.wall_zero = None;
    assert_eq!(kinds(undated.clone()), [LossKind::Filled, LossKind::Rounded]);
    let log = log("asc", undated);
    assert!(log.starts_with("date Thu Jan 01 00:00:00.000 1970\n"), "{log}");
    assert!(log.contains("\n 0.000000 1  123 "), "times count from the start: {log}");
}

#[test]
fn asc_tells_of_can_fd_only_where_a_frame_is_one() {
    let ends = |source| done("asc", source).unwrap().losses.into_iter().map(|loss| loss.kind).collect::<Vec<_>>();
    assert_eq!(ends(bus()), [LossKind::Filled]);
    assert_eq!(ends(bus_with(&[frame(1_000_000_000, CanFlags::default(), &[1])])), []);
}

#[test]
fn asc_is_ascii_and_tells_what_it_wrote_as_codes() {
    let mut odd = bus();
    if let ShapeOwned::CanFrames { buses, .. } = &mut odd.track.shape {
        buses[0] = "Mot\u{e9}r".to_owned();
    }
    odd.track.facts = vec![fact("Place", ScalarOwned::Text("\u{c1}rea".to_owned()), "")];
    let losses = told("asc", odd.clone());
    assert!(losses.contains(&losses::names_changed(Place::Part { track: 0, part: 0 })), "{losses:?}");
    assert!(losses.iter().any(|loss| loss.text.contains("beyond ASCII")), "{losses:?}");
    let log = log("asc", odd);
    assert!(log.is_ascii(), "{log}");
    assert!(log.contains("// Channel 1: Mot\\u{e9}r\n") && log.contains("// Place: \\u{c1}rea\n"), "{log}");
}

/// A block of a pcapng file.
struct Block<'a> {
    kind: u32,
    body: &'a [u8],
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// The blocks of `file`, each with the same length before and behind it.
fn blocks(mut file: &[u8]) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    while !file.is_empty() {
        let len = u32_at(file, 4) as usize;
        assert!(len >= 12 && len.is_multiple_of(4), "a block of {len} bytes");
        assert_eq!(u32_at(file, len - 4) as usize, len, "the length behind the block");
        blocks.push(Block { kind: u32_at(file, 0), body: &file[8..len - 4] });
        file = &file[len..];
    }
    blocks
}

/// The options in `bytes`, up to the one that ends them, which is the last.
fn options(mut bytes: &[u8]) -> Vec<(u16, &[u8])> {
    let mut options = Vec::new();
    loop {
        let (code, len) = (u16_at(bytes, 0), usize::from(u16_at(bytes, 2)));
        if code == 0 {
            assert_eq!((len, bytes.len()), (0, 4), "nothing follows the end of the options");
            return options;
        }
        options.push((code, &bytes[4..4 + len]));
        let padded = len.next_multiple_of(4);
        assert!(bytes[4 + len..4 + padded].iter().all(|b| *b == 0), "padding of zeros");
        bytes = &bytes[4 + padded..];
    }
}

/// Reads an Enhanced Packet Block with a packet of `LINKTYPE_CAN_SOCKETCAN`.
fn read_packet(body: &[u8]) -> Read {
    let time = (u64::from(u32_at(body, 4)) << 32) | u64::from(u32_at(body, 8));
    let captured = u32_at(body, 12) as usize;
    assert_eq!(u32_at(body, 16) as usize, captured, "nothing of the packet is missing");
    let packet = &body[20..20 + captured];
    let [(2, direction)] = options(&body[20 + captured.next_multiple_of(4)..])[..] else {
        panic!("the flags of a packet alone")
    };
    let id = u32::from_be_bytes(packet[..4].try_into().unwrap());
    assert_eq!(id & 0x2000_0000, 0, "no error message");
    let fd = packet[5];
    assert_eq!(packet[6..8], [0, 0]);
    let direction = u32_at(direction, 0);
    assert!(matches!(direction, 1 | 2), "inbound or outbound");
    Read {
        time,
        bus: u32_at(body, 0) as usize,
        id: id & 0x1fff_ffff,
        flags: CanFlags {
            extended: id & 0x8000_0000 != 0,
            remote: id & 0x4000_0000 != 0,
            fd: fd & 4 != 0,
            rate_switch: fd & 1 != 0,
            error_state: fd & 2 != 0,
            sent: direction == 2,
        },
        len: packet[4].into(),
        data: packet[8..].to_vec(),
    }
}

/// The text of each option `code` of `options`.
fn texts<'a>(options: &[(u16, &'a [u8])], code: u16) -> Vec<&'a str> {
    options
        .iter()
        .filter(|(of, _)| *of == code)
        .map(|(_, value)| str::from_utf8(value).unwrap())
        .collect()
}

#[test]
fn pcapng_reads_back_block_by_block() {
    let file = written(&module(), &order(&module(), "pcapng", "Test"), bus());
    let blocks = blocks(&file);
    assert_eq!(blocks.iter().map(|block| block.kind).collect::<Vec<_>>(), [0x0a0d_0d0a, 1, 1, 6, 6, 6, 6, 6, 6]);

    let section = blocks[0].body;
    assert_eq!(u32_at(section, 0), 0x1a2b_3c4d, "little endian");
    assert_eq!((u16_at(section, 4), u16_at(section, 6)), (1, 0), "the version");
    assert_eq!(section[8..16], [0xff; 8], "no length of the section");
    let of_section = options(&section[16..]);
    assert_eq!(texts(&of_section, 4), ["eventfull_export_testkit"]);
    assert_eq!(texts(&of_section, 1), ["Not recorded: 1.5 s to 2.5 s"]);

    for (block, name) in blocks[1..3].iter().zip(["can0", "Body CAN"]) {
        assert_eq!((u16_at(block.body, 0), u16_at(block.body, 2), u32_at(block.body, 4)), (227, 0, 0));
        let options = options(&block.body[8..]);
        assert_eq!(texts(&options, 2), [name]);
        assert!(options.contains(&(9, &[9][..])), "nanoseconds");
    }

    let read: Vec<Read> = blocks[3..].iter().map(|block| read_packet(block.body)).collect();
    assert_eq!(read, recorded(1));
    assert!(told("pcapng", bus()).is_empty(), "nothing is lost");
}

#[test]
fn pcapng_keeps_long_and_odd_texts_within_an_option() {
    let mut odd = bus();
    odd.track.facts = vec![fact("Long", ScalarOwned::Text("é".repeat(40_000)), "")];
    let kinds: Vec<LossKind> = told("pcapng", odd.clone()).into_iter().map(|loss| loss.kind).collect();
    assert_eq!(kinds, [LossKind::Cut]);
    let file = written(&module(), &order(&module(), "pcapng", "Test"), odd);
    let of_section = options(&blocks(&file)[0].body[16..]);
    let comment = texts(&of_section, 1)[0];
    assert!(comment.starts_with("Long: éé") && comment.len() > 65_530, "{} bytes", comment.len());
}

#[test]
fn facts_left_out_as_set_are_told() {
    for format in ["asc", "pcapng"] {
        let order = with(order(&module(), format, "Test"), &OriginSettings { facts: false });
        let file = written(&module(), &order, bus());
        let fact = b"Not recorded";
        assert!(!file.windows(fact.len()).any(|part| part == fact), "{format}");
        let losses = check(&module(), &order, bus()).unwrap().losses;
        assert!(losses.iter().any(|loss| loss.text.contains("left out, as set")), "{format}: {losses:?}");
    }
}

#[test]
fn a_date_before_1970_is_refused_with_a_way_out() {
    for format in ["candump", "asc", "pcapng"] {
        let mut early = bus();
        early.track.clock.wall_zero = Some(-1_000_000_001);
        let refused = check(&module(), &order(&module(), format, "Test"), early).unwrap_err();
        assert!(format!("{refused:?}").contains("such as CSV"), "{format}: {refused:?}");
    }
}

#[test]
fn a_frame_before_the_start_is_an_error_and_not_another_time() {
    for format in ["candump", "asc", "pcapng"] {
        let mut early = bus_with(&[frame(999_999_999, CanFlags::default(), &[])]);
        early.track.clock.wall_zero = None;
        assert!(done(format, early).is_err(), "{format}");
    }
}

#[test]
fn a_frame_no_bus_can_carry_is_refused() {
    let fd = CanFlags { fd: true, ..CanFlags::default() };
    let impossible = [
        frame(1_000_000_000, CanFlags::default(), &[0; 9]),
        frame(1_000_000_000, CanFlags { rate_switch: true, ..CanFlags::default() }, &[]),
        frame(1_000_000_000, CanFlags { remote: true, ..fd }, &[]),
        frame(1_000_000_000, fd, &[0; 9]),
    ];
    for format in ["candump", "asc", "pcapng"] {
        for frame in &impossible {
            let wrong = bus_with(core::slice::from_ref(frame));
            assert!(done(format, wrong).is_err(), "{format}: {frame:?}");
        }
    }
}
