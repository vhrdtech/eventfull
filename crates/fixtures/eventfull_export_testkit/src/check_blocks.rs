//! The test every module passes whose formats take recorded blocks.

use core::ops::ControlFlow;
use std::cell::Cell;
use std::io::Cursor;

use eventfull_export_host::{BlockExporter, BlockModule, BlockSource, ExportError, Exporter, Order, Output, Pace};
use eventfull_export_module::api::{ExportErrorOwned, Parts, SENTENCE_MAX, ScalarOwned, ShapeKind, ShapeOwned, Stored, ValuesOwned};
use eventfull_export_module::feed::SampleValues;
use wire_weaver::CallContext;
use ww_tape::Magnitude;
use ww_tape::bank::LevelsDefOwned;

use crate::cases::{NAME, STORED};
use crate::check::{api, order, reason, refused, request, shown};
use crate::clip::values;
use crate::on;
use crate::stored::{StoredTrack, Take};
use crate::stored_bank::{BankEnd, BankOp, BankTake, bank_name, bank_scope, bank_signal};
use crate::table::fact;

/// Points of a small export at which it is stopped.
const STOPS_MAX: usize = 200;

/// Checks that `module` keeps the contract, with every format it has that takes
/// [recorded blocks](ShapeKind::SampleBlocks):
///
/// - Real samples and I/Q pairs of every type are written, or refused with a reason. `check` and `begin` agree.
/// - So are ones that are scaled, a part of the channels, a part of the time, a gap at the end and a length nobody knows.
/// - A file does not depend on how the recording is cut into blocks.
/// - An export stopped at any point is gone, and the module writes the next one as before.
///
/// A format that takes [signals of a bank](ShapeKind::SignalBlocks) is checked with a bank of every level, buses, scopes
/// and a gap, with one whose names would end a line of a text file, and with one that holds no change: each is written or
/// refused with a reason, does not depend on the cut, and is gone when stopped.
///
/// Settings are the defaults. [check_module](crate::check_module) checks the formats that take columns.
///
/// # Panics
///
/// When the module does otherwise, with what it did, or when no format of it takes recorded blocks.
pub fn check_blocks(module: &dyn BlockModule) {
    let clock = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("a runtime");
    clock.block_on(async {
        let cx = CallContext::local();
        let (shape, formats) = shown(module.calls(), &cx).await;
        let takes = |shape| move |takes: &eventfull_export_module::api::Takes| takes.shape == shape;
        let mut checked = 0;
        for info in formats.iter().filter(|info| info.takes.iter().any(takes(ShapeKind::SampleBlocks))) {
            Checked { module, cx: &cx, order: order(&shape, info) }.all().await;
            checked += 1;
        }
        for info in formats.iter().filter(|info| info.takes.iter().any(takes(ShapeKind::SignalBlocks))) {
            Checked { module, cx: &cx, order: order(&shape, info) }.banks().await;
            checked += 1;
        }
        assert!(checked > 0, "no format takes recorded blocks");
    });
}

struct Checked<'a> {
    module: &'a dyn BlockModule,
    cx: &'a CallContext,
    order: Order,
}

type Answer = Result<Vec<Vec<u8>>, ExportErrorOwned>;

impl Checked<'_> {
    fn exporter(&self) -> BlockExporter<'_> {
        Exporter::new(self.module.calls(), self.cx).over_blocks(self.module)
    }

    async fn all(&self) {
        let plain = take(Stored::I16, Parts::Iq);
        let written = self.same_however_cut("a plain track", &plain, |_| {}).await;
        let written = written.unwrap_or_else(|e| panic!("{}: a plain track is refused: {e:?}", self.order.format));
        for stored in STORED.into_iter().filter(|stored| *stored != Stored::I24) {
            for parts in [Parts::Real, Parts::Iq] {
                self.same_however_cut(&format!("{parts:?} samples of {stored:?}"), &take(stored, parts), |_| {})
                    .await
                    .ok();
            }
        }
        let scaled = Take { scales: [-3, -6].map(Magnitude::pow10).to_vec(), ..plain.clone() };
        self.same_however_cut("a scale for each run", &scaled, |track| {
            let ShapeOwned::SampleBlocks { stored, recorded, .. } = &mut track.track.shape else {
                return;
            };
            (*stored, recorded.is_scaled) = (Stored::F64, true);
        })
        .await
        .ok();
        self.same_however_cut("one channel of two", &plain, |track| {
            let (_, _, channels, recorded) = track.shape();
            channels.remove(0);
            recorded.picked.remove(0);
        })
        .await
        .ok();
        self.same_however_cut("a gap at the end", &plain, |track| {
            let (frames, missing, ..) = track.shape();
            (*frames, *missing) = (frames.map(|n| n + 7), missing.map(|n| n + 7));
        })
        .await
        .ok();
        self.same_however_cut("a length nobody knows", &plain, |track| {
            let (frames, missing, ..) = track.shape();
            (*frames, *missing) = (None, None);
        })
        .await
        .ok();
        self.same_however_cut("facts and names at their bounds", &plain, awkward).await.ok();
        self.stopped(&plain.in_memory(), &written).await;
        self.gone(&plain.in_memory()).await;
        assert_eq!(
            self.write("a plain track", plain.in_memory()).await,
            Ok(written),
            "{}: later the same track",
            self.order.format
        );
    }

    async fn banks(&self) {
        let plain = bank();
        let mut hostile = plain.clone();
        for scope in &mut hostile.def.scopes {
            NAME.clone_into(&mut scope.name);
            NAME.clone_into(&mut scope.kind);
        }
        for name in &mut hostile.def.names {
            NAME.clone_into(&mut name.name);
        }
        for signal in &mut hostile.def.signals {
            NAME.clone_into(&mut signal.type_name);
        }
        let empty = BankTake { runs: vec![(Vec::new(), 100)], ..plain.clone() };
        for (case, take) in [
            ("a plain bank", &plain),
            ("names at their bounds", &hostile),
            ("an empty bank", &empty),
        ] {
            let whole = self.write(case, take.in_memory()).await;
            let cut = BankTake { is_cut_often: true, ..take.clone() };
            let cut = self.write(case, cut.in_memory()).await;
            assert!(whole == cut, "{}, {case}: a chunk for each change gives another answer", self.order.format);
        }
        let written = self.write("a plain bank", plain.in_memory()).await;
        let written = written.unwrap_or_else(|e| panic!("{}: a plain bank is refused: {e:?}", self.order.format));
        self.stopped(&plain.in_memory(), &written).await;
        self.gone(&plain.in_memory()).await;
    }

    async fn same_however_cut(&self, case: &str, take: &Take, change: impl Fn(&mut StoredTrack)) -> Answer {
        let of = |chunk| {
            let mut track = Take { chunk, ..take.clone() }.in_memory();
            change(&mut track);
            track
        };
        let whole = self.write(case, of(10_000)).await;
        let cut = self.write(case, of(1)).await;
        assert!(whole == cut, "{}, {case}: blocks of one frame give another answer", self.order.format);
        whole
    }

    async fn write<S: BlockSource + Clone + 'static>(&self, case: &str, track: S) -> Answer {
        let name = format!("{}, {case}", self.order.format);
        let described = track.track().clone();
        let mut sources: [Box<dyn BlockSource>; 1] = [Box::new(track.clone())];
        let request = || request(&self.order, [&described]);
        let exporter = self.exporter();
        let answered = api(self.module.calls().check(self.cx, request()).await, &name);
        let shown = refused(exporter.check(&self.order, &sources).await, &name);
        assert_eq!(answered, shown, "{name}: a text cannot be shown, or a place is not in the request");
        let verdict = match shown {
            Ok(verdict) => verdict,
            Err(e) => {
                let begun = api(self.module.calls().begin(self.cx, request()).await, &name);
                assert_eq!(begun, Err(e.clone()), "{name}: begin answers otherwise than check");
                assert!(!reason(&e).trim().is_empty(), "{name}: refused without a reason: {e:?}");
                return Err(e);
            }
        };
        for loss in &verdict.losses {
            let is_told = !loss.text.trim().is_empty() && loss.text.len() <= SENTENCE_MAX;
            assert!(is_told, "{name}: a loss without a sentence: {loss:?}");
        }
        let done = self.export(&mut sources, verdict.files.len(), &on).await;
        Ok(done.unwrap_or_else(|e| panic!("{name}: check takes it, and the export fails: {e}")))
    }

    async fn export(&self, sources: &mut [Box<dyn BlockSource + '_>], files: usize, pace: Pace<'_>) -> Result<Vec<Vec<u8>>, ExportError> {
        let mut files = vec![Cursor::new(Vec::new()); files];
        let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
        self.exporter().export_to(&self.order, sources, outputs, pace).await?;
        Ok(files.into_iter().map(Cursor::into_inner).collect())
    }

    /// Stops an export at each of its steps, and then writes it to its end.
    async fn stopped<S: BlockSource + Clone + 'static>(&self, track: &S, written: &[Vec<u8>]) {
        for stop_at in 0..STOPS_MAX {
            let asked = Cell::new(0);
            let pace = |_| {
                asked.set(asked.get() + 1);
                if asked.get() > stop_at {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            };
            let mut sources: [Box<dyn BlockSource>; 1] = [Box::new(track.clone())];
            match self.export(&mut sources, written.len(), &pace).await {
                Err(ExportError::Stopped) => {}
                Err(e) => panic!("{}: stopped at step {stop_at}: {e}", self.order.format),
                Ok(files) => {
                    assert!(files == written, "{}: another file after exports that were stopped", self.order.format);
                    return;
                }
            }
        }
        panic!("{}: a plain track takes more than {STOPS_MAX} steps", self.order.format);
    }

    /// A call for bytes out of its turn ends the export, and what ended is not there any more.
    async fn gone<S: BlockSource>(&self, track: &S) {
        let (name, calls) = (&self.order.format, self.module.calls());
        let job = api(calls.begin(self.cx, request(&self.order, [track.track()])).await, name).expect("a request the format takes");
        let answered = api(calls.give(self.cx, job, 7).await, name);
        assert!(
            matches!(answered, Err(ExportErrorOwned::BadBlock { .. })),
            "{name}: a call out of its turn: {answered:?}"
        );
        let answered = api(calls.give(self.cx, job, 0).await, name);
        assert!(answered == Err(ExportErrorOwned::NoJob), "{name}: the export is still there: {answered:?}");
        calls.cancel(self.cx, job).await.unwrap_or_else(|e| panic!("{name}: cancel: {e}"));
    }
}

/// Four signals in two scopes, every level, a gap of one signal, and two runs.
fn bank() -> BankTake {
    use BankOp::{Lose, Set};
    let def = LevelsDefOwned {
        signals: vec![
            bank_signal(1, "wire"),
            bank_signal(1, "reg"),
            bank_signal(8, "std_logic_vector"),
            bank_signal(70, ""),
        ],
        scopes: vec![bank_scope(0, "top", "module"), bank_scope(1, "core", "")],
        names: vec![
            bank_name(0, 1, "clk", None),
            bank_name(0, 2, "clk", None),
            bank_name(1, 2, "ready", None),
            bank_name(2, 2, "data", Some((7, 0))),
        ],
        value_names: Vec::new(),
        early: 0,
    };
    let first = vec![
        Set(0, 10, "0"),
        Set(1, 10, "z"),
        Set(2, 10, "0000xxzz"),
        Set(0, 20, "1"),
        Set(1, 20, "x"),
        Set(2, 30, "LHWU-01z"),
        Set(0, 30, "0"),
        Lose(1, 40),
        Set(0, 50, "1"),
        Set(1, 60, "1"),
    ];
    let second = vec![Set(0, 200, "0"), Set(1, 200, "1"), Set(2, 210, "11111111")];
    BankTake {
        def,
        runs: vec![(first, 100), (second, 300)],
        ends: BankEnd::Closed,
        is_cut_often: false,
    }
}

/// Two channels in two runs: 3 frames, 5 missing, 2 frames, and after 4 more the first frames again.
fn take(stored: Stored, parts: Parts) -> Take {
    let (first, second) = values(stored);
    let widen = |values| widened(&values, parts.count().unwrap_or(1));
    let (first, second) = (widen(first), widen(second));
    let at = |frame: i64| 1_000_000 + frame * 1000;
    Take {
        runs: vec![vec![(at(0), first.clone()), (at(8), second)], vec![(at(14), first)]],
        ..Take::of(parts, 2, 1_000_000, Vec::<i16>::new())
    }
}

/// `values` as recorded, each number followed by itself where a sample holds `parts` of them.
fn widened(values: &ValuesOwned, parts: usize) -> SampleValues {
    macro_rules! each {
        ($($name:ident),*) => {
            match values {
                $(ValuesOwned::$name(v) => v.iter().flat_map(|value| core::iter::repeat_n(*value, parts)).collect::<Vec<_>>().into(),)*
                other => panic!("no samples: {other:?}"),
            }
        };
    }
    each!(I8, U8, I16, U16, I32, U32, I64, U64, F32, F64)
}

fn awkward(track: &mut StoredTrack) {
    NAME.clone_into(&mut track.track.name);
    NAME.clone_into(&mut track.track.source);
    track.track.clock.wall_zero = None;
    track.track.facts = vec![
        fact("", ScalarOwned::NotRecorded, ""),
        fact("Decimal", ScalarOwned::Decimal { mantissa: i128::MAX, exponent: i8::MIN }, "V"),
        fact("Not a number", ScalarOwned::F64(f64::NAN), ""),
        fact(NAME, ScalarOwned::Text(NAME.to_owned()), NAME),
        fact("Last", ScalarOwned::Time(i64::MAX), ""),
    ];
    for channel in track.shape().2 {
        NAME.clone_into(&mut channel.name);
        NAME.clone_into(&mut channel.unit);
    }
}
