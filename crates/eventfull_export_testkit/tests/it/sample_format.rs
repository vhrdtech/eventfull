//! The door of a format of samples, through a small one: the frames as a count filled in at the end, then every sample
//! little endian, frames missing as zeros.

use core::ops::ControlFlow;
use std::io::{Seek as _, SeekFrom, Write as _};

use eventfull_export_host::{
    Block, BlockError, ExportError, FormatInfo, Loss, LossKind, Output, Progress, SampleFormat, SampleHead, SampleType, SampleValues,
    SampleWriter, Unfit, Uses, export_samples,
};
use eventfull_export_testkit::{Clip, clip, on, written_samples};

/// The small format.
struct Raw;

static RAW: FormatInfo = FormatInfo {
    id: "raw",
    label: "Raw",
    about: "Bare samples.",
    extension: "raw",
    uses: Uses::NONE,
};

impl SampleFormat for Raw {
    fn info(&self) -> &'static FormatInfo {
        &RAW
    }
    fn fits(&self, head: &SampleHead) -> Result<(), Unfit> {
        if head.channels.is_empty() { Err(Unfit::NoChannel) } else { Ok(()) }
    }
    fn losses(&self, head: &SampleHead) -> Vec<Loss> {
        let kind = LossKind::MissingAsSilence(head.missing);
        if head.missing == Some(0) {
            Vec::new()
        } else {
            vec![Loss { column: None, kind }]
        }
    }
    fn begin<'a>(&self, head: &'a SampleHead, mut out: Box<dyn Output + 'a>) -> Result<Box<dyn SampleWriter + 'a>, ExportError> {
        out.write_all(&[0; 8])?;
        Ok(Box::new(Writing { head, out, frames: 0 }))
    }
}

struct Writing<'a> {
    head: &'a SampleHead,
    out: Box<dyn Output + 'a>,
    frames: u64,
}

fn bytes(values: &SampleValues) -> Vec<u8> {
    match values {
        SampleValues::I8(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::U8(v) => v.clone(),
        SampleValues::I16(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::U16(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::I32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::U32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::I64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::U64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::F32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        SampleValues::F64(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
    }
}

impl SampleWriter for Writing<'_> {
    fn block(&mut self, block: &Block) -> Result<(), ExportError> {
        let frames = block.frames(self.head)?;
        let written = bytes(&block.values);
        let frame = written.len() / usize::try_from(frames).unwrap();
        self.out.write_all(&vec![0; usize::try_from(block.missing).unwrap() * frame])?;
        self.out.write_all(&written)?;
        self.frames += block.missing + frames;
        Ok(())
    }
    fn finish(mut self: Box<Self>) -> Result<(), ExportError> {
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&self.frames.to_le_bytes())?;
        Ok(self.out.flush()?)
    }
}

#[test]
fn every_type_goes_through_bit_for_bit_with_its_gap() {
    for stored in SampleType::ALL {
        let mut source = clip(stored);
        assert_eq!((source.head.frames, source.head.missing), (Some(10), Some(5)));
        let blocks: Vec<_> = source.blocks.clone().collect();
        assert!(blocks.iter().all(|b| stored.is_of(&b.values)), "{stored:?}");
        let written = written_samples(&mut source, &Raw);
        let (first, second) = (bytes(&blocks[0].values), bytes(&blocks[1].values));
        let gap = vec![0; first.len() / 3 * 5];
        assert_eq!(written, [&10_u64.to_le_bytes()[..], &first, &gap, &second].concat(), "{stored:?}");
    }
}

#[test]
fn the_progress_counts_frames_and_a_stop_leaves_no_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("tone.raw");
    let told = std::sync::Mutex::new(Vec::new());
    let done = export_samples(&mut clip(SampleType::I16), &Raw, &path, &|p: Progress| {
        told.lock().unwrap().push((p.rows, p.total));
        ControlFlow::Continue(())
    });
    assert_eq!(done.unwrap().rows, 10);
    let mut told = told.into_inner().unwrap();
    told.dedup();
    assert_eq!(told, [(0, Some(10)), (3, Some(10)), (10, Some(10))]);
    std::fs::remove_file(&path).unwrap();
    let stop = |p: Progress| {
        if p.rows >= 3 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let ended = export_samples(&mut clip(SampleType::I16), &Raw, &path, &stop);
    assert!(matches!(ended, Err(ExportError::Stopped)), "{ended:?}");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
fn what_does_not_fit_is_refused_before_a_file_is_made() {
    let folder = tempfile::tempdir().unwrap();
    let mut source = clip(SampleType::F32);
    source.head.channels.clear();
    let error = export_samples(&mut source, &Raw, &folder.path().join("no-folder").join("x.raw"), &on).unwrap_err();
    assert_eq!(error.to_string(), "There is no channel to write.");
}

#[test]
fn a_block_that_is_not_what_its_head_says_ends_the_export() {
    let folder = tempfile::tempdir().unwrap();
    let head = clip(SampleType::I24).head;
    for (values, want) in [
        (SampleValues::I16(vec![1, 2]), BlockError::Type(SampleType::I24)),
        (SampleValues::I32(vec![1, 2, 3]), BlockError::PartFrame { samples: 3, channels: 2 }),
    ] {
        let mut source = Clip::new(head.clone(), vec![Block { missing: 0, values }]);
        let error = export_samples(&mut source, &Raw, &folder.path().join("x.raw"), &on).unwrap_err();
        assert!(matches!(error, ExportError::Block(got) if got == want), "{error:?}");
    }
}

#[test]
fn the_loss_says_how_many_frames_are_missing() {
    let [loss] = Raw.losses(&clip(SampleType::I16).head)[..] else {
        panic!("one loss")
    };
    assert_eq!(loss.kind.to_string(), "5 frames that were not recorded are written as silence.");
}
