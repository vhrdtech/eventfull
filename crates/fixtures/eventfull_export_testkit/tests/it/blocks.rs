//! Blocks that are not what the request said.

use eventfull_export_module::api::{
    BlockOwned, CanFlags, CanFramesOwned, CellState, CellsOwned, ChannelOwned, ColumnOwned, DataOwned, ExportErrorOwned, ExportModule,
    FilePlanOwned, FormatInfoOwned, GridStepsOwned, Kind, Level, LevelsOwned, Preview, Ratio, RequestOwned, Role, ShapeKind, ShapeOwned,
    Stored, Takes, ValuesOwned, VerdictOwned,
};
use eventfull_export_module::{End, Files, Format, Module, Result, Writer};
use eventfull_export_testkit::grid;
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::levels::track;

/// Takes everything and writes nothing.
struct Nothing;

impl Format for Nothing {
    fn info(&self) -> FormatInfoOwned {
        let takes = |shape| Takes { shape, tracks_max: 9 };
        FormatInfoOwned {
            id: "nothing".into(),
            label: "Nothing".into(),
            about: "Writes nothing.".into(),
            extensions: vec!["bin".into()],
            media_type: "application/octet-stream".into(),
            takes: [
                ShapeKind::Table,
                ShapeKind::Samples,
                ShapeKind::CanFrames,
                ShapeKind::Levels,
                ShapeKind::Grid,
            ]
            .map(takes)
            .to_vec(),
            preview: Preview::Rows,
            settings: vec![],
        }
    }
    fn check(&self, _: &RequestOwned) -> Result<VerdictOwned> {
        Ok(VerdictOwned {
            losses: vec![],
            files: vec![FilePlanOwned { suffix: String::new(), extension: "bin".into() }],
            about: vec![],
        })
    }
    fn begin(&self, _: RequestOwned, _: Files) -> Result<Box<dyn Writer>> {
        Ok(Box::new(Self))
    }
}

impl Writer for Nothing {
    fn block(&mut self, _: BlockOwned) -> Result<()> {
        Ok(())
    }
    fn end(&mut self) -> Result<End> {
        Ok(End::Done { losses: vec![] })
    }
}

/// Sends `blocks` of tracks of `shapes`, then the end; what is refused.
fn send(shapes: Vec<ShapeOwned>, blocks: Vec<(u16, DataOwned)>) -> Option<String> {
    let (module, cx) = (Module::new("tech.vhrd.nothing", "Nothing", "1", "MIT").format(Nothing), CallContext::local());
    let request = RequestOwned {
        format: "nothing".into(),
        title: String::new(),
        program: String::new(),
        facts: vec![],
        tracks: shapes.into_iter().map(track).collect(),
        settings: vec![],
    };
    let job = block_on(module.begin(&cx, request)).unwrap();
    for (track, data) in blocks {
        if let Err(e) = block_on(module.write(&cx, job, BlockOwned { track, data })) {
            assert!(matches!(e.api(), Some(ExportErrorOwned::BadBlock { .. })), "{e:?}");
            return Some(e.to_string());
        }
    }
    block_on(module.finish(&cx, job)).err().map(|e| e.to_string())
}

fn table(kinds: &[Kind], rows: Option<u64>) -> ShapeOwned {
    let column = |kind: &Kind| ColumnOwned {
        name: "C".into(),
        unit: String::new(),
        description: String::new(),
        role: Role::Value,
        kind: *kind,
    };
    ShapeOwned::Table { columns: kinds.iter().map(column).collect(), rows }
}

fn cells(values: ValuesOwned) -> CellsOwned {
    CellsOwned { states: vec![], values }
}

/// One column of `kind` with `cells`; whether it is taken.
fn takes(kind: Kind, cells: CellsOwned) -> bool {
    send(vec![table(&[kind], None)], vec![(0, DataOwned::Table(vec![cells]))]).is_none()
}

#[test]
fn values_are_of_their_columns_kind() {
    let int = Kind::Int { min: 5, max: 300 };
    assert!(takes(int, cells(ValuesOwned::U16(vec![5, 300]))));
    assert!(!takes(int, cells(ValuesOwned::U16(vec![4]))), "below the smallest");
    assert!(!takes(int, cells(ValuesOwned::I32(vec![5]))), "a wider type than the bounds need");
    let absent = CellsOwned {
        states: vec![CellState::NotRecorded],
        values: ValuesOwned::U16(vec![0]),
    };
    assert!(takes(int, absent), "a cell without a value has no bounds");
    let decimal = |mantissa| cells(ValuesOwned::Decimal { mantissas: vec![mantissa], exponents: vec![0] });
    assert!(takes(Kind::Decimal { digits_max: 3 }, decimal(-999)));
    assert!(!takes(Kind::Decimal { digits_max: 3 }, decimal(1000)));
    let ratio = |den| cells(ValuesOwned::Ratio { nums: vec![1], dens: vec![den] });
    assert!(takes(Kind::Ratio { den: 6 }, ratio(3)));
    assert!(!takes(Kind::Ratio { den: 6 }, ratio(4)) && !takes(Kind::Ratio { den: 6 }, ratio(0)));
}

#[test]
fn texts_are_whole_and_valid() {
    let text = |chars_max| Kind::Text { chars_max };
    let of = |ends: &[u32], bytes: &[u8]| cells(ValuesOwned::Bytes { ends: ends.to_vec(), bytes: bytes.to_vec() });
    assert!(takes(text(Some(2)), of(&[4, 4], "éé".as_bytes())), "two characters of four bytes, then none");
    assert!(!takes(text(Some(1)), of(&[4], "éé".as_bytes())));
    assert!(!takes(text(None), of(&[1, 4], "éé".as_bytes())), "a character cut in two");
    assert!(!takes(text(None), of(&[2], b"abc")), "bytes of no value");
    assert!(!takes(text(None), of(&[2, 1], b"ab")), "ends that go back");
    assert!(takes(Kind::Bytes { bytes_max: Some(1) }, of(&[1], &[0xff])));
}

#[test]
fn as_much_comes_as_the_request_said() {
    let kinds = [Kind::Bool, Kind::F64];
    let data = |n: usize| DataOwned::Table(vec![cells(ValuesOwned::Bool(vec![true; n])), cells(ValuesOwned::F64(vec![0.0; n]))]);
    assert_eq!(send(vec![table(&kinds, Some(3))], vec![(0, data(1)), (0, data(2))]), None);
    let more = send(vec![table(&kinds, Some(3))], vec![(0, data(4))]);
    assert_eq!(more.unwrap(), "More rows, frames, changes or steps than the request said.");
    let two = vec![table(&kinds, Some(3)), table(&kinds, None)];
    assert_eq!(send(two.clone(), vec![(0, data(3))]), None);
    assert_eq!(
        send(two.clone(), vec![(0, data(2)), (1, data(1))]).unwrap(),
        "Track 0 ends after 2 of 3 rows, frames, changes or steps."
    );
    assert!(
        send(two.clone(), vec![(0, data(3)), (1, data(1)), (0, data(1))]).is_some(),
        "a track that goes on after the next"
    );
    assert!(send(two, vec![(2, data(1))]).is_some(), "a track that is not there");
    let uneven = DataOwned::Table(vec![cells(ValuesOwned::Bool(vec![true])), cells(ValuesOwned::F64(vec![]))]);
    assert_eq!(send(vec![table(&kinds, None)], vec![(0, uneven)]).unwrap(), "Columns of different lengths.");
}

#[test]
fn samples_are_whole_frames_in_their_type() {
    let channel = || ChannelOwned {
        name: "L".into(),
        unit: String::new(),
        description: String::new(),
        scale: None,
    };
    let shape = |stored| ShapeOwned::Samples {
        channels: vec![channel(), channel()],
        stored,
        rate: Ratio { num: 48_000, den: 1 },
        first: 0,
        frames: Some(4),
        missing: None,
    };
    let data = |missing, values| (0, DataOwned::Samples { missing, values });
    assert_eq!(
        send(
            vec![shape(Stored::I16)],
            vec![data(1, ValuesOwned::I16(vec![0; 4])), data(1, ValuesOwned::I16(vec![]))]
        ),
        None
    );
    assert!(
        send(vec![shape(Stored::I16)], vec![data(0, ValuesOwned::I16(vec![0; 3]))]).is_some(),
        "half a frame"
    );
    assert!(
        send(vec![shape(Stored::I16)], vec![data(0, ValuesOwned::I32(vec![0; 8]))]).is_some(),
        "another type"
    );
    assert!(
        send(vec![shape(Stored::I24)], vec![data(0, ValuesOwned::I32(vec![1 << 23; 8]))]).is_some(),
        "more than 24 bits"
    );
    assert!(
        send(vec![shape(Stored::I16)], vec![data(u64::MAX, ValuesOwned::I16(vec![0; 8]))]).is_some(),
        "no overflow"
    );
}

#[test]
fn can_frames_state_what_they_hold() {
    let shape = || ShapeOwned::CanFrames { buses: vec!["A".into()], frames: None };
    let good = || CanFramesOwned {
        ticks: vec![1, 1],
        buses: vec![0, 0],
        ids: vec![0x7ff, 0x1fff_ffff],
        flags: vec![
            CanFlags::default(),
            CanFlags { extended: true, remote: true, ..CanFlags::default() },
        ],
        lens: vec![2, 8],
        ends: vec![2, 2],
        bytes: vec![1, 2],
    };
    let refused = |change: fn(&mut CanFramesOwned)| {
        let mut frames = good();
        change(&mut frames);
        send(vec![shape()], vec![(0, DataOwned::CanFrames(frames))]).is_some()
    };
    assert!(!refused(|_| {}));
    assert!(refused(|f| f.ids[0] = 0x800), "12 bits");
    assert!(refused(|f| f.buses[1] = 1));
    assert!(refused(|f| f.lens[0] = 3), "another length than its data");
    assert!(refused(|f| f.ticks[1] = 0), "times that go back");
    assert!(refused(|f| f.bytes.push(3)), "data of no frame");
    assert!(refused(|f| f.lens.truncate(1)));
    let two = vec![
        (0, DataOwned::CanFrames(good())),
        (0, DataOwned::CanFrames(CanFramesOwned { ticks: vec![0, 9], ..good() })),
    ];
    assert!(send(vec![shape()], two).is_some(), "times that go back from block to block");
}

#[test]
fn levels_end_with_their_track() {
    let shape = || ShapeOwned::Levels { signals: vec!["A".into()], changes: None, end: 5 };
    let data = |tick, signal| {
        let levels = LevelsOwned {
            ticks: vec![tick],
            signals: vec![signal],
            levels: vec![Level::NotRecorded],
        };
        vec![(0, DataOwned::Levels(levels))]
    };
    assert_eq!(send(vec![shape()], data(5, 0)), None);
    assert!(send(vec![shape()], data(6, 0)).is_some(), "after the end");
    assert!(send(vec![shape()], data(5, 1)).is_some(), "no such signal");
}

#[test]
fn a_grid_is_whole_steps_in_the_order_of_time() {
    let steps = |ticks: Vec<i64>, values: Vec<i16>| vec![(0, DataOwned::Grid(GridStepsOwned { ticks, values: ValuesOwned::I16(values) }))];
    let shape = |places| match grid(Stored::I16, places, vec![], ValuesOwned::I16(vec![])).track.shape {
        ShapeOwned::Grid { cell, stored, axis, .. } => ShapeOwned::Grid { cell, stored, axis, steps: None },
        other => other,
    };
    assert_eq!(send(vec![shape(2)], steps(vec![1, 5], vec![1, 2, 3, 4])), None);
    assert!(send(vec![shape(2)], steps(vec![1, 5], vec![1, 2, 3])).is_some(), "half a step");
    assert!(send(vec![shape(2)], steps(vec![1], vec![1, 2, 3, 4])).is_some(), "a step without a time");
    assert!(send(vec![shape(2)], steps(vec![5, 1], vec![1, 2, 3, 4])).is_some(), "times that go back");
}
