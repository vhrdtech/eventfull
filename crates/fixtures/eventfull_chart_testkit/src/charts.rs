//! The test every module of charts passes.

use core::cell::Cell;
use core::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;

use eventfull_chart_api::{
    CONTRACT, ChartInfoOwned, ChartKind, ChartModuleDyn, Charts, ChartsOwned, Checked, Keys, PropertyInfoOwned, RequestOwned, ViewOwned,
    Window,
};
use eventfull_chart_client::ChartClient;
use eventfull_chart_draw::DrawError;
use eventfull_chart_host::{Actions, Ask, Drafter, Failure, Picture, Rights};
use eventfull_module_api::{GroupValueOwned, Shape, ShapeOwned};
use eventfull_program_testkit::{check_program, check_shape};
use eventfull_table_api::{BlockOwned, JobErrorOwned, Region, blocks};
use eventfull_table_host::RunError;
use eventfull_table_testkit::{Table, Twist, given_settings, is_bad_call, is_gone, refusal, tables};
use exact_units::Ppm;
use futures_lite::future::block_on;
use ve_chart as ve;
use wire_weaver::CallContext;
use wire_weaver::shrink_wrap::prelude::*;

/// Calls after which a drawing is stopped, each once.
const STOPS_MAX: u32 = 200;
/// Works begun and dropped one after the other: more than a module that forgets to end them can hold.
const DROPPED: usize = 100;
/// The width of a plain tile, in points.
const WIDTH: f32 = 640.0;
/// The tracks and properties offered to a chart that takes any.
const OFFERED_MAX: u16 = 20;

/// What a test gives the charts beside the made tables.
#[derive(Debug, Clone, Default)]
pub struct Given {
    /// Settings other than the defaults.
    pub settings: Vec<GroupValueOwned>,
    /// The app's chart for overlays, else [under](crate::under).
    pub under: Option<Arc<ve::Chart>>,
}

/// Checks that `module` keeps the contract, with every chart it has:
///
/// - What it says about itself is what an app accepts, and an app can read the model of every settings group.
/// - Each chart draws plain tables, made as its needs say, in small and large tiles and zoomed. An app takes the drawing and
///   can lay it out. It also draws, or refuses with a reason, tables without rows, with one row, with missing cells, a flat
///   or falling axis, huge and infinite numbers.
/// - Where a person did not allow that clicks set properties, no click of it does.
/// - The drawing is the same however the rows are cut into blocks, and each time.
/// - Rows that are not what the request said are refused, and so is an end before the last row.
/// - A drawing stopped at any call is gone, and the module draws the same the next time.
///
/// A chart's own tests check what is drawn.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_charts(module: &dyn ChartModuleDyn, given: &Given) {
    let cx = CallContext::local();
    let shape = block_on(module.module().shape(&cx)).expect("the shape of the module");
    check_shape(&shape);
    for info in charts_of(&shape).charts {
        let settings = given_settings(&shape, &info.settings, &given.settings);
        let under = given.under.clone().unwrap_or_else(|| Arc::new(crate::under()));
        ChartCheck { module, cx: &cx, info, settings, under }.all();
    }
}

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [check_charts] over its standard input and output, and as by [check_program] with its shape file
/// and its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_charts_program(program: &Path, given: &Given) {
    check_program::<ChartClient>(program, &CONTRACT, |client| check_charts(client, given));
}

/// The charts a shape tells of.
fn charts_of(shape: &ShapeOwned) -> ChartsOwned {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    let read = Shape::read(&bytes).expect("a shape an app accepts");
    Charts::of(&read).expect("charts an app accepts");
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id).expect("the contract");
    ChartsOwned::from_ww_bytes_owned(&served.about).expect("the charts, read before")
}

/// An ask for the chart `info` of `tables`, in a tile `width` points wide and 480 high.
///
/// It names as many tracks and properties as the chart takes, up to 20 each: track `n` has the key `1000 + n`, property `n` goes from 0 to 10 V and has the key `2000 + n`.
/// The keys of the tables are their places.
pub fn asked(info: &ChartInfoOwned, tables: &[Table], settings: Vec<GroupValueOwned>, width: f32) -> Ask {
    let property = |n: u16| PropertyInfoOwned {
        name: format!("Output {n}"),
        unit: "V".to_owned(),
        min: 0.0,
        max: 10.0,
    };
    let request = RequestOwned {
        chart: info.id.clone(),
        tables: tables.iter().map(|table| table.input.clone()).collect(),
        settings,
        tracks: (0..info.tracks_max.min(OFFERED_MAX)).map(|n| format!("Track {n}")).collect(),
        properties: (0..info.properties_max.min(OFFERED_MAX)).map(property).collect(),
        may_set: false,
        grounds: Vec::new(),
        view: ViewOwned { width, height: 480.0, windows: Vec::new() },
    };
    ask(request, tables)
}

fn ask(request: RequestOwned, tables: &[Table]) -> Ask {
    let keys = |from: u64, len: usize| (from..).take(len).collect();
    let keys = Keys {
        tables: keys(0, request.tables.len()),
        tracks: keys(1000, request.tracks.len()),
        properties: keys(2000, request.properties.len()),
    };
    Ask::new(request, keys, tables.iter().map(|table| Arc::new(table.cells.clone())).collect())
}

/// The checked drawing for `ask`, its rows sent `rows` at a time, and the picture of it.
///
/// # Errors
///
/// As [Drafter::draw] and [Picture::new].
pub fn draw(module: &dyn ChartModuleDyn, info: &ChartInfoOwned, ask: &Ask, rows: usize) -> Result<Picture, Failure> {
    draw_until(module, info, ask, rows, None).and_then(|checked| Picture::new(checked, ask))
}

/// The drawing, stopped at the call of this number.
fn draw_until(module: &dyn ChartModuleDyn, info: &ChartInfoOwned, ask: &Ask, rows: usize, stop: Option<u32>) -> Result<Checked, Failure> {
    let cx = CallContext::local();
    let calls = Cell::new(0);
    let pace = |_: Option<Ppm<u32>>| {
        calls.set(calls.get() + 1);
        if stop == Some(calls.get()) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    block_on(Drafter::new(module, &cx, info).rows_max(rows).draw(ask, &pace))
}

/// One chart of a module.
struct ChartCheck<'a> {
    module: &'a dyn ChartModuleDyn,
    cx: &'a CallContext,
    info: ChartInfoOwned,
    settings: Vec<GroupValueOwned>,
    under: Arc<ve::Chart>,
}

impl ChartCheck<'_> {
    fn all(&self) {
        let plain = tables(&self.info.inputs, Twist::Plain, false);
        let ask = self.over(asked(&self.info, &plain, self.settings.clone(), WIDTH));
        let must = |case: &str, ask: &Ask| {
            let made = self.same_however_cut(case, ask);
            made.unwrap_or_else(|e| panic!("{}: {case} is refused: {e:?}", self.info.id))
        };
        let made = must("a plain table", &ask);
        self.views(&plain, must);
        let set = Rights { charts: Actions::SetProperties, module: Actions::SetProperties };
        must("a plain table, properties may be set", &ask.clone().allow(set));
        let most = tables(&self.info.inputs, Twist::Plain, true);
        let most = self.over(asked(&self.info, &most, self.settings.clone(), WIDTH));
        self.same_however_cut("as many tables and columns as it takes, to two", &most).ok();
        for twist in Twist::AWKWARD {
            let twisted = tables(&self.info.inputs, twist, false);
            let twisted = self.over(asked(&self.info, &twisted, self.settings.clone(), WIDTH));
            self.same_however_cut(&format!("{twist:?}"), &twisted).ok();
        }
        self.wrong_calls(&ask, &plain);
        self.stopped(&ask, &made);
        self.dropped(&ask);
        assert_eq!(self.made("a plain table", &ask, usize::MAX), Ok(made), "{}: later the same table", self.info.id);
    }

    /// Small and large tiles, and a pane that is zoomed.
    fn views(&self, plain: &[Table], must: impl Fn(&str, &Ask) -> String) {
        let part = |from, to| Some(Region { from, to });
        let window = Window { pane: 0, x: part(1100.0, 1200.0), y: part(0.0, 0.5) };
        let elsewhere = Window { pane: 7, x: None, y: part(-1e-9, 1e90) };
        let views = [
            (40.0, 30.0, vec![]),
            (3840.0, 2160.0, vec![]),
            (640.0, 480.0, vec![window, elsewhere]),
        ];
        for (width, height, windows) in views {
            let asked = asked(&self.info, plain, self.settings.clone(), WIDTH);
            let view = ViewOwned { width, height, windows };
            let case = format!("a plain table in {view:?}");
            must(&case, &self.over(ask(RequestOwned { view, ..asked.request().clone() }, plain)));
        }
    }

    /// `ask` over the app's chart where this chart is an overlay.
    fn over(&self, ask: Ask) -> Ask {
        if self.info.kind == ChartKind::Overlay {
            ask.over(Arc::clone(&self.under))
        } else {
            ask
        }
    }

    /// What it draws, as text that is the same for the same bits.
    fn made(&self, case: &str, ask: &Ask, rows: usize) -> Result<String, JobErrorOwned> {
        let case = format!("{}, {case}", self.info.id);
        match draw(self.module, &self.info, ask, rows) {
            Ok(picture) => Ok(format!("{:?}", picture.checked())),
            Err(Failure::Run(error)) => refusal(&case, Err(error)),
            // an axis may have no place for honest numbers: a log axis for numbers below 0
            Err(Failure::Draw(error @ (DrawError::Data { .. } | DrawError::Layout(_)))) if !case.contains("plain") => {
                Ok(format!("no picture: {error}"))
            }
            Err(error) => panic!("{case}: {error}: {error:?}"),
        }
    }

    fn same_however_cut(&self, case: &str, ask: &Ask) -> Result<String, JobErrorOwned> {
        let whole = self.made(case, ask, usize::MAX);
        for rows in [1, 7] {
            let cut = self.made(case, ask, rows);
            assert!(whole == cut, "{}, {case}: {rows} rows at a time give another drawing", self.info.id);
        }
        whole
    }

    /// Calls of a host that breaks the contract end the job.
    fn wrong_calls(&self, ask: &Ask, tables: &[Table]) {
        let request = ask.request();
        let begin = || block_on(self.module.begin(self.cx, request.clone())).expect("a plain table is taken");
        let id = &self.info.id;
        let first = tables.first().map(|table| table.cells.clone()).unwrap_or_default();
        let block = |table| blocks(table, first.clone()).into_iter().next();
        if let (Some(right), Some(elsewhere)) = (block(0), block(u16::MAX)) {
            let short = BlockOwned { columns: Vec::new(), ..right };
            for (case, wrong) in [("a block of no table", elsewhere), ("a block without its columns", short)] {
                let job = begin();
                is_bad_call(&format!("{id}, {case}"), &block_on(self.module.write(self.cx, job, wrong)));
                is_gone(&format!("{id}, {case}"), &block_on(self.module.take(self.cx, job)));
            }
            let job = begin();
            is_bad_call(&format!("{id}, an end before the last row"), &block_on(self.module.finish(self.cx, job)));
        }
        let job = begin();
        is_bad_call(&format!("{id}, a call that is not due"), &block_on(self.module.take(self.cx, job)));
        let no_chart = RequestOwned { chart: format!("{id}-other"), ..request.clone() };
        assert!(block_on(self.module.begin(self.cx, no_chart)).is_err(), "{id}: a chart that is not there begins");
        let blind = ViewOwned { width: f32::NAN, ..request.view.clone() };
        let blind = RequestOwned { view: blind, ..request.clone() };
        is_bad_call(&format!("{id}, a tile without a size"), &block_on(self.module.begin(self.cx, blind)));
    }

    /// A drawing stopped at any call leaves nothing behind.
    fn stopped(&self, ask: &Ask, made: &str) {
        for stop in 1..=STOPS_MAX {
            match draw_until(self.module, &self.info, ask, 50, Some(stop)) {
                Err(Failure::Run(RunError::Stopped)) => {}
                Ok(whole) => {
                    assert_eq!(format!("{whole:?}"), made, "{}: another drawing after it was stopped", self.info.id);
                    return;
                }
                Err(e) => panic!("{}: stopped at call {stop}: {e:?}", self.info.id),
            }
        }
    }

    /// Works that are begun and dropped make room for others.
    fn dropped(&self, ask: &Ask) {
        for _ in 0..DROPPED {
            let job = block_on(self.module.begin(self.cx, ask.request().clone()));
            let job = job.unwrap_or_else(|e| panic!("{}: a dropped work keeps its place: {e:?}", self.info.id));
            block_on(self.module.cancel(self.cx, job)).expect("a work can be cancelled");
            is_gone(&self.info.id, &block_on(self.module.finish(self.cx, job)));
        }
    }
}
