use std::fmt::Debug;

use eventfull_export_api::{
    AxisOwned, BLOCK_BYTES_MAX, BlockOwned, CanFlags, CanFramesOwned, CellState, CellsOwned, ChannelOwned, Clock, ColumnOwned, DataOwned,
    ExportErrorOwned, FactOwned, FilePlanOwned, GridStepsOwned, Kind, Level, LevelsOwned, LossKind, LossOwned, NextOwned, Parts,
    PieceOwned, Place, Ratio, RecordedInput, RecordedOwned, RequestOwned, Role, ScalarOwned, Scale, ShapeOwned, StepOwned, Stored,
    TrackOwned, ValuesOwned, VerdictOwned,
};
use eventfull_module_api::GroupValueOwned;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

fn survives<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + Debug>(value: &T) {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    assert_eq!(&T::from_ww_bytes_owned(&bytes).expect("decodes"), value);
}

fn track(shape: ShapeOwned) -> TrackOwned {
    let facts = [
        ScalarOwned::NotRecorded,
        ScalarOwned::Bool(true),
        ScalarOwned::Int(i128::MIN),
        ScalarOwned::Decimal { mantissa: -15, exponent: -1 },
        ScalarOwned::Ratio { num: 1, den: 3 },
        ScalarOwned::F64(0.1),
        ScalarOwned::Text("n\u{e4}he".into()),
        ScalarOwned::Bytes(vec![0, 255]),
        ScalarOwned::Time(i64::MIN),
    ];
    TrackOwned {
        name: "Track".into(),
        source: String::new(),
        clock: Clock {
            ticks_per_second: Ratio { num: 1_000_000_000, den: 1 },
            start: -5,
            wall_zero: Some(1_700_000_000_000_000_000),
        },
        facts: facts.into_iter().map(|value| FactOwned { name: "Fact".into(), value, unit: "V".into() }).collect(),
        shape,
    }
}

#[test]
fn a_request_with_every_shape_survives_the_wire() {
    let kinds = [
        Kind::Bool,
        Kind::Int { min: i128::MIN, max: i128::MAX },
        Kind::Decimal { digits_max: 38 },
        Kind::Ratio { den: u64::MAX },
        Kind::F32,
        Kind::F64,
        Kind::Text { chars_max: Some(9) },
        Kind::Bytes { bytes_max: None },
        Kind::Time,
    ];
    let column = |kind| ColumnOwned {
        name: "Column".into(),
        unit: String::new(),
        description: "What it is.".into(),
        role: Role::Start,
        kind,
    };
    let scale = Scale { factor_num: -5, factor_den: 1024, offset_num: 1, offset_den: 3 };
    let channel = ChannelOwned {
        name: "A".into(),
        unit: "V".into(),
        description: String::new(),
        scale: Some(scale),
    };
    let input = |shift| RecordedInput { first_item: 7, end_item: u64::MAX, shift };
    let tracks = vec![
        track(ShapeOwned::SampleBlocks {
            channels: vec![channel.clone()],
            stored: Stored::I16,
            rate: Ratio { num: 61_440_000, den: 1001 },
            first: i64::MIN,
            frames: Some(9),
            missing: None,
            recorded: RecordedOwned {
                parts: Parts::Iq,
                held: 4,
                picked: vec![3, 0],
                is_scaled: true,
                inputs: vec![input(i64::MIN), input(0)],
            },
        }),
        track(ShapeOwned::Table {
            columns: kinds.into_iter().map(column).collect(),
            rows: Some(u64::MAX),
        }),
        track(ShapeOwned::Samples {
            channels: vec![channel],
            stored: Stored::I24,
            rate: Ratio { num: 44_100, den: 1 },
            first: 7,
            frames: None,
            missing: Some(3),
        }),
        track(ShapeOwned::CanFrames { buses: vec!["CAN 1".into()], frames: Some(1) }),
        track(ShapeOwned::Levels { signals: vec!["CS".into()], changes: None, end: 99 }),
        track(ShapeOwned::Grid {
            cell: ChannelOwned {
                name: "Level".into(),
                unit: "dBFS".into(),
                description: String::new(),
                scale: None,
            },
            stored: Stored::I16,
            axis: AxisOwned {
                name: "Frequency".into(),
                unit: "Hz".into(),
                description: String::new(),
                places: 513,
                first: -9,
                step: 46_875,
                den: 1000,
            },
            steps: Some(7),
        }),
    ];
    survives(&RequestOwned {
        format: "mf4".into(),
        title: "Run 1".into(),
        program: "scopewright 0.1.0".into(),
        facts: vec![],
        tracks,
        settings: vec![GroupValueOwned { group: "eventfull.text".into(), value: vec![1, 2] }],
    });
}

#[test]
fn blocks_survive_the_wire() {
    let values = [
        ValuesOwned::Bool(vec![true, false, true]),
        ValuesOwned::I8(vec![i8::MIN]),
        ValuesOwned::U8(vec![u8::MAX]),
        ValuesOwned::I16(vec![i16::MIN]),
        ValuesOwned::U16(vec![u16::MAX]),
        ValuesOwned::I32(vec![i32::MIN]),
        ValuesOwned::U32(vec![u32::MAX]),
        ValuesOwned::I64(vec![i64::MIN]),
        ValuesOwned::U64(vec![u64::MAX]),
        ValuesOwned::I128(vec![i128::MIN]),
        ValuesOwned::F32(vec![f32::MIN_POSITIVE]),
        ValuesOwned::F64(vec![f64::INFINITY]),
        ValuesOwned::Decimal { mantissas: vec![i128::MAX], exponents: vec![i8::MIN] },
        ValuesOwned::Ratio { nums: vec![-1], dens: vec![3] },
        ValuesOwned::Bytes { ends: vec![0, 2], bytes: vec![1, 2] },
    ];
    let states = vec![CellState::Value, CellState::Empty, CellState::NotRecorded];
    let cells = values.into_iter().map(|values| CellsOwned { states: states.clone(), values }).collect();
    survives(&BlockOwned { track: 0, data: DataOwned::Table(cells) });
    survives(&BlockOwned {
        track: 1,
        data: DataOwned::Samples { missing: 9, values: ValuesOwned::I32(vec![-1, 1]) },
    });
    let flags = CanFlags { extended: true, rate_switch: true, ..CanFlags::default() };
    survives(&BlockOwned {
        track: 2,
        data: DataOwned::CanFrames(CanFramesOwned {
            ticks: vec![5],
            buses: vec![0],
            ids: vec![0x1fff_ffff],
            flags: vec![flags],
            lens: vec![2],
            ends: vec![2],
            bytes: vec![0xaa, 0x55],
        }),
    });
    survives(&BlockOwned {
        track: 4,
        data: DataOwned::Grid(GridStepsOwned { ticks: vec![7], values: ValuesOwned::I16(vec![-1, 1]) }),
    });
    survives(&BlockOwned {
        track: 3,
        data: DataOwned::Levels(LevelsOwned {
            ticks: vec![1, 2, 3],
            signals: vec![0, 0, 0],
            levels: vec![Level::Low, Level::High, Level::NotRecorded],
        }),
    });
}

#[test]
fn answers_survive_the_wire() {
    let loss = |place, kind| LossOwned { place, kind, text: "Times are rounded to 1 ms.".into() };
    survives(&VerdictOwned {
        losses: vec![
            loss(Place::Export, LossKind::Rounded),
            loss(Place::Part { track: 1, part: 2 }, LossKind::ReadRounded),
        ],
        files: vec![FilePlanOwned { suffix: String::new(), extension: "csv".into() }],
        about: vec![FactOwned {
            name: "Size".into(),
            value: ScalarOwned::Int(44),
            unit: "B".into(),
        }],
    });
    let nexts = [
        NextOwned::Block,
        NextOwned::Take { done_permille: Some(500) },
        NextOwned::Done { losses: vec![loss(Place::Track(3), LossKind::Cut)] },
    ];
    for next in nexts {
        let piece = PieceOwned { file: 1, at: u64::MAX, bytes: vec![1, 2, 3] };
        survives(&StepOwned { pieces: vec![piece], next });
    }
    survives(&ExportErrorOwned::Unfit { place: Place::Track(0), reason: "Takes samples only.".into() });
}

#[test]
fn an_error_reads_as_a_sentence() {
    let setting = ExportErrorOwned::Setting {
        group: "eventfull.csv".into(),
        field: "separator".into(),
        reason: "A comma cannot be both.".into(),
    };
    assert_eq!(setting.to_string(), "A comma cannot be both. (setting separator of eventfull.csv)");
    assert_eq!(
        ExportErrorOwned::Busy { jobs_max: 2 }.to_string(),
        "the module already writes 2 exports, the most it can"
    );
}

#[test]
fn the_largest_block_fits_a_message() {
    // booleans count as a byte each, texts of no characters as their ends: the encodings furthest from their size
    let largest = [
        ValuesOwned::I128(vec![i128::MIN; BLOCK_BYTES_MAX / 16]),
        ValuesOwned::U32(vec![u32::MAX; BLOCK_BYTES_MAX / 4]),
        ValuesOwned::Bytes { ends: vec![u32::MAX; BLOCK_BYTES_MAX / 4], bytes: vec![] },
    ];
    for values in largest {
        assert_eq!(values.size(), BLOCK_BYTES_MAX);
        let block = BlockOwned {
            track: 0,
            data: DataOwned::Table(vec![CellsOwned { states: vec![], values }]),
        };
        assert!(block.to_ww_bytes_owned().expect("encodes").len() < 2 * BLOCK_BYTES_MAX);
    }
}
