//! Charts of authors who break the rules of the kit.

use core::future::pending;

use eventfull_chart_module::api::{ChartInfoOwned, ChartKind, ClickOwned, MarkOwned, RequestOwned, Role, Track};
use eventfull_chart_module::{Chart, Desk, Module, Result, Sent, Sheet, Work, axis, even, layer, pane, series, xy};

use crate::honest::{curve, info};

/// A module whose charts do what no chart may, each named for it.
pub fn faulty() -> Module {
    let module = Module::new("tech.vhrd.faulty-charts", "Faulty charts", "1.0.0", "MIT");
    Fault::ALL.into_iter().fold(module, |module, fault| module.chart(fault))
}

/// What a work does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// A call never answers.
    Hangs,
    /// A call panics.
    Panics,
    /// A call panics with something that panics when it is dropped.
    Trap,
    /// It waits for what never comes.
    Waits,
    /// It rests for ever.
    Idle,
    /// Its click sets a property that no person allowed.
    Sets,
    /// Its click shows a track that was not offered.
    Elsewhere,
    /// It draws an overlay in a tile.
    Overlays,
}

impl Fault {
    const ALL: [Self; 8] = [
        Self::Hangs,
        Self::Panics,
        Self::Trap,
        Self::Waits,
        Self::Idle,
        Self::Sets,
        Self::Elsewhere,
        Self::Overlays,
    ];
    /// Those that the kit itself catches.
    pub const CAUGHT: [Self; 5] = [Self::Waits, Self::Idle, Self::Sets, Self::Elsewhere, Self::Overlays];

    /// The id of its chart.
    pub fn id(self) -> String {
        format!("{self:?}").to_lowercase()
    }
}

impl Chart for Fault {
    fn info(&self) -> ChartInfoOwned {
        ChartInfoOwned {
            properties_max: 1,
            tracks_max: 1,
            ..info(&self.id(), ChartKind::Tile, vec![curve()])
        }
    }

    fn draw(&self, _: RequestOwned, mut desk: Desk) -> Work<Result<Sent>> {
        let fault = *self;
        Box::pin(async move {
            let steps = even(0.0, 1.0, 5);
            let mut points = layer("", MarkOwned::Points(series(steps, steps)), Role::Series(0));
            match fault {
                Self::Hangs => loop {
                    std::thread::park();
                },
                Self::Panics => panic!("the panic of the trial"),
                Self::Trap => std::panic::panic_any(Trapped),
                Self::Waits => pending().await,
                Self::Idle => loop {
                    desk.rest(None).await;
                },
                Self::Overlays => return Ok(Sheet::default().overlay(vec![])),
                Self::Sets => points.click = Some(ClickOwned::Set { property: 0, unit: "V".to_owned(), values: steps }),
                Self::Elsewhere => points.click = Some(ClickOwned::Show { track: Track::Same(9), at: None }),
            }
            Ok(Sheet::default().chart(vec![pane(xy(axis("", ""), axis("", "")), vec![points])], &[]))
        })
    }
}

/// It panics when it is dropped.
struct Trapped;

impl Drop for Trapped {
    fn drop(&mut self) {
        panic!("the trap of the trial");
    }
}
