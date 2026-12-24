//! Tests only: the modules of the trial programs (CORE-230).

use eventfull_export_module::api::{FormatInfoOwned, Preview, RequestOwned, ShapeKind, Takes, VerdictOwned};
use eventfull_export_module::{Files, Format, Module, Result, Writer, failed};
use eventfull_export_text::{Csv, Tsv};

/// An honest module: the text formats.
pub fn trial() -> Module {
    Module::new("tech.vhrd.export-trial", "Text", "1.0.0", "MIT").format(Csv).format(Tsv)
}

/// A module whose formats do what no format may.
pub fn faulty() -> Module {
    Module::new("tech.vhrd.export-faulty", "Faulty", "1.0.0", "MIT")
        .format(Faulty::Stuck)
        .format(Faulty::Panics)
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
