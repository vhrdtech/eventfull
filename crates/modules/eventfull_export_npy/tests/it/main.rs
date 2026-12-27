//! NumPy archives, read back by another implementation.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::io::{Cursor, Read as _};
use std::path::Path;

use eventfull_export_module::api::{DataOwned, Kind, LossKind, LossOwned, Place, Scale, ShapeOwned, Stored, ValuesOwned};
use eventfull_export_module::settings::OriginSettings;
use eventfull_export_module::{Cell, Module};
use eventfull_export_npy::{GAPS_MAX, Npy};
use eventfull_export_testkit::{
    Recorded, Table, channel, check, clip, column, every_kind, golden, order, samples, spectrogram, with, written,
};
use flate2 as _;
use npyz::{Deserialize, NpyFile, NpyHeader};
use zip::{CompressionMethod, ZipArchive};

fn module() -> Module {
    Module::new("tech.vhrd.npy", "NumPy", "1.0.0", "MIT").format(Npy)
}

/// The archive of `source` with the default settings.
fn npz(source: Recorded) -> Vec<u8> {
    written(&module(), &order(&module(), "npz", "Bench run"), source)
}

/// The bytes of the entry `name`, and where its data starts.
fn entry(archive: &[u8], name: &str) -> Option<(Vec<u8>, u64)> {
    let mut zip = ZipArchive::new(Cursor::new(archive)).unwrap();
    let mut file = zip.by_name(name).ok()?;
    assert_eq!(file.compression(), CompressionMethod::Stored, "{name} is stored");
    let start = file.data_start().unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    Some((bytes, start))
}

fn array<T: Deserialize>(archive: &[u8], name: &str) -> (Vec<u64>, Vec<T>) {
    let (bytes, _) = entry(archive, name).unwrap();
    let file = NpyFile::new(&bytes[..]).unwrap();
    let shape = file.shape().to_vec();
    (shape, file.into_vec().unwrap())
}

fn facts(archive: &[u8]) -> String {
    let (shape, mut texts) = array::<String>(archive, "facts.npy");
    assert_eq!(shape, [0u64; 0]);
    texts.pop().unwrap()
}

#[test]
fn the_module_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}

#[test]
fn the_header_is_as_numpy_writes_it_and_the_data_is_aligned() {
    let archive = npz(clip(Stored::I16));
    let (bytes, start) = entry(&archive, "samples.npy").unwrap();
    let dict = "{'descr': '<i2', 'fortran_order': False, 'shape': (10, 2), }";
    let golden = [&b"\x93NUMPY\x01\x00\x76\x00"[..], format!("{dict:<117}\n").as_bytes()].concat();
    assert_eq!(&bytes[..golden.len()], golden);
    assert_eq!((start + golden.len() as u64) % 64, 0);
}

#[test]
fn a_gap_is_filled_with_zeros_and_listed() {
    let archive = npz(clip(Stored::I16));
    let (shape, data) = array::<i16>(&archive, "samples.npy");
    assert_eq!(shape, [10, 2]);
    let mut expected = vec![i16::MIN, i16::MAX, 0, -1, 1, 2];
    expected.extend([0; 10]);
    expected.extend([3, 4, 5, 6]);
    assert_eq!(data, expected);
    assert_eq!(array::<u64>(&archive, "rate.npy"), (vec![2], vec![48_000, 1]));
    assert_eq!(array::<u64>(&archive, "missing.npy"), (vec![1, 2], vec![3, 5]));
    assert!(entry(&archive, "scale.npy").is_none(), "no channel is scaled");
}

/// Reads the clip of `stored` back as `T` and compares it with the values of its blocks, 0 in the gap.
fn round_trip<T: Deserialize + Copy + Default>(stored: Stored, descr: &str, of: fn(&ValuesOwned) -> Vec<T>, bits: fn(T) -> Vec<u8>) {
    let source = clip(stored);
    let mut expected = Vec::new();
    for block in source.blocks.clone() {
        let DataOwned::Samples { missing, values } = block else {
            panic!("samples")
        };
        expected.extend(std::iter::repeat_n(T::default(), usize::try_from(missing * 2).unwrap()));
        expected.extend(of(&values));
    }
    let archive = npz(source);
    let (bytes, _) = entry(&archive, "samples.npy").unwrap();
    assert!(bytes.windows(descr.len()).any(|w| w == descr.as_bytes()), "{stored:?}: {descr}");
    let (_, got) = array::<T>(&archive, "samples.npy");
    let gap = 6..16;
    for (n, (got, expected)) in got.iter().zip(&expected).enumerate() {
        if !(gap.contains(&n) && matches!(stored, Stored::F32 | Stored::F64)) {
            assert_eq!(bits(*got), bits(*expected), "{stored:?} at {n}");
        }
    }
    assert_eq!(got.len(), expected.len());
}

macro_rules! whole {
    ($stored:expr, $descr:literal, $variant:ident, $t:ty) => {
        round_trip::<$t>(
            $stored,
            $descr,
            |values| {
                let ValuesOwned::$variant(v) = values else { panic!("another type") };
                v.clone()
            },
            |x| x.to_le_bytes().to_vec(),
        )
    };
}

#[test]
fn every_type_is_read_back_bit_for_bit() {
    whole!(Stored::I8, "|i1", I8, i8);
    whole!(Stored::U8, "|u1", U8, u8);
    whole!(Stored::I16, "<i2", I16, i16);
    whole!(Stored::U16, "<u2", U16, u16);
    whole!(Stored::I24, "<i4", I32, i32);
    whole!(Stored::I32, "<i4", I32, i32);
    whole!(Stored::U32, "<u4", U32, u32);
    whole!(Stored::I64, "<i8", I64, i64);
    whole!(Stored::U64, "<u8", U64, u64);
    round_trip::<f32>(
        Stored::F32,
        "<f4",
        |values| {
            let ValuesOwned::F32(v) = values else { panic!("another type") };
            v.clone()
        },
        |x| x.to_le_bytes().to_vec(),
    );
    round_trip::<f64>(
        Stored::F64,
        "<f8",
        |values| {
            let ValuesOwned::F64(v) = values else { panic!("another type") };
            v.clone()
        },
        |x| x.to_le_bytes().to_vec(),
    );
}

#[test]
fn a_gap_in_floats_is_nan() {
    let (_, data) = array::<f32>(&npz(clip(Stored::F32)), "samples.npy");
    assert!(data[6..16].iter().all(|v| v.is_nan()));
}

#[test]
fn pieces_of_one_gap_are_one_gap() {
    let values = |v: &[i16]| ValuesOwned::I16(v.to_vec());
    let source = samples(vec![channel("A", "V")], Stored::I16, 1000, vec![(3, values(&[])), (4, values(&[7]))]);
    let archive = npz(source);
    assert_eq!(array::<i16>(&archive, "samples.npy"), (vec![8, 1], vec![0, 0, 0, 0, 0, 0, 0, 7]));
    assert_eq!(array::<u64>(&archive, "missing.npy"), (vec![1, 2], vec![0, 7]));
}

#[test]
fn an_empty_span_is_an_empty_array() {
    let source = samples(vec![channel("A", "V")], Stored::I16, 1000, vec![]);
    let archive = npz(source);
    assert_eq!(array::<i16>(&archive, "samples.npy"), (vec![0, 1], vec![]));
    assert_eq!(array::<u64>(&archive, "missing.npy"), (vec![0, 2], vec![]));
}

#[test]
fn the_scale_stands_beside_the_stored_numbers() {
    let mut source = clip(Stored::I16);
    let ShapeOwned::Samples { channels, .. } = &mut source.track.shape else {
        panic!("samples")
    };
    channels[0].scale = Some(Scale {
        factor_num: 1,
        factor_den: 3,
        offset_num: -1,
        offset_den: u64::MAX,
    });
    let archive = npz(source);
    let (bytes, _) = entry(&archive, "scale.npy").unwrap();
    let mut rest = &bytes[..];
    let header = NpyHeader::from_reader(&mut rest).unwrap();
    assert_eq!(header.shape(), [2]);
    let descr = header.dtype().descr();
    for name in ["factor_num", "factor_den", "offset_num", "offset_den"] {
        assert!(descr.contains(name), "{descr}");
    }
    let got: Vec<u64> = rest.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
    assert_eq!(got, [1, 3, u64::MAX, u64::MAX, 1, 1, 0, 1], "-1 as <i8, then the channel without a scale");
    let (_, data) = array::<i16>(&archive, "samples.npy");
    assert_eq!(data[1], i16::MAX, "stored numbers");
    let text = facts(&archive);
    let line = "Channel 1 value: stored * 1/3 + -1/18446744073709551615, see scale.npy";
    assert!(text.lines().any(|l| l == line), "{text}");
    assert!(!text.contains("Channel 2 value"), "{text}");
}

#[test]
fn names_units_dates_and_facts_are_text() {
    let text = facts(&npz(clip(Stored::I24)));
    for line in [
        "Title: Bench run",
        "Track: Tone & \"gap\"",
        "Stored as: 24-bit signed integer, held in 32 bits",
        "Rate: 48000 Hz",
        "First frame: 2025-11-15T09:46:40Z UTC",
        "Channel 1: Left",
        "Channel 2 unit: V",
        "Artist: Znahar",
        "Gain: -6 dB",
        "Note: n/a",
    ] {
        assert!(text.lines().any(|l| l == line), "{line:?} not in {text}");
    }
    let off = with(order(&module(), "npz", "Bench run"), &OriginSettings { facts: false });
    let text = facts(&written(&module(), &off, clip(Stored::I24)));
    assert!(!text.contains("Znahar") && text.contains("Channel 1: Left"), "{text}");
}

#[test]
fn a_gap_is_told_before() {
    let order = order(&module(), "npz", "Bench run");
    let losses = check(&module(), &order, clip(Stored::I16)).unwrap().losses;
    let filled = LossOwned {
        place: Place::Track(0),
        kind: LossKind::Filled,
        text: "5 frames that were not recorded are written as 0; missing.npy says where.".to_owned(),
    };
    assert_eq!(losses, [filled]);
    let whole = samples(vec![channel("A", "V")], Stored::I16, 1000, vec![(0, ValuesOwned::I16(vec![1]))]);
    assert_eq!(check(&module(), &order, whole).unwrap().losses, []);
}

#[test]
fn a_track_without_a_count_is_refused() {
    let mut source = clip(Stored::I16);
    let ShapeOwned::Samples { frames, missing, .. } = &mut source.track.shape else {
        panic!("samples")
    };
    (*frames, *missing) = (None, None);
    let refused = check(&module(), &order(&module(), "npz", "Bench run"), source).unwrap_err();
    assert!(refused.to_string().contains("number of frames"), "{refused}");
}

#[test]
fn golden_file() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/small.npz");
    golden(path, &npz(clip(Stored::I16)));
}

/// `gaps` gaps of one frame, each before a recorded one.
fn gapped(gaps: usize) -> Recorded {
    let blocks = vec![(1, ValuesOwned::I16(vec![1])); gaps];
    samples(vec![channel("A", "V")], Stored::I16, 48_000, blocks)
}

#[test]
fn as_many_gaps_as_the_list_holds_are_written() {
    let (shape, _) = array::<u64>(&npz(gapped(GAPS_MAX)), "missing.npy");
    assert_eq!(shape, [GAPS_MAX as u64, 2]);
}

#[test]
#[should_panic(expected = "gaps")]
fn one_gap_more_is_refused() {
    npz(gapped(GAPS_MAX + 1));
}

#[test]
fn a_spectrogram_is_an_array_of_time_and_frequency() {
    let archive = npz(spectrogram());
    let (shape, levels) = array::<i16>(&archive, "values.npy");
    assert_eq!((shape, levels), (vec![3, 3], vec![-1000, -31, i16::MIN, -900, -30, -1, 0, 5, i16::MAX]));
    assert_eq!(array::<i64>(&archive, "time.npy"), (vec![3], vec![0, 16, 1032]));
    assert_eq!(array::<u64>(&archive, "clock.npy"), (vec![2], vec![1000, 1]));
    assert_eq!(array::<f64>(&archive, "axis.npy"), (vec![3], vec![0.0, 62.5, 125.0]));
    assert!(entry(&archive, "scale.npy").is_some(), "the levels are tenths");
    let facts = facts(&archive);
    for line in [
        "Axis 0: time, the tick each step starts at in time.npy",
        "Axis 1: Frequency in Hz, in axis.npy",
        "FFT size: 4 samples",
    ] {
        assert!(facts.contains(line), "{line}: {facts}");
    }
}

/// The facts `verdict` says of its archive, as texts.
fn said(source: Recorded) -> Vec<String> {
    let verdict = check(&module(), &order(&module(), "npz", "Bench run"), source).unwrap();
    verdict
        .about
        .into_iter()
        .map(|fact| format!("{}: {:?} {}", fact.name, fact.value, fact.unit))
        .collect()
}

#[test]
fn the_shape_the_type_and_the_size_are_said_before() {
    let shape = "Shape: Text(\"(10, 2)\") ";
    assert!(said(clip(Stored::I16)).iter().any(|said| said == shape), "{:?}", said(clip(Stored::I16)));
    assert!(said(clip(Stored::I16)).iter().any(|said| said == "Size: Int(40) B"));
    assert!(
        said(spectrogram()).iter().any(|said| said == "Shape: Text(\"(3, 3)\") "),
        "{:?}",
        said(spectrogram())
    );
}

/// The archive of `table` with the default settings.
fn npz_of(table: Table<'_>) -> Vec<u8> {
    written(&module(), &order(&module(), "npz", "Bench run"), table)
}

/// The type the array `name` states.
fn descr(archive: &[u8], name: &str) -> String {
    let (bytes, _) = entry(archive, name).unwrap();
    NpyHeader::from_reader(&bytes[..]).unwrap().dtype().descr()
}

/// The names of the arrays in their order.
fn names(archive: &[u8]) -> Vec<String> {
    let mut zip = ZipArchive::new(Cursor::new(archive)).unwrap();
    (0..zip.len()).map(|n| zip.by_index(n).unwrap().name().unwrap().into_owned()).collect()
}

/// Whole numbers stay whole: what is missing stands in an array beside them, and only there.
#[test]
fn a_table_is_an_array_for_each_column() {
    let archive = npz_of(every_kind());
    let gone = vec![false, false, true, true, true];
    assert_eq!(descr(&archive, "Frame.npy"), "'<u8'");
    assert_eq!(array::<u64>(&archive, "Frame.npy"), (vec![5], vec![1, u64::MAX, 0, 0, 0]));
    assert_eq!(array::<bool>(&archive, "Frame_missing.npy"), (vec![5], gone.clone()));
    assert_eq!(array::<bool>(&archive, "Ack.npy").1, [true, false, false, false, false]);
    assert_eq!(array::<bool>(&archive, "Ack_missing.npy").1, gone);
    assert_eq!(array::<String>(&archive, "Note.npy").1, ["plain", "=SUM(A1;\"B, C\")\nnext", "", "n/a", ""]);
    assert_eq!(array::<bool>(&archive, "Note_missing.npy").1, [false, false, true, false, false]);
    assert_eq!(array::<String>(&archive, "Data.npy").1, ["0aff", "", "", "", ""]);
}

/// A cell without a value is NaN in floats, so nothing stands beside them.
#[test]
fn numbers_with_a_point_need_no_array_of_what_is_missing() {
    let archive = npz_of(every_kind());
    let (_, mean) = array::<f64>(&archive, "Mean.npy");
    assert_eq!(mean[..2], [0.1, 5e-324]);
    assert!(mean[2].is_nan() && mean[4].is_nan());
    assert_eq!(mean[3].to_bits(), (-0.0_f64).to_bits());
    let (_, voltage) = array::<f64>(&archive, "Voltage.npy");
    assert_eq!(voltage[..2], [3.3, -12_345_678_901_234.568]);
    assert_eq!(array::<f64>(&archive, "Step.npy").1[..2], [11.718_75, 1.0 / 3.0]);
    assert_eq!(array::<f32>(&archive, "Level.npy").1[..2], [-60.1, f32::NEG_INFINITY]);
    for floats in ["Voltage", "Step", "Level", "Mean"] {
        assert!(entry(&archive, &format!("{floats}_missing.npy")).is_none(), "{floats} has NaN");
    }
}

#[test]
fn times_of_a_table_are_whole_nanoseconds() {
    const ZERO: i64 = 1_763_200_000_000_000_000;
    let archive = npz_of(every_kind());
    assert_eq!(descr(&archive, "Time.npy"), "'<i8'");
    let dated = [ZERO + 1_000_000_000, ZERO + 1_250_001_000, ZERO + 2_000_000_000, 0, 0];
    assert_eq!(array::<i64>(&archive, "Time.npy").1, dated);
    assert_eq!(array::<bool>(&archive, "Time_missing.npy").1, [false, false, false, true, true]);
    let mut table = every_kind();
    table.track.clock.wall_zero = None;
    let archive = npz_of(table);
    assert_eq!(array::<i64>(&archive, "Time.npy").1, [0, 250_001_000, 1_000_000_000, 0, 0]);
    let text = facts(&archive);
    assert!(text.lines().any(|line| line == "Column 1 unit: ns from the start of the recording"), "{text}");
}

#[test]
fn the_facts_name_the_array_the_unit_and_the_conditions() {
    let text = facts(&npz_of(every_kind()));
    for line in [
        "Rows: 5",
        "Column 1 unit: ns from 1970-01-01T00:00:00Z",
        "Column 2 array: Frame.npy",
        "Column 2 cells without a value: 3, true in Frame_missing.npy",
        "Column 3 unit: V",
        "Column 6 cells without a value: 2, NaN",
        "Averaged: true",
        "Date: n/a",
    ] {
        assert!(text.lines().any(|l| l == line), "{line:?} not in {text}");
    }
}

/// Names stay unique, also where a column is called as the array of what another one lacks.
#[test]
fn a_column_that_ends_in_missing_keeps_its_name() {
    let int = Kind::Int { min: 0, max: 9 };
    let columns = ["n", "n_missing", "n", "facts"].map(|name| column(name, "", int)).to_vec();
    let rows = vec![[1, 2, 3, 4].map(Cell::Int).to_vec(), vec![Cell::Empty; 4]];
    let archive = npz_of(Table::new(columns, rows));
    assert_eq!(
        names(&archive),
        [
            "n.npy",
            "n_missing_2.npy",
            "n_missing.npy",
            "n_missing_missing.npy",
            "n_2.npy",
            "n_2_missing.npy",
            "facts_2.npy",
            "facts_2_missing.npy",
            "facts.npy",
        ]
    );
    assert_eq!(array::<i64>(&archive, "n_missing.npy").1, [2, 0]);
    assert_eq!(array::<bool>(&archive, "n_missing_2.npy").1, [false, true]);
}

#[test]
fn a_column_with_every_value_has_no_array_beside() {
    let columns = vec![
        column("n", "", Kind::Int { min: -1, max: 1 }),
        column("note", "", Kind::Text { chars_max: None }),
    ];
    let archive = npz_of(Table::new(columns, vec![vec![Cell::Int(-1), Cell::Text("é🦀")]]));
    assert_eq!(names(&archive), ["n.npy", "note.npy", "facts.npy"]);
    assert_eq!(descr(&archive, "note.npy"), "'<U2'");
    assert_eq!(array::<String>(&archive, "note.npy").1, ["é🦀"]);
}

/// The end is written in parts, so a table larger than a step goes out whole.
#[test]
fn a_table_larger_than_a_step_is_written_whole() {
    const ROWS: i64 = 200_000;
    let columns = vec![
        column("n", "", Kind::Int { min: 0, max: ROWS.into() }),
        column("t", "", Kind::Text { chars_max: Some(9) }),
    ];
    let texts: Vec<String> = (0..ROWS).map(|n| format!("row {}", n % 1000)).collect();
    let rows = (0..ROWS).zip(&texts).map(|(n, text)| vec![Cell::Int(n.into()), Cell::Text(text)]).collect();
    let mut table = Table::new(columns, rows);
    table.piece = 1000;
    let archive = npz_of(table);
    assert_eq!(array::<i64>(&archive, "n.npy").1, (0..ROWS).collect::<Vec<_>>());
    assert_eq!(array::<String>(&archive, "t.npy").1, texts);
}

#[test]
fn what_a_table_loses_is_told_before() {
    let losses = check(&module(), &order(&module(), "npz", "Bench run"), every_kind()).unwrap().losses;
    let at = |place, kind| losses.iter().any(|loss| loss.place == place && loss.kind == kind);
    assert!(at(Place::Track(0), LossKind::Filled), "{losses:?}");
    assert!(at(Place::Part { track: 0, part: 2 }, LossKind::Rounded), "20 digits of a decimal: {losses:?}");
    assert!(at(Place::Part { track: 0, part: 8 }, LossKind::AsText), "bytes: {losses:?}");
    assert!(!losses.iter().any(|loss| loss.kind == LossKind::Renamed), "{losses:?}");
}
