//! What is written reads back the same through another CSV reader.

use eventfull_export_host::Cell;
use eventfull_export_module::api::Kind;
use eventfull_export_module::text::NOT_RECORDED;
use eventfull_export_testkit::{Table, column, text};
use proptest::prelude::*;

use crate::{csv, module};

/// The cells of the rows of `written`, without its names.
fn cells(written: &str) -> Vec<Vec<String>> {
    let mut reader = csv::ReaderBuilder::new().comment(Some(b'#')).from_reader(written.as_bytes());
    reader.records().map(|row| row.unwrap().iter().map(str::to_owned).collect()).collect()
}

/// The one-column table of `values`, written and read.
fn read_back(kind: Kind, values: Vec<Cell<'_>>) -> Vec<String> {
    let columns = vec![column("N", "", Kind::Int { min: 0, max: 0 }), column("Value", "", kind)];
    let rows = values.into_iter().map(|value| vec![Cell::Int(0), value]).collect();
    let written = text(&module(), &csv(), Table::new(columns, rows));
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
        let read = read_back(Kind::F64, doubles.iter().map(|v| Cell::F64(*v)).collect());
        prop_assert_eq!(read.len(), doubles.len());
        for (want, got) in doubles.iter().zip(&read) {
            let got: f64 = got.parse().unwrap();
            prop_assert!(got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()), "{} became {}", want, got);
        }
        let read = read_back(Kind::F32, singles.iter().map(|v| Cell::F32(*v)).collect());
        prop_assert_eq!(read.len(), singles.len());
        for (want, got) in singles.iter().zip(&read) {
            let got: f32 = got.parse().unwrap();
            prop_assert!(got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()), "{} became {}", want, got);
        }
    }

    #[test]
    fn integers_decimals_and_ratios_read_back_exactly(n in any::<i128>(), exponent in -30_i8..=0, num in any::<i64>(), twos in 0_u32..25) {
        let read = read_back(Kind::Int { min: i128::MIN, max: i128::MAX }, vec![Cell::Int(n)]);
        prop_assert_eq!(read[0].parse::<i128>().unwrap(), n);
        let decimal = |exponent| Cell::Decimal { mantissa: n, exponent };
        let read = read_back(Kind::Decimal { digits_max: 39 }, vec![decimal(0), decimal(exponent)]);
        prop_assert_eq!(read[0].parse::<i128>().unwrap(), n);
        prop_assert_eq!(mantissa(&read[1]), (n, usize::from(exponent.unsigned_abs())));
        let den = 1_u64 << twos;
        let read = read_back(Kind::Ratio { den }, vec![Cell::Ratio { num: i128::from(num), den }]);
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
        let read = read_back(Kind::Text { chars_max: None }, texts.iter().map(|t| Cell::Text(t)).collect());
        prop_assert_eq!(read.len(), texts.len());
        for (want, got) in texts.iter().zip(&read) {
            prop_assert!(!got.starts_with(['=', '+', '-', '@', '\t', '\r']), "{:?}", got);
            prop_assert_eq!(got.strip_prefix('\'').unwrap_or(got), want);
        }
    }
}

#[test]
fn nothing_recorded_an_empty_cell_and_the_same_letters_differ() {
    let columns = vec![column("N", "", Kind::Bool), column("Value", "", Kind::Text { chars_max: None })];
    let values = [Cell::NotRecorded, Cell::Empty, Cell::Text(NOT_RECORDED), Cell::Text("")];
    let rows = values.into_iter().map(|value| vec![Cell::Bool(true), value]).collect();
    let written = text(&module(), &csv(), Table::new(columns, rows));
    assert_eq!(written, "N,Value\ntrue,n/a\ntrue,\ntrue,\"n/a\"\ntrue,\"\"\n");
}
