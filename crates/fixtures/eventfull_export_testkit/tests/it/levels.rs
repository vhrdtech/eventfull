//! The example of the design: one text line per change of a digital signal.

use std::io::{Seek, SeekFrom, Write};

use eventfull_export_module::api::{
    BlockOwned, Clock, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, Level, LevelsOwned, Place, Preview, Ratio, RequestOwned,
    ScalarOwned, ShapeKind, ShapeOwned, Takes, TrackOwned, VerdictOwned,
};
use eventfull_export_module::{End, Files, Format, Module, OutFile, Result, Writer, bad_block, failed, losses};

pub struct Levels;

impl Format for Levels {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "levels".into(),
            label: "Level changes".into(),
            about: "One line per change: the tick, the signal, the level.".into(),
            extensions: vec!["txt".into()],
            media_type: "text/plain".into(),
            takes: vec![Takes { shape: ShapeKind::Levels, tracks_max: 1 }],
            preview: Preview::Text,
            settings: vec!["eventfull.text".into()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let facts = request.tracks.iter().flat_map(|track| &track.facts);
        Ok(VerdictOwned {
            losses: facts.map(|fact| losses::not_held(Place::Track(0), &fact.name)).collect(),
            files: vec![FilePlanOwned { suffix: String::new(), extension: "txt".into() }],
            about: vec![],
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let names = request.tracks.into_iter().flat_map(|track| match track.shape {
            ShapeOwned::Levels { signals, .. } => signals,
            _ => vec![],
        });
        let mut out = files.file(0);
        out.write_all(b"0000\n").map_err(failed)?;
        Ok(Box::new(LevelsWriter { names: names.collect(), out, lines: 0, ends: 0 }))
    }
}

struct LevelsWriter {
    names: Vec<String>,
    out: OutFile,
    lines: usize,
    ends: u16,
}

impl Writer for LevelsWriter {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Levels(changes) = block.data else {
            return Err(bad_block("Not a block of levels."));
        };
        for ((tick, signal), level) in changes.ticks.iter().zip(&changes.signals).zip(&changes.levels) {
            let level = match level {
                Level::Low => "0",
                Level::High => "1",
                _ => "n/a",
            };
            writeln!(self.out, "{tick} {} {level}", self.names[usize::from(*signal)]).map_err(failed)?;
            self.lines += 1;
        }
        Ok(())
    }

    /// An end in two parts, which fills in the number of lines at the start.
    fn end(&mut self) -> Result<End> {
        self.ends += 1;
        if self.ends == 1 {
            return Ok(End::More { done_permille: Some(500) });
        }
        self.out.seek(SeekFrom::Start(0)).map_err(failed)?;
        write!(self.out, "{:04}", self.lines).map_err(failed)?;
        Ok(End::Done { losses: vec![] })
    }
}

pub fn module() -> Module {
    Module::new("tech.vhrd.levels", "Level changes", "1.0.0", "MIT").format(Levels)
}

pub fn request() -> RequestOwned {
    use eventfull_export_module::settings::{TextSettings, value};
    RequestOwned {
        format: "levels".into(),
        title: "Pins".into(),
        program: "test 1.0".into(),
        facts: vec![],
        tracks: vec![track(ShapeOwned::Levels {
            signals: vec!["RX".into(), "TX".into()],
            changes: None,
            end: 100,
        })],
        settings: vec![value(&TextSettings::default()).unwrap()],
    }
}

pub fn track(shape: ShapeOwned) -> TrackOwned {
    TrackOwned {
        name: "Bus".into(),
        source: String::new(),
        clock: Clock {
            ticks_per_second: Ratio { num: 1000, den: 1 },
            start: 0,
            wall_zero: None,
        },
        facts: vec![FactOwned {
            name: "the probe".into(),
            value: ScalarOwned::Int(1),
            unit: String::new(),
        }],
        shape,
    }
}

pub fn changes(ticks: &[i64]) -> BlockOwned {
    BlockOwned {
        track: 0,
        data: DataOwned::Levels(LevelsOwned {
            ticks: ticks.to_vec(),
            signals: ticks.iter().map(|tick| u16::from(tick % 2 != 0)).collect(),
            levels: vec![Level::High; ticks.len()],
        }),
    }
}
