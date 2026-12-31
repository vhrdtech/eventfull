//! A module that does what it should.

use std::future::pending;

use eventfull_call_module::api::{CallInfoOwned, CalledOwned, ClickedOwned};
use eventfull_call_module::{Answer, Desk, Group, Module, done, settings, unfit};
use eventfull_module_api::{ColumnOwned, Effect, Element, FitsOwned, PlaceOwned};
use shrink_wrap::prelude::*;

use crate::entry;

/// What is erased.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct EraseSettings {
    /// How many pages, 200 at most.
    pub pages: u8,
}

impl Default for EraseSettings {
    fn default() -> Self {
        Self { pages: 4 }
    }
}

impl Group for EraseSettings {
    const ID: &'static str = "tech.vhrd.call-trial.erase";
    const LABEL: &'static str = "Erase";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::honest::EraseSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        if self.pages > 200 {
            Err(("pages", "There are 200 pages at most.".into()))
        } else {
            Ok(())
        }
    }
}

/// The honest module.
pub fn honest() -> Module {
    let info = |name: &str| CallInfoOwned { name: name.into(), settings: vec![] };
    let load = ColumnOwned { name: "load current".into(), unit: "mA".into() };
    let samples = FitsOwned::Series { elements: vec![Element::I16, Element::F32] };
    Module::new("tech.vhrd.call-trial", "Call trial", "1.0.0", "MIT OR Apache-2.0")
        .group::<EraseSettings>()
        .call(info("count"), count)
        .call(info("mark"), mark)
        .call(CallInfoOwned { name: "erase".into(), settings: vec![EraseSettings::ID.into()] }, erase)
        .call(info("send"), send)
        .call(info("wait"), wait)
        .entry(entry("count", PlaceOwned::Table { columns: vec![load] }, Effect::Read))
        .entry(entry("mark", PlaceOwned::Selection { fits: vec![samples] }, Effect::Edit))
        .entry(entry("erase", PlaceOwned::Modules, Effect::Destructive))
        .entry(entry("send", PlaceOwned::Modules, Effect::Outbound))
        .entry(entry("wait", PlaceOwned::Modules, Effect::Read))
}

async fn count(called: CalledOwned, _: Desk) -> Answer {
    match called.clicked {
        ClickedOwned::Table { columns, rows: Some(rows) } => done(format!("{} columns and {rows} rows.", columns.len())),
        _ => unfit("Only a table whose rows are counted has a size."),
    }
}

async fn mark(called: CalledOwned, _: Desk) -> Answer {
    match called.clicked {
        ClickedOwned::Selection { spans, clock, .. } => done(format!("{} spans on a clock named \"{}\".", spans.len(), clock.label)),
        _ => unfit("Nothing is selected."),
    }
}

async fn erase(called: CalledOwned, desk: Desk) -> Answer {
    let EraseSettings { pages } = settings(&called)?;
    for page in 1..=pages {
        desk.report(format!("Page {page} of {pages}"), f64::from(page) / f64::from(pages)).await;
    }
    done(format!("{pages} pages are erased."))
}

async fn send(_: CalledOwned, _: Desk) -> Answer {
    done("")
}

/// Reports once and waits for its cancel.
async fn wait(_: CalledOwned, desk: Desk) -> Answer {
    desk.report("Waiting", None).await;
    pending().await
}
