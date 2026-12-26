//! Arrow files, read back by the reader of the arrow crates.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::io::Cursor;

use arrow_array::cast::AsArray as _;
use arrow_array::types::{
    DurationNanosecondType, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type, TimestampNanosecondType, UInt8Type,
    UInt16Type, UInt32Type, UInt64Type,
};
use arrow_array::{Array as _, ArrowPrimitiveType, RecordBatch};
use arrow_ipc::reader::FileReader;
use arrow_schema::{DataType, Schema, TimeUnit};
use eventfull_export_arrow::{Arrow, BATCH_ROWS_MAX, RUN_FACT};
use eventfull_export_host::{Cell, ExportError, Source};
use eventfull_export_module::api::{
    ColumnOwned, DataOwned, ExportErrorOwned, Kind, LossKind, RequestOwned, Role, SENTENCE_MAX, ScalarOwned, Scale, ShapeOwned, Stored,
    ValuesOwned,
};
use eventfull_export_module::settings::OriginSettings;
use eventfull_export_module::{Format as _, Module};
use eventfull_export_testkit::{Recorded, Table, channel, check, check_of, clip, column, every_kind, fact, files_of, order, samples, with};
use serde_json::{Value, json};

const NANOS: DataType = DataType::Duration(TimeUnit::Nanosecond);

fn module() -> Module {
    Module::new("tech.vhrd.arrow", "Arrow", "1.0.0", "MIT").format(Arrow)
}

/// A file as it is read back.
struct Read {
    schema: Schema,
    batches: Vec<RecordBatch>,
    footer: std::collections::HashMap<String, String>,
}

impl Read {
    fn of(file: Vec<u8>) -> Self {
        let reader = FileReader::try_new(Cursor::new(file), None).unwrap();
        let schema = reader.schema().as_ref().clone();
        let footer = reader.custom_metadata().clone();
        Self { schema, footer, batches: reader.map(Result::unwrap).collect() }
    }

    fn names(&self) -> Vec<&str> {
        self.schema.fields().iter().map(|field| field.name().as_str()).collect()
    }

    fn kind(&self, name: &str) -> &DataType {
        self.schema.field_with_name(name).unwrap().data_type()
    }

    fn told(&self, field: &str, key: &str) -> Option<&str> {
        self.schema.field_with_name(field).unwrap().metadata().get(key).map(String::as_str)
    }

    fn column<T: ArrowPrimitiveType>(&self, name: &str) -> Vec<Option<T::Native>> {
        let of = |batch: &RecordBatch| batch.column_by_name(name).unwrap().as_primitive::<T>().iter().collect::<Vec<_>>();
        self.batches.iter().flat_map(of).collect()
    }

    fn numbers<T: ArrowPrimitiveType>(&self, name: &str) -> Vec<T::Native> {
        self.column::<T>(name).into_iter().map(Option::unwrap).collect()
    }

    fn texts(&self, name: &str) -> Vec<Option<String>> {
        let of = |batch: &RecordBatch| {
            let texts = batch.column_by_name(name).unwrap().as_string::<i32>();
            texts.iter().map(|text| text.map(str::to_owned)).collect::<Vec<_>>()
        };
        self.batches.iter().flat_map(of).collect()
    }

    fn schema_text(&self, key: &str) -> String {
        self.schema.metadata.get(&format!("eventfull.{key}")).unwrap().clone()
    }

    fn schema_json(&self, key: &str) -> Value {
        serde_json::from_str(&self.schema_text(key)).unwrap()
    }

    fn footer(&self, key: &str) -> Value {
        serde_json::from_str(&self.footer[&format!("eventfull.{key}")]).unwrap()
    }
}

fn read_all(sources: Vec<Box<dyn Source + '_>>) -> Read {
    let [file] = <[Vec<u8>; 1]>::try_from(files_of(&module(), &order(&module(), "arrow", "Bench run"), sources)).unwrap();
    Read::of(file)
}

fn read<'a>(source: impl Source + 'a) -> Read {
    read_all(vec![Box::new(source)])
}

fn mono(blocks: Vec<(u64, Vec<i16>)>) -> Recorded {
    let blocks = blocks.into_iter().map(|(missing, v)| (missing, ValuesOwned::I16(v))).collect();
    samples(vec![channel("A", "V")], Stored::I16, 1000, blocks)
}

/// The end of a row.
fn end(name: &str) -> ColumnOwned {
    ColumnOwned { role: Role::End, ..column(name, "", Kind::Time) }
}

fn refusal(result: Result<impl Sized, ExportError>) -> String {
    match result {
        Err(ExportError::Module(ExportErrorOwned::Unfit { reason, .. })) => reason,
        Err(other) => panic!("another error: {other}"),
        Ok(_) => panic!("the format took it"),
    }
}

#[test]
fn the_module_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}

/// Reads the clip of `stored` back as `T`: ten frames of two channels, of which five in the middle are missing.
fn round_trip<T: ArrowPrimitiveType>(stored: Stored, of: fn(&ValuesOwned) -> Vec<T::Native>) {
    let source = clip(stored);
    let blocks = source.blocks.clone();
    let given: Vec<T::Native> = blocks
        .flat_map(|block| {
            let DataOwned::Samples { values, .. } = block else {
                panic!("samples")
            };
            of(&values)
        })
        .collect();
    let read = read(source);
    assert_eq!(read.names(), ["run", "frame", "Left", "Right"]);
    for (n, name) in ["Left", "Right"].into_iter().enumerate() {
        assert_eq!(read.kind(name), &T::DATA_TYPE, "{stored:?}");
        let expected: Vec<String> = given.iter().skip(n).step_by(2).map(|v| format!("{v:?}")).collect();
        let got: Vec<String> = read.numbers::<T>(name).iter().map(|v| format!("{v:?}")).collect();
        assert_eq!(got, expected, "{stored:?} {name}");
    }
}

macro_rules! round_trip {
    ($($stored:ident $variant:ident $t:ty),* $(,)?) => {
        $(round_trip::<$t>(Stored::$stored, |values| {
            let ValuesOwned::$variant(v) = values else { panic!("another type") };
            v.clone()
        });)*
    };
}

#[test]
fn every_type_is_read_back_as_stored() {
    round_trip!(
        I8 I8 Int8Type,
        U8 U8 UInt8Type,
        I16 I16 Int16Type,
        U16 U16 UInt16Type,
        I24 I32 Int32Type,
        I32 I32 Int32Type,
        U32 U32 UInt32Type,
        I64 I64 Int64Type,
        U64 U64 UInt64Type,
        F32 F32 Float32Type,
        F64 F64 Float64Type,
    );
}

#[test]
fn a_gap_is_a_jump_of_the_frame_and_is_listed() {
    let read = read(clip(Stored::I16));
    assert_eq!(read.numbers::<UInt64Type>("frame"), [0, 1, 2, 8, 9]);
    assert_eq!(read.numbers::<UInt16Type>("run"), [0; 5]);
    assert_eq!(read.footer("gaps"), json!([[0, 3, 5]]));
    assert_eq!(read.footer("gap_count"), json!(1));
    assert_eq!(read.footer("rows"), json!([5]));
}

#[test]
fn pieces_of_one_gap_are_one_gap() {
    let read = read(mono(vec![(3, vec![]), (4, vec![7]), (2, vec![])]));
    assert_eq!(read.numbers::<UInt64Type>("frame"), [7]);
    assert_eq!(read.footer("gaps"), json!([[0, 0, 7], [0, 8, 2]]));
}

#[test]
fn numbers_of_24_bits_keep_their_scale_beside_them() {
    let mut source = clip(Stored::I24);
    let ShapeOwned::Samples { channels, .. } = &mut source.track.shape else {
        panic!("samples")
    };
    channels[0].scale = Some(Scale {
        factor_num: 1,
        factor_den: 1 << 23,
        offset_num: -1,
        offset_den: 3,
    });
    let read = read(source);
    assert_eq!(read.kind("Left"), &DataType::Int32);
    assert_eq!((read.told("Left", "scale"), read.told("Left", "offset")), (Some("1/8388608"), Some("-1/3")));
    assert_eq!((read.told("Left", "unit"), read.told("Left", "bits")), (Some("V"), Some("24")));
    assert_eq!((read.told("Right", "scale"), read.told("Right", "bits")), (None, Some("24")));
}

#[test]
fn two_runs_are_told_apart_and_share_no_batch() {
    let mut second = mono(vec![(0, vec![4, 5]), (1, vec![6])]);
    second.track.source = "Recorder B".to_owned();
    second.track.facts = vec![fact(RUN_FACT, ScalarOwned::Text("Evening".to_owned()), "")];
    let mut first = mono(vec![(1, vec![1, 2, 3])]);
    first.track.clock.wall_zero = Some(1_763_200_000_000_000_000);
    let read = read_all(vec![Box::new(first), Box::new(second)]);
    assert_eq!(read.batches.iter().map(RecordBatch::num_rows).collect::<Vec<_>>(), [3, 3]);
    assert_eq!(read.numbers::<UInt16Type>("run"), [0, 0, 0, 1, 1, 1]);
    assert_eq!(read.numbers::<UInt64Type>("frame"), [1, 2, 3, 0, 1, 3]);
    assert_eq!(read.numbers::<Int16Type>("A"), [1, 2, 3, 4, 5, 6]);
    assert_eq!(read.footer("gaps"), json!([[0, 0, 1], [1, 2, 1]]));
    assert_eq!(read.footer("rows"), json!([3, 3]));
    let runs = read.schema_json("runs");
    assert_eq!((&runs[0]["run"], &runs[1]["run"]), (&json!(0), &json!(1)));
    assert_eq!(runs[0]["start_unix_ns"], json!(1_763_200_000_000_000_000_i64));
    assert!(runs[1]["start_unix_ns"].is_null(), "no date: {runs}");
    assert_eq!((&runs[1]["source"], &runs[1]["name"]), (&json!("Recorder B"), &json!("Evening")));
}

#[test]
fn a_run_without_samples_between_two_others_keeps_its_number() {
    let sources: Vec<Box<dyn Source>> = vec![
        Box::new(mono(vec![(0, vec![1])])),
        Box::new(mono(vec![])),
        Box::new(mono(vec![(0, vec![2])])),
    ];
    let read = read_all(sources);
    assert_eq!(read.numbers::<UInt16Type>("run"), [0, 2]);
    assert_eq!(read.footer("rows"), json!([1, 0, 1]));
}

#[test]
fn runs_with_other_columns_are_refused() {
    let first = || -> Box<dyn Source> { Box::new(mono(vec![(0, vec![1])])) };
    let refused = |other: Recorded| {
        let sources = [first(), Box::new(other)];
        refusal(check_of(&module(), &order(&module(), "arrow", "Bench run"), &sources))
    };
    let faster = samples(vec![channel("A", "V")], Stored::I16, 2000, vec![]);
    assert!(refused(faster).contains("another sample rate"));
    let wider = samples(vec![channel("A", "V")], Stored::I32, 1000, vec![]);
    assert!(refused(wider).contains("Export the runs one by one"));
    let table: Recorded = Recorded::of(every_kind());
    assert!(refused(table).contains("Export the runs one by one"));
}

#[test]
fn an_empty_range_is_a_file_with_its_columns() {
    let samples = read(mono(vec![]));
    assert_eq!(samples.names(), ["run", "frame", "A"]);
    assert_eq!(samples.batches, Vec::<RecordBatch>::new());
    assert_eq!((samples.footer("rows"), samples.footer("gaps")), (json!([0]), json!([])));
    let events = read(Table::new(vec![column("Time", "", Kind::Time), end("End")], vec![]));
    assert_eq!(events.names(), ["run", "start", "duration"]);
    assert_eq!(events.batches, Vec::<RecordBatch>::new());
}

#[test]
fn a_long_run_is_written_in_batches_of_a_bounded_size() {
    let count = BATCH_ROWS_MAX + 10;
    let values: Vec<i16> = (0..1000_i16).cycle().take(count).collect();
    let blocks = values.chunks(50_000).map(|part| (0, part.to_vec())).collect();
    let read = read(mono(blocks));
    assert_eq!(read.batches.iter().map(RecordBatch::num_rows).collect::<Vec<_>>(), [BATCH_ROWS_MAX, 10]);
    assert_eq!(read.numbers::<Int16Type>("A"), values);
}

#[test]
fn events_have_a_start_a_duration_and_typed_fields() {
    let columns = vec![
        column("Start", "", Kind::Time),
        end("End"),
        column("Level", "dB", Kind::F32),
        column("start", "", Kind::Int { min: 0, max: 255 }),
        column("Level", "", Kind::Text { chars_max: None }),
    ];
    // the second is still open; the third is late, and stays where the source gives it
    let rows = vec![
        vec![
            Cell::Time(1_000_500),
            Cell::Time(1_000_750),
            Cell::F32(-3.5),
            Cell::Int(1),
            Cell::Text("a"),
        ],
        vec![
            Cell::Time(1_002_000),
            Cell::NotRecorded,
            Cell::F32(0.0),
            Cell::Int(2),
            Cell::Text("b"),
        ],
        vec![
            Cell::Time(999_000),
            Cell::Time(999_000),
            Cell::NotRecorded,
            Cell::Int(3),
            Cell::Empty,
        ],
    ];
    let read = read(Table::new(columns, rows));
    assert_eq!(read.names(), ["run", "start", "duration", "Level", "field.start", "Level 2"]);
    assert_eq!((read.kind("start"), read.kind("duration")), (&NANOS, &NANOS));
    assert_eq!(read.numbers::<DurationNanosecondType>("start"), [500_000, 2_000_000, -1_000_000]);
    assert_eq!(read.column::<DurationNanosecondType>("duration"), [Some(250_000), None, Some(0)]);
    assert_eq!(read.column::<Float32Type>("Level"), [Some(-3.5), Some(0.0), None]);
    assert_eq!(read.numbers::<Int64Type>("field.start"), [1, 2, 3]);
    assert_eq!(read.texts("Level 2"), [Some("a".to_owned()), Some("b".to_owned()), None]);
    assert_eq!((read.told("Level", "unit"), read.told("Level", "about")), (Some("dB"), Some("The Level.")));
    assert_eq!(read.schema_text("kind"), "events");
}

#[test]
fn every_kind_of_cell_has_its_type() {
    let mut table = every_kind();
    table.track.clock.start = 0;
    let read = read(table);
    assert_eq!(read.kind("Frame"), &DataType::UInt64);
    assert_eq!(read.column::<UInt64Type>("Frame")[..2], [Some(1), Some(u64::MAX)]);
    assert_eq!(read.texts("Voltage")[..2], [Some("3.300".to_owned()), Some("-12345678901234.567890".to_owned())]);
    assert_eq!(read.texts("Step")[1], Some("1/3".to_owned()));
    assert_eq!(read.kind("Mean"), &DataType::Float64);
    assert_eq!(read.kind("Ack"), &DataType::Boolean);
    assert_eq!(read.kind("Data"), &DataType::Binary);
    let bytes = read.batches[0].column_by_name("Data").unwrap().as_binary::<i32>();
    assert_eq!((bytes.value(0), bytes.value(1)), (&[0x0a, 0xff][..], &[][..]));
    assert!(bytes.is_null(2));
    let note = read.texts("Note");
    assert_eq!(note[1].as_deref(), Some("=SUM(A1;\"B, C\")\nnext"), "no mark against formulas");
}

#[test]
fn a_moment_that_is_no_start_is_a_date() {
    let moment = ColumnOwned { role: Role::Value, ..column("Sent", "", Kind::Time) };
    let table = |wall_zero| {
        let mut table = Table::new(
            vec![column("Time", "", Kind::Time), moment.clone()],
            vec![vec![Cell::Time(1_000_000), Cell::Time(2)]],
        );
        table.track.clock.wall_zero = wall_zero;
        table
    };
    let dated = read(table(Some(5)));
    assert_eq!(dated.kind("Sent"), &DataType::Timestamp(TimeUnit::Nanosecond, Some("UTC".into())));
    assert_eq!(dated.numbers::<TimestampNanosecondType>("Sent"), [2005]);
    assert_eq!(read(table(None)).kind("Sent"), &NANOS, "the clock has no date");
}

#[test]
fn a_time_no_column_holds_is_null() {
    let mut table = Table::new(vec![column("Time", "", Kind::Time)], vec![vec![Cell::Time(i64::MAX)], vec![Cell::Time(1)]]);
    table.track.clock.start = 0;
    assert_eq!(read(table).column::<DurationNanosecondType>("start"), [None, Some(1000)]);
}

#[test]
fn the_file_says_where_it_is_from() {
    let mut source = clip(Stored::I16);
    source.track.source = "Recorder A".to_owned();
    source.track.facts = vec![fact("Gain", ScalarOwned::Int(6), "dB")];
    let told = read(source);
    assert_eq!(told.schema_text("version"), "1");
    assert_eq!(told.schema_text("kind"), "samples");
    assert_eq!(told.schema_text("title"), "Bench run");
    assert_eq!(told.schema_text("program"), "eventfull_export_testkit");
    assert_eq!(told.schema_text("rate"), "48000");
    let runs = told.schema_json("runs");
    assert_eq!(runs[0]["source"], json!("Recorder A"));
    assert_eq!(runs[0]["facts"], json!([{ "name": "Gain", "value": 6, "unit": "dB" }]));
}

#[test]
fn without_the_origin_no_device_and_no_facts_are_told() {
    let mut source = clip(Stored::I16);
    source.track.source = "Recorder A".to_owned();
    source.track.facts = vec![fact("Place", ScalarOwned::Text("Bench 7".to_owned()), "")];
    let order = with(order(&module(), "arrow", "Bench run"), &OriginSettings { facts: false });
    let [file] = <[Vec<u8>; 1]>::try_from(files_of(&module(), &order, vec![Box::new(source)])).unwrap();
    for secret in ["Recorder A", "Bench 7"] {
        assert!(!file.windows(secret.len()).any(|part| part == secret.as_bytes()), "{secret}");
    }
}

#[test]
fn a_loss_is_named_before_the_export() {
    let verdict = check(&module(), &order(&module(), "arrow", "Bench run"), every_kind()).unwrap();
    let kinds: Vec<LossKind> = verdict.losses.iter().map(|loss| loss.kind).collect();
    assert_eq!(kinds, [LossKind::AsText, LossKind::NotHeld]);
    let verdict = check(&module(), &order(&module(), "arrow", "Bench run"), clip(Stored::I24)).unwrap();
    assert!(verdict.losses.is_empty(), "samples are held as they are");
}

#[test]
fn the_types_of_long_columns_are_told_in_a_text_that_can_be_shown() {
    let channels = (0..20).map(|n| channel(&format!("{n}{}", "\u{b5}".repeat(100)), "V")).collect();
    let source = samples(channels, Stored::I16, 1000, vec![(0, ValuesOwned::I16(vec![0; 20]))]);
    let order = order(&module(), "arrow", "Bench run");
    // asked without the host, which would cut the text itself
    let request = RequestOwned {
        format: order.format,
        title: order.title,
        program: order.program,
        facts: order.facts,
        tracks: vec![source.track().clone()],
        settings: order.settings,
    };
    let about = Arrow.check(&request).unwrap().about;
    let types = about.iter().find(|fact| fact.name == "Types").unwrap();
    let ScalarOwned::Text(text) = &types.value else {
        panic!("no text: {types:?}")
    };
    assert!(text.len() <= SENTENCE_MAX, "{} bytes", text.len());
    assert!(text.starts_with("run UInt16, frame UInt64, 0\u{b5}") && text.ends_with('\u{2026}'), "{text}");
}
