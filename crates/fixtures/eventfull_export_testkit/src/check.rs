//! The test every module passes.

use core::ops::ControlFlow;
use std::cell::Cell;
use std::io::Cursor;

use eventfull_export_host::{ExportError, Exporter, Order, Output, Source, held, split_off};
use eventfull_export_module::api::{
    BlockOwned, CONTRACT, ExportErrorOwned, ExportModuleDyn, FormatInfoOwned, Formats, FormatsOwned, JobId, RequestOwned, SENTENCE_MAX,
    ShapeKind, Takes, TrackOwned,
};
use eventfull_export_module::module_api::{GroupValueOwned, Shape, ShapeOwned as ModuleShape};
use eventfull_program_testkit::check_shape;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;
use wire_weaver::shrink_wrap::prelude::*;

use crate::cases::{bounds, largest, other, plain};
use crate::on;
use crate::recorded::Recorded;

/// Exports begun and dropped one after the other: more than a module that forgets to end them can hold.
const DROPPED: usize = 100;
/// Points of a small export at which it is stopped.
const STOPS_MAX: usize = 200;

/// Checks that `module` keeps the contract, with every format it has and every shape each of them takes:
///
/// - What it says about itself is what an app accepts, and an app can read the model of every settings group.
/// - A plain track of the shape is written; one at the bounds of the contract is written, or refused with a reason.
///   `check` and `begin` agree.
/// - Texts can be shown, files have no holes, and steps are not larger than allowed.
/// - A file does not depend on how the data is cut into blocks: rows one by one give the same bytes as large blocks.
/// - Another block than the request said is refused, and so is an end before the last row.
/// - An export stopped at any point is gone, and the module writes the next one as before.
///
/// Formats of recorded blocks are left out: [check_blocks](crate::check_blocks) checks them.
///
/// Settings are the defaults. A format's own tests check other ones, what is in the files and which losses are named.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_module(module: &dyn ExportModuleDyn) {
    let cx = CallContext::local();
    let (shape, formats) = block_on(shown(module, &cx));
    for info in &formats {
        for takes in info
            .takes
            .iter()
            .filter(|takes| !matches!(takes.shape, ShapeKind::SampleBlocks | ShapeKind::SignalBlocks))
        {
            Checked { module, cx: &cx, order: order(&shape, info), takes: *takes }.all();
        }
    }
}

/// What `module` says about itself, checked as an app does, and its formats.
pub(crate) async fn shown(module: &dyn ExportModuleDyn, cx: &CallContext) -> (ModuleShape, Vec<FormatInfoOwned>) {
    let shape = module.module().shape(cx).await.expect("the shape of the module");
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    let read = Shape::read(&bytes).expect("a shape an app accepts");
    Formats::of(&read).expect("formats an app accepts");
    check_shape(&shape);
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id).expect("the contract");
    let formats = FormatsOwned::from_ww_bytes_owned(&served.about).expect("the formats, read before");
    (shape, formats.formats)
}

/// An export in the format `info` with the defaults of every settings group it names.
pub(crate) fn order(shape: &ModuleShape, info: &FormatInfoOwned) -> Order {
    let named = shape.groups.iter().filter(|group| info.settings.contains(&group.id));
    Order {
        format: info.id.clone(),
        title: "Bench: \"1\" / 2".to_owned(),
        program: "eventfull_export_testkit".to_owned(),
        facts: Vec::new(),
        settings: named
            .map(|group| GroupValueOwned { group: group.id.clone(), value: group.initial.clone() })
            .collect(),
    }
}

/// A format with one shape it takes.
struct Checked<'a> {
    module: &'a dyn ExportModuleDyn,
    cx: &'a CallContext,
    order: Order,
    takes: Takes,
}

/// What the format makes of some tracks: its files, or why it does not take them.
type Answer = Result<Vec<Vec<u8>>, ExportErrorOwned>;

impl Checked<'_> {
    fn all(&self) {
        let shape = self.takes.shape;
        let small = plain(shape);
        let written = self.same_however_cut("a plain track", &small, 1);
        let written = written.unwrap_or_else(|e| panic!("{}: a plain track is refused: {e:?}", self.name()));
        for case in bounds(shape) {
            self.same_however_cut(&case.name, &case.track, 1).ok();
        }
        self.same_however_cut("a block of the largest size", &largest(shape), 10_000).ok();
        if self.takes.tracks_max > 1 {
            let two = self.write("two tracks", vec![small.clone(), small.clone()]);
            assert!(two.is_ok(), "{}: takes {} tracks, but not two: {two:?}", self.name(), self.takes.tracks_max);
        }
        self.wrong_requests(&small);
        self.wrong_blocks(&small);
        self.stopped(&small, &written);
        self.dropped(&small);
        assert_eq!(self.write("a plain track", vec![small]), Ok(written), "{}: later the same track", self.name());
    }

    fn name(&self) -> String {
        format!("{} of {:?}", self.order.format, self.takes.shape)
    }

    /// Writes `track` as it is and in blocks of `rows`: the files must be the same.
    fn same_however_cut(&self, case: &str, track: &Recorded, rows: usize) -> Answer {
        let whole = self.write(case, vec![track.clone()]);
        let cut = self.write(case, vec![cut(track, rows)]);
        assert!(whole == cut, "{}, {case}: blocks of {rows} rows give another answer", self.name());
        whole
    }

    /// Writes `tracks`, and checks what the format says before.
    fn write(&self, case: &str, tracks: Vec<Recorded>) -> Answer {
        let name = format!("{}, {case}", self.name());
        let mut sources: Vec<Box<dyn Source>> = tracks.into_iter().map(|track| -> Box<dyn Source> { Box::new(track) }).collect();
        let exporter = Exporter::new(self.module, self.cx);
        let answered = api(block_on(self.module.check(self.cx, request(&self.order, tracks_of(&sources)))), &name);
        // the host gives texts and places that it had to change differently
        let shown = refused(block_on(exporter.check(&self.order, &sources)), &name);
        assert_eq!(answered, shown, "{name}: a text cannot be shown, or a place is not in the request");
        let verdict = match shown {
            Ok(verdict) => verdict,
            Err(e) => {
                let begun = api(block_on(self.module.begin(self.cx, request(&self.order, tracks_of(&sources)))), &name);
                assert_eq!(begun, Err(e.clone()), "{name}: begin answers otherwise than check");
                assert!(!reason(&e).trim().is_empty(), "{name}: refused without a reason: {e:?}");
                return Err(e);
            }
        };
        for loss in &verdict.losses {
            assert!(
                !loss.text.trim().is_empty() && loss.text.len() <= SENTENCE_MAX,
                "{name}: a loss without a sentence: {loss:?}"
            );
        }
        let mut files: Vec<Cursor<Vec<u8>>> = verdict.files.iter().map(|_| Cursor::default()).collect();
        let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
        let done = block_on(exporter.export_to(&self.order, &mut sources, outputs, &on));
        done.unwrap_or_else(|e| panic!("{name}: check takes it, and the export fails: {e}"));
        Ok(files.into_iter().map(Cursor::into_inner).collect())
    }

    fn begin(&self, tracks: &[Recorded]) -> JobId {
        let sources: Vec<Box<dyn Source>> = tracks.iter().map(|track| -> Box<dyn Source> { Box::new(track.clone()) }).collect();
        let name = self.name();
        api(block_on(self.module.begin(self.cx, request(&self.order, tracks_of(&sources)))), &name)
            .unwrap_or_else(|e| panic!("{name}: an export does not begin: {e:?}"))
    }

    /// Requests the contract does not allow.
    fn wrong_requests(&self, small: &Recorded) {
        let name = self.name();
        let given: [Box<dyn Source>; 1] = [Box::new(small.clone())];
        let right = request(&self.order, tracks_of(&given));
        let check = |request| api(block_on(self.module.check(self.cx, request)), &name);
        let answered = check(RequestOwned { format: "no-such-format".to_owned(), ..right.clone() });
        assert_eq!(answered, Err(ExportErrorOwned::NoFormat), "{name}: a format it does not have");
        let answered = check(RequestOwned { tracks: vec![], ..right });
        assert!(matches!(answered, Err(ExportErrorOwned::Unfit { .. })), "{name}: no track: {answered:?}");
    }

    /// Blocks the request did not say.
    fn wrong_blocks(&self, small: &Recorded) {
        let name = self.name();
        let first = small.blocks.clone().next().expect("a plain track with data");
        let (_, foreign) = other(self.takes.shape);
        for (what, block) in [
            ("a block of another shape", BlockOwned { track: 0, data: foreign }),
            ("a block of a track that is not there", BlockOwned { track: 1, data: first }),
        ] {
            let job = self.begin(core::slice::from_ref(small));
            let answered = api(block_on(self.module.write(self.cx, job, block)), &name);
            assert!(matches!(answered, Err(ExportErrorOwned::BadBlock { .. })), "{name}: {what}: {answered:?}");
            self.gone(job, what);
        }
        let job = self.begin(core::slice::from_ref(small));
        let answered = api(block_on(self.module.finish(self.cx, job)), &name);
        let what = "an end before the last row";
        assert!(matches!(answered, Err(ExportErrorOwned::BadBlock { .. })), "{name}: {what}: {answered:?}");
        self.gone(job, what);
    }

    /// An export that failed or was dropped is not there any more, and dropping it again is no error.
    fn gone(&self, job: JobId, after: &str) {
        let name = self.name();
        let answered = api(block_on(self.module.take(self.cx, job)), &name);
        assert!(answered == Err(ExportErrorOwned::NoJob), "{name}: the export is still there after {after}");
        block_on(self.module.cancel(self.cx, job)).unwrap_or_else(|e| panic!("{name}: cancel after {after}: {e}"));
    }

    /// Stops an export at each of its steps, and then writes it to its end.
    fn stopped(&self, small: &Recorded, written: &[Vec<u8>]) {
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
            let mut files = vec![Cursor::new(Vec::new()); written.len()];
            let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
            let mut sources: [Box<dyn Source>; 1] = [Box::new(cut(small, 1))];
            match block_on(Exporter::new(self.module, self.cx).export_to(&self.order, &mut sources, outputs, &pace)) {
                Err(ExportError::Stopped) => {}
                Err(e) => panic!("{}: stopped at step {stop_at}: {e}", self.name()),
                Ok(_) => {
                    let files: Vec<_> = files.into_iter().map(Cursor::into_inner).collect();
                    assert!(files == written, "{}: another file after exports that were stopped", self.name());
                    return;
                }
            }
        }
        panic!("{}: a plain track takes more than {STOPS_MAX} steps", self.name());
    }

    /// Begins and drops many exports.
    fn dropped(&self, small: &Recorded) {
        for _ in 0..DROPPED {
            let job = self.begin(core::slice::from_ref(small));
            block_on(self.module.cancel(self.cx, job)).unwrap_or_else(|e| panic!("{}: cancel: {e}", self.name()));
            self.gone(job, "a cancel");
        }
    }
}

/// The tracks of `sources`.
fn tracks_of(sources: &[Box<dyn Source>]) -> impl Iterator<Item = &TrackOwned> {
    sources.iter().map(|source| source.track())
}

/// What `order` asks of a module for `tracks`.
pub(crate) fn request<'a>(order: &Order, tracks: impl IntoIterator<Item = &'a TrackOwned>) -> RequestOwned {
    RequestOwned {
        format: order.format.clone(),
        title: order.title.clone(),
        program: order.program.clone(),
        facts: order.facts.clone(),
        tracks: tracks.into_iter().cloned().collect(),
        settings: order.settings.clone(),
    }
}

/// `answer` with the module's own error; a call that failed otherwise fails the test.
pub(crate) fn api<T>(answer: Result<T, CallError<ExportErrorOwned>>, name: &str) -> Result<T, ExportErrorOwned> {
    answer.map_err(|e| e.into_api().unwrap_or_else(|e| panic!("{name}: a call failed: {e}")))
}

/// As [api], of what the host answers.
pub(crate) fn refused<T>(answer: Result<T, ExportError>, name: &str) -> Result<T, ExportErrorOwned> {
    answer.map_err(|e| match e {
        ExportError::Module(e) => e,
        e => panic!("{name}: {e}"),
    })
}

/// The sentence of an error that has one.
pub(crate) fn reason(error: &ExportErrorOwned) -> &str {
    match error {
        ExportErrorOwned::Unfit { reason, .. }
        | ExportErrorOwned::Setting { reason, .. }
        | ExportErrorOwned::TooLarge { reason }
        | ExportErrorOwned::BadBlock { reason }
        | ExportErrorOwned::Failed { reason } => reason,
        ExportErrorOwned::NoFormat | ExportErrorOwned::NoJob | ExportErrorOwned::Busy { .. } | ExportErrorOwned::Unknown(_) => "",
    }
}

/// `track` in blocks of at most `rows` rows, frames or changes.
fn cut(track: &Recorded, rows: usize) -> Recorded {
    let shape = &track.track.shape;
    let mut blocks = Vec::new();
    for block in track.blocks.clone() {
        let mut left = Some(block);
        while let Some(mut block) = left.take() {
            if held(shape, &block) > rows {
                left = Some(split_off(shape, &mut block, rows));
            }
            blocks.push(block);
        }
    }
    Recorded::new(track.track.clone(), blocks)
}

#[cfg(test)]
mod tests {
    use super::{cut, held, largest, plain};
    use eventfull_export_module::api::{BLOCK_BYTES_MAX, DataOwned, ShapeKind};

    const SHAPES: [ShapeKind; 5] = [
        ShapeKind::Table,
        ShapeKind::Samples,
        ShapeKind::CanFrames,
        ShapeKind::Levels,
        ShapeKind::Grid,
    ];

    #[test]
    fn the_largest_block_is_as_large_as_allowed() {
        for shape in SHAPES {
            let sizes: Vec<_> = largest(shape).blocks.map(|block| block.size()).collect();
            assert!(
                matches!(sizes[..], [size] if size <= BLOCK_BYTES_MAX && size > BLOCK_BYTES_MAX - 28),
                "{shape:?}: {sizes:?}"
            );
        }
    }

    #[test]
    fn a_cut_track_keeps_every_row_and_gap() {
        for shape in SHAPES {
            let track = plain(shape);
            let missing = |block: DataOwned| {
                if let DataOwned::Samples { missing, .. } = block {
                    missing
                } else {
                    0
                }
            };
            let cut = cut(&track, 1);
            let rows: Vec<_> = cut.blocks.clone().map(|block| held(&cut.track.shape, &block)).collect();
            assert!(rows.iter().all(|rows| *rows == 1), "{shape:?}: {rows:?}");
            let gaps: u64 = cut.blocks.map(missing).sum();
            assert_eq!(Some(rows.len() as u64 + gaps), track.track.shape.length(), "{shape:?}");
        }
    }
}
