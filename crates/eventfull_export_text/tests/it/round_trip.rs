//! What is written reads back the same through another CSV reader.

use eventfull_export_host::{Head, Kind, NOT_RECORDED, Options, Value};
use eventfull_export_text::Csv;
use proptest::prelude::*;

use eventfull_export_testkit::{Table, column, text};

/// The cells of the rows of `written`, without its names.
fn cells(written: &str) -> Vec<Vec<String>> {
    let mut reader = csv::ReaderBuilder::new().comment(Some(b'#')).from_reader(written.as_bytes());
    reader.records().map(|row| row.unwrap().iter().map(str::to_owned).collect()).collect()
}

/// The one-column table of `values`, written and read.
fn read_back(kind: Kind, values: Vec<Value>) -> Vec<String> {
    let head = Head::new("Values", vec![column("N", "", Kind::Int { min: 0, max: 0 }), column("Value", "", kind)]).unwrap();
    let rows = values.into_iter().map(|value| vec![Value::Int(0), value]).collect();
    let written = text(&mut Table::new(head, rows), &Csv, Options::default());
    cells(&written).into_iter().map(|row| row[1].clone()).collect()
}

/// A number `digits` with a point as mantissa and decimals.
fn mantissa(digits: &str) -> (i128, usize) {
    let decimals = digits.split_once('.').map_or(0, |(_, part)| part.len());
    (digits.replace('.', "").parse().unwrap(), decimals)
}

proptest! {
    #[test]
    fn floats_read_back_bit_for_bit(doubles in prop::collection::vec(any::<f64>(), 1..50), singles in prop::collection::vec(any::<f32>(), 1..50)) {
        let read = read_back(Kind::F64, doubles.iter().map(|v| Value::F64(*v)).collect());
        for (want, got) in doubles.iter().zip(&read) {
            let got: f64 = got.parse().unwrap();
            prop_assert!(got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()), "{} became {}", want, got);
        }
        let read = read_back(Kind::F32, singles.iter().map(|v| Value::F32(*v)).collect());
        for (want, got) in singles.iter().zip(&read) {
            let got: f32 = got.parse().unwrap();
            prop_assert!(got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()), "{} became {}", want, got);
        }
    }

    #[test]
    fn integers_decimals_and_ratios_read_back_exactly(n in any::<i128>(), exponent in -30_i8..=0, num in any::<i64>(), twos in 0_u32..25) {
        let read = read_back(Kind::Decimal { digits_max: 39 }, vec![Value::Int(n), Value::Decimal { mantissa: n, exponent }]);
        prop_assert_eq!(read[0].parse::<i128>().unwrap(), n);
        prop_assert_eq!(mantissa(&read[1]), (n, usize::from(exponent.unsigned_abs())));
        let den = 1_u64 << twos;
        let read = read_back(Kind::Ratio { den }, vec![Value::Ratio { num: i128::from(num), den }]);
        let (digits, decimals) = mantissa(&read[0]);
        // digits / 10^decimals = num / 2^twos, so digits / 5^decimals · 2^(twos - decimals) = num
        let five = 5_i128.pow(u32::try_from(decimals).unwrap());
        let shift = twos as usize;
        prop_assert!(decimals <= shift);
        prop_assert_eq!(digits % five, 0, "{} / 2^{}", num, twos);
        prop_assert_eq!((digits / five) << (shift - decimals), i128::from(num));
    }

    #[test]
    fn text_reads_back_and_never_starts_a_formula(texts in prop::collection::vec("[ -~\\r\\n\\t'=+@#é\"]{0,12}", 1..20)) {
        let read = read_back(Kind::Text { chars_max: None }, texts.iter().map(|t| Value::Text(t.clone())).collect());
        prop_assert_eq!(read.len(), texts.len());
        for (want, got) in texts.iter().zip(&read) {
            prop_assert!(!got.starts_with(['=', '+', '-', '@', '\t', '\r']), "{:?}", got);
            prop_assert_eq!(got.strip_prefix('\'').unwrap_or(got), want);
        }
    }
}

#[test]
fn nothing_recorded_an_empty_cell_and_the_same_letters_differ() {
    let head = Head::new("Values", vec![column("N", "", Kind::Bool), column("Value", "", Kind::Text { chars_max: None })]).unwrap();
    let values = [
        Value::NotRecorded,
        Value::Empty,
        Value::Text(NOT_RECORDED.to_owned()),
        Value::Text(String::new()),
    ];
    let rows = values.into_iter().map(|value| vec![Value::Bool(true), value]).collect();
    let written = text(&mut Table::new(head, rows), &Csv, Options::default());
    assert_eq!(written, "N,Value\ntrue,n/a\ntrue,\ntrue,\"n/a\"\ntrue,\"\"\n");
}
