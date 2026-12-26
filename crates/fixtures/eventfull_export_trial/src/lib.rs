//! Tests only: the modules of the trial programs (CORE-230, MOD-24).

use std::future::{pending, ready};
use std::io::Write as _;

use eventfull_export_iq::Iq;
use eventfull_export_module::api::{FilePlanOwned, FormatInfoOwned, Preview, RequestOwned, ShapeKind, Takes, VerdictOwned};
use eventfull_export_module::{BlockFormat, BlockJob, BlockWriting, Files, Format, Module, Result, Writer, failed};
use eventfull_export_sound::Wav;
use eventfull_export_text::{Csv, Tsv};

/// An honest module: the text formats, WAV, and raw IQ over recorded blocks.
pub fn trial() -> Module {
    Module::new("tech.vhrd.export-trial", "Text", "1.0.0", "MIT")
        .format(Csv)
        .format(Tsv)
        .format(Wav)
        .block_format(Iq)
}

/// A module whose formats do what no format may.
pub fn faulty() -> Module {
    Module::new("tech.vhrd.export-faulty", "Faulty", "1.0.0", "MIT")
        .format(Faulty::Stuck)
        .format(Faulty::Panics)
        .block_format(FaultyBlocks::Idle)
        .block_format(FaultyBlocks::Stuck)
        .block_format(FaultyBlocks::Early)
        .block_format(FaultyBlocks::Floods)
        .block_format(FaultyBlocks::Panics)
}

/// What a format does with recorded blocks once it writes.
#[derive(Debug, Clone, Copy)]
enum FaultyBlocks {
    /// It takes nothing and gives nothing, though it answers.
    Idle,
    /// It never answers.
    Stuck,
    /// It is done before the first sample.
    Early,
    /// It writes on and on without a sample.
    Floods,
    /// It panics after the first samples.
    Panics,
}

impl BlockFormat for FaultyBlocks {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: format!("blocks-{self:?}").to_lowercase(),
            label: format!("{self:?} blocks"),
            about: "Breaks the contract.".into(),
            extensions: vec!["bin".into()],
            media_type: "application/octet-stream".into(),
            takes: vec![Takes { shape: ShapeKind::SampleBlocks, tracks_max: 1 }],
            preview: Preview::None,
            settings: vec![],
        }
    }

    fn check(&self, _request: &RequestOwned) -> Result<VerdictOwned> {
        let file = FilePlanOwned { suffix: String::new(), extension: "bin".into() };
        Ok(VerdictOwned { losses: vec![], files: vec![file], about: vec![] })
    }

    fn write(&self, mut job: BlockJob) -> BlockWriting {
        match self {
            Self::Idle => Box::pin(pending()),
            Self::Stuck => Box::pin(async {
                loop {
                    std::thread::park();
                }
            }),
            Self::Early => Box::pin(ready(Ok(vec![]))),
            Self::Floods => Box::pin(async move {
                let mut file = job.file(0);
                let zeros = vec![0; 1 << 20];
                loop {
                    file.write_all(&zeros).map_err(failed)?;
                    let mut has_waited = false;
                    std::future::poll_fn(|_| {
                        if std::mem::replace(&mut has_waited, true) {
                            std::task::Poll::Ready(())
                        } else {
                            std::task::Poll::Pending
                        }
                    })
                    .await;
                }
            }),
            Self::Panics => Box::pin(async move {
                job.samples().await?;
                panic!("the panic of the trial")
            }),
        }
    }
}

/// What a format does when it is asked to check.
#[derive(Debug, Clone, Copy)]
enum Faulty {
    /// It never answers.
    Stuck,
    /// It panics.
    Panics,
}

impl Format for Faulty {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: match self {
                Self::Stuck => "stuck".into(),
                Self::Panics => "panics".into(),
            },
            label: format!("{self:?}"),
            about: "Breaks the contract.".into(),
            extensions: vec!["txt".into()],
            media_type: "text/plain".into(),
            takes: vec![Takes { shape: ShapeKind::Table, tracks_max: 1 }],
            preview: Preview::Text,
            settings: vec![],
        }
    }

    fn check(&self, _request: &RequestOwned) -> Result<VerdictOwned> {
        match self {
            Self::Stuck => loop {
                std::thread::park();
            },
            Self::Panics => panic!("the panic of the trial"),
        }
    }

    fn begin(&self, _request: RequestOwned, _files: Files) -> Result<Box<dyn Writer>> {
        Err(failed("It never begins."))
    }
}
