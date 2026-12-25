//! Samples through a small format of two files: the samples little endian, frames missing as zeros and the count of frames
//! filled in at the start, and a list of the gaps beside it.

use core::ops::ControlFlow;
use std::cell::RefCell;
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};

use eventfull_export_host::{ExportError, Exporter, Progress, Source, targets};
use eventfull_export_module::api::{
    BlockOwned, DataOwned, ExportErrorOwned, FilePlanOwned, FormatInfoOwned, Place, Preview, RequestOwned, ShapeKind, ShapeOwned, Stored,
    Takes, ValuesOwned, VerdictOwned,
};
use eventfull_export_module::{End, Files, Format, Module, OutFile, Result, Writer, bad_block, failed, losses};
use eventfull_export_testkit::{channel, clip, files, on, order, samples};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

struct Raw;

impl Format for Raw {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "raw".into(),
            label: "Raw".into(),
            about: "Bare samples.".into(),
            extensions: vec!["raw".into()],
            media_type: "application/octet-stream".into(),
            takes: vec![Takes { shape: ShapeKind::Samples, tracks_max: 1 }],
            preview: Preview::Rows,
            settings: vec![],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let ShapeOwned::Samples { missing, .. } = request.tracks[0].shape else {
            return Err(bad_block("Not samples."));
        };
        let file = |suffix: &str, extension: &str| FilePlanOwned { suffix: suffix.into(), extension: extension.into() };
        Ok(VerdictOwned {
            losses: (missing != Some(0))
                .then(|| losses::missing_as_silence(Place::Track(0), missing))
                .into_iter()
                .collect(),
            about: vec![],
            files: vec![file("", "raw"), file("-gaps", "txt")],
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let mut out = files.file(0);
        out.write_all(&[0; 8]).map_err(failed)?;
        Ok(Box::new(Writing {
            channels: request.tracks[0].shape.parts(),
            out,
            gaps: files.file(1),
            frames: 0,
        }))
    }
}

struct Writing {
    channels: usize,
    out: OutFile,
    gaps: OutFile,
    frames: u64,
}

fn bytes(values: &ValuesOwned) -> Vec<u8> {
    match values {
        ValuesOwned::I8(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::U8(v) => v.clone(),
        ValuesOwned::I16(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::U16(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::I32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::U32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::I64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::U64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::F32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ValuesOwned::F64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        _ => panic!("no samples: {values:?}"),
    }
}

/// The bytes of one sample.
fn width(values: &ValuesOwned) -> usize {
    match values {
        ValuesOwned::I8(_) | ValuesOwned::U8(_) => 1,
        ValuesOwned::I16(_) | ValuesOwned::U16(_) => 2,
        ValuesOwned::I32(_) | ValuesOwned::U32(_) | ValuesOwned::F32(_) => 4,
        _ => 8,
    }
}

impl Writer for Writing {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Samples { missing, values } = block.data else {
            return Err(bad_block("Not samples."));
        };
        let frames = values.len() / self.channels;
        let written = bytes(&values);
        if missing > 0 {
            writeln!(self.gaps, "{} {missing}", self.frames).map_err(failed)?;
        }
        let silence = usize::try_from(missing).unwrap() * self.channels * width(&values);
        self.out.write_all(&vec![0; silence]).map_err(failed)?;
        self.out.write_all(&written).map_err(failed)?;
        self.frames += missing + frames as u64;
        Ok(())
    }

    fn end(&mut self) -> Result<End> {
        self.out.seek(SeekFrom::Start(0)).map_err(failed)?;
        self.out.write_all(&self.frames.to_le_bytes()).map_err(failed)?;
        Ok(End::Done { losses: vec![] })
    }
}

pub(crate) fn module() -> Module {
    Module::new("tech.vhrd.raw", "Raw", "1.0.0", "MIT").format(Raw)
}

const STORED: [Stored; 11] = [
    Stored::I8,
    Stored::U8,
    Stored::I16,
    Stored::U16,
    Stored::I24,
    Stored::I32,
    Stored::U32,
    Stored::I64,
    Stored::U64,
    Stored::F32,
    Stored::F64,
];

#[test]
fn every_type_goes_through_bit_for_bit_with_its_gap() {
    let module = module();
    for stored in STORED {
        let source = clip(stored);
        assert!(matches!(source.track.shape, ShapeOwned::Samples { frames: Some(10), missing: Some(5), .. }));
        let blocks = source.blocks.clone().map(|data| match data {
            DataOwned::Samples { values, .. } => bytes(&values),
            _ => panic!("no samples"),
        });
        let [first, second] = <[Vec<u8>; 2]>::try_from(blocks.collect::<Vec<_>>()).unwrap();
        let gap = vec![0; first.len() / 3 * 5];
        let want = [&10_u64.to_le_bytes()[..], &first, &gap, &second].concat();
        assert_eq!(files(&module, &order(&module, "raw", "Tone"), source), [want, b"3 5\n".to_vec()], "{stored:?}");
    }
}

#[test]
fn a_block_too_large_for_the_contract_is_split() {
    let module = module();
    let values: Vec<f64> = (0..400_000).map(f64::from).collect();
    let want = [
        &200_007_u64.to_le_bytes()[..],
        &[0; 7 * 16],
        &bytes(&ValuesOwned::F64(values.clone())),
    ]
    .concat();
    let channels = vec![channel("Left", ""), channel("Right", "")];
    let source = samples(channels, Stored::F64, 48_000, vec![(7, ValuesOwned::F64(values))]);
    assert_eq!(files(&module, &order(&module, "raw", "Tone"), source), [want, b"0 7\n".to_vec()]);
}

#[test]
fn a_gap_longer_than_a_module_may_hold_comes_in_parts() {
    let module = module();
    let missing = 70_000_000;
    let source = samples(vec![channel("Left", "")], Stored::U8, 48_000, vec![(missing, ValuesOwned::U8(vec![7, 9]))]);
    let [raw, gaps] = <[Vec<u8>; 2]>::try_from(files(&module, &order(&module, "raw", "Tone"), source)).unwrap();
    assert_eq!(raw.len() as u64, 8 + missing + 2);
    assert_eq!(raw[..8], (missing + 2).to_le_bytes());
    assert_eq!(raw[raw.len() - 3..], [0, 7, 9]);
    let gaps = String::from_utf8(gaps).unwrap();
    let mut at = 0;
    for line in gaps.lines() {
        let (from, frames) = line.split_once(' ').unwrap();
        assert_eq!(from.parse::<u64>().unwrap(), at, "the parts lie one behind the other");
        at += frames.parse::<u64>().unwrap();
    }
    assert_eq!(at, missing);
    assert!(gaps.lines().count() > 1);
}

#[test]
fn both_files_come_together_and_the_progress_counts_frames() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("tone.RAW");
    let (module, cx) = (module(), CallContext::local());
    let (exporter, order) = (Exporter::new(&module, &cx), order(&module, "raw", "Tone"));
    let sources = || -> [Box<dyn Source>; 1] { [Box::new(clip(Stored::I16))] };
    let verdict = block_on(exporter.check(&order, &sources())).unwrap();
    assert_eq!(verdict.losses[0].text, "5 frames that were not recorded are written as silence.");
    let paths = targets(&path, &verdict);
    assert_eq!(paths, [path, folder.path().join("tone-gaps.txt")]);
    let told = RefCell::new(Vec::new());
    let done = block_on(exporter.export(&order, &mut sources(), &paths, &|p: Progress| {
        told.borrow_mut().push((p.rows, p.total));
        ControlFlow::Continue(())
    }));
    assert_eq!(done.unwrap().rows, 10);
    let mut told = told.into_inner();
    told.dedup();
    assert_eq!(told, [(0, Some(10)), (3, Some(10)), (10, Some(10))]);
    for path in &paths {
        std::fs::remove_file(path).unwrap();
    }
    let stop = |p: Progress| {
        if p.rows >= 3 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let ended = block_on(exporter.export(&order, &mut sources(), &paths, &stop));
    assert!(matches!(ended, Err(ExportError::Stopped)), "{ended:?}");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
fn files_come_back_when_one_cannot_take_its_place() {
    let folder = tempfile::tempdir().unwrap();
    let (module, cx) = (module(), CallContext::local());
    let order = order(&module, "raw", "Tone");
    let paths = [folder.path().join("tone.raw"), folder.path().join("tone-gaps.txt")];
    let export = || {
        let mut sources: [Box<dyn Source>; 1] = [Box::new(clip(Stored::I16))];
        block_on(Exporter::new(&module, &cx).replacing(&paths).export(&order, &mut sources, &paths, &on))
    };
    let count = || std::fs::read_dir(folder.path()).unwrap().count();
    // the first file, which comes last, finds a folder in its place
    std::fs::create_dir(&paths[0]).unwrap();
    let ended = export();
    assert!(matches!(&ended, Err(ExportError::File { path, .. }) if *path == paths[0]), "{ended:?}");
    assert_eq!(count(), 1, "the other file, which was not there, is gone again");
    std::fs::write(&paths[1], "old").unwrap();
    let ended = export();
    assert!(matches!(ended, Err(ExportError::File { .. })), "{ended:?}");
    assert_eq!(std::fs::read(&paths[1]).unwrap(), b"old");
    assert_eq!(count(), 2, "and nothing else stays");

    std::fs::remove_dir(&paths[0]).unwrap();
    std::fs::write(&paths[0], "old").unwrap();
    export().unwrap();
    assert!(paths.iter().all(|path| std::fs::read(path).unwrap() != b"old"));
    assert_eq!(count(), 2, "the old files are gone");
}

/// Keeps the title and the facts of each request to `check`.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<(String, usize)>>>);

impl Format for Heard {
    fn info(&self) -> FormatInfoOwned {
        Raw.info()
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let facts = request.facts.len() + request.tracks[0].facts.len();
        self.0.lock().unwrap().push((request.title.clone(), facts));
        Raw.check(request)
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        Raw.begin(request, files)
    }
}

#[test]
fn a_check_can_go_without_the_origin() {
    let heard = Heard::default();
    let module = Module::new("tech.vhrd.heard", "Heard", "1.0.0", "MIT").format(heard.clone());
    let cx = CallContext::local();
    let order = order(&module, "raw", "Tone");
    let source = clip(Stored::I16);
    let facts = order.facts.len() + source.track.facts.len();
    assert!(facts > 0, "there is an origin to keep back");
    let sources: [Box<dyn Source>; 1] = [Box::new(source)];
    let exporter = Exporter::new(&module, &cx);
    block_on(exporter.check(&order, &sources)).unwrap();
    block_on(exporter.keeping_origin_back().check(&order, &sources)).unwrap();
    assert_eq!(*heard.0.lock().unwrap(), [("Tone".to_owned(), facts), (String::new(), 0)]);
}

#[test]
fn a_file_without_the_extension_keeps_its_whole_name() {
    let verdict = Raw
        .check(&RequestOwned {
            format: "raw".into(),
            title: String::new(),
            program: String::new(),
            facts: vec![],
            tracks: vec![clip(Stored::I8).track],
            settings: vec![],
        })
        .unwrap();
    let names = |path: &str| targets(path.as_ref(), &verdict).remove(1);
    assert_eq!(names("a/tone.v2"), Path::new("a/tone.v2-gaps.txt"));
    assert_eq!(names("a/.raw"), Path::new("a/.raw-gaps.txt"), "a name that is only an extension is no extension");
    assert_eq!(names("a/tön.raw"), Path::new("a/tön-gaps.txt"));
}

#[test]
fn what_does_not_fit_is_refused_before_a_file_is_made() {
    let folder = tempfile::tempdir().unwrap();
    let (module, cx) = (module(), CallContext::local());
    let clip = samples(vec![], Stored::F32, 48_000, vec![]);
    let paths = [
        folder.path().join("no-folder").join("x.raw"),
        folder.path().join("no-folder").join("x.txt"),
    ];
    let mut sources: [Box<dyn Source>; 1] = [Box::new(clip)];
    let ended = block_on(Exporter::new(&module, &cx).export(&order(&module, "raw", "Tone"), &mut sources, &paths, &on));
    let error = ended.unwrap_err();
    assert!(
        matches!(error, ExportError::Module(ExportErrorOwned::Unfit { place: Place::Track(0), .. })),
        "{error:?}"
    );
}
