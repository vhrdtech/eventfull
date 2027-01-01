//! Values as written.

use eventfull_signal_view::{Radix, ValueStyle};

use crate::model::levels;

fn written(radix: Radix, letters: &str) -> String {
    let mut out = String::new();
    let width = u32::try_from(letters.len()).expect("few wires");
    levels(letters, |l| ValueStyle::of(radix).write(&mut out, l, width)).expect("a string takes it");
    out
}

#[test]
fn a_value_in_each_base() {
    let cases = [
        (Radix::Hex, "1100101", "65"),
        (Radix::Hex, "11X00101", "X5"),
        (Radix::Hex, "1Z000000", "Z0"),
        (Radix::Hex, "HHLL0011", "C3"),
        (Radix::Binary, "1XZ0LHWU-", "1XZ0LHWU-"),
        (Radix::Unsigned, "1111", "15"),
        (Radix::Signed, "1111", "-1"),
        (Radix::Signed, "0111", "7"),
        (Radix::Unsigned, "1111000X", "0xFX"),
        (Radix::Hex, "1", "1"),
        (Radix::Unsigned, "Z", "Z"),
    ];
    for (radix, letters, expected) in cases {
        assert_eq!(written(radix, letters), expected, "{letters} in {radix:?}");
    }
}

#[test]
fn a_named_value_is_its_name() {
    let mut style = ValueStyle::default();
    style.names.insert("01".into(), "BUSY".into());
    let write = |letters: &str| {
        let mut out = String::new();
        levels(letters, |l| style.write(&mut out, l, 2)).expect("a string takes it");
        out
    };
    assert_eq!((write("01"), write("10"), write("0X")), ("BUSY".into(), "2".into(), "X".into()));
}
