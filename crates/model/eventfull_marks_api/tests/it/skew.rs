//! Two releases of one wire line: this one reads what an older one wrote, and passes over what a later one adds.

use std::fmt::Write as _;
use std::path::Path;

use eventfull_marks_api::{DownOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, UpBodyOwned, UpOwned, VERSION};
use shrink_wrap::prelude::*;

use crate::samples;

/// The bytes of [samples] as the first release writes them. A later release still reads them as the same messages: this file is
/// never written again, and a new revision gets one of its own.
const FIRST_RELEASE: &str = include_str!("../golden/w1_0.txt");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, b| {
        write!(text, "{b:02x}").expect("a string takes it");
        text
    })
}

fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<char> = hex.chars().collect();
    let byte = |pair: &[char]| u8::from_str_radix(&pair.iter().collect::<String>(), 16).expect("hex");
    digits.chunks(2).map(byte).collect()
}

/// Lines `up HEX` and `down HEX`.
fn written() -> String {
    let up = samples::up().into_iter().map(|m| ("up", m.to_ww_bytes_owned().expect("encodes")));
    let down = samples::down().into_iter().map(|m| ("down", m.to_ww_bytes_owned().expect("encodes")));
    up.chain(down).fold(String::new(), |mut text, (way, bytes)| {
        writeln!(text, "{way} {}", hex(&bytes)).expect("a string takes it");
        text
    })
}

#[test]
fn what_the_first_release_wrote_reads_as_the_same_messages() {
    let lines = |way: &'static str| FIRST_RELEASE.lines().filter_map(move |l| l.strip_prefix(way)?.strip_prefix(' ')).map(bytes);
    let up: Vec<_> = lines("up").map(|b| UpOwned::read(&b).expect("reads")).collect();
    assert_eq!(up, samples::up());
    let down: Vec<_> = lines("down").map(|b| DownOwned::read(&b).expect("reads")).collect();
    assert_eq!(down, samples::down());
}

/// While the revision is the first one, what is written is byte for byte what the file has.
#[test]
fn the_first_release_is_written_the_same() {
    if VERSION == ww_version::WireVersion::new(1, 0) {
        assert!(written() == FIRST_RELEASE, "the bytes of w1.0 changed:\n{}", written());
    }
}

/// The saved snapshot is of this crate at its version, and its hash is that of its bytes.
#[test]
fn the_snapshot_is_of_this_version() {
    let walked = wire_weaver_core::load_crate(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("walks");
    assert_eq!(walked.wire, Some(VERSION));
    let bundle = ww_self::snapshot::decode(SNAPSHOT_BUNDLE).expect("decodes");
    assert_eq!(bundle.ext_crates.first(), walked.ext_crates.first());
    assert_eq!(ww_self::signature::api_hash(SNAPSHOT_BUNDLE), SNAPSHOT_API_HASH);
}

/// What a later release may send: a field more at the end, and a kind of message more.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
struct LaterUp {
    number: u64,
    taken: u64,
    body: LaterBody,
    #[default = 0]
    more: u32,
}

#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq), ww_repr = unib32)]
enum LaterBody {
    Taken,
    Hello,
    Want,
    Question,
    Stop,
    Call,
    Later(u64),
}

#[test]
fn what_a_later_release_adds_is_passed_over() {
    let later = |body| LaterUp { number: 4, taken: 3, body, more: 77 }.to_ww_bytes_owned().expect("encodes");
    let taken = UpOwned::read(&later(LaterBody::Taken)).expect("reads");
    assert_eq!(taken, UpOwned { number: 4, taken: 3, body: UpBodyOwned::Taken });
    let unknown = UpOwned::read(&later(LaterBody::Later(1))).expect("reads");
    assert!(matches!(unknown.body, UpBodyOwned::Unknown(_)), "{unknown:?}");
    assert_eq!((unknown.number, unknown.taken), (4, 3));
}
