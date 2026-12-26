//! Charts that keep the contract.

use eventfull_chart_module::api::{
    ChartInfoOwned, ChartKind, Circles, ClickOwned, MarkOwned, OnOwned, OverOwned, RequestOwned, Role, Rule, ShadesOwned, Track,
};
use eventfull_chart_module::tables::{InputInfoOwned, KindNeeded, RoleNeeded};
use eventfull_chart_module::{
    Chart, Desk, Module, Result, Sent, Sheet, Work, axis, even, is_place, layer, need, number, or_gap, pane, series, share, unfit, xy,
};

/// The most rows a chart of the trial takes.
const ROWS_MAX: u64 = 100_000;

/// The honest module.
pub fn honest() -> Module {
    let module = Module::new("tech.vhrd.trial-charts", "Trial charts", "1.0.0", "MIT");
    module.chart(Points).chart(Cells).chart(Supply).chart(Limit)
}

pub(crate) fn info(id: &str, kind: ChartKind, inputs: Vec<InputInfoOwned>) -> ChartInfoOwned {
    ChartInfoOwned {
        id: id.to_owned(),
        label: format!("Trial {id}"),
        about: "A chart of the trial.".to_owned(),
        menu: "Trial".to_owned(),
        settings: vec![],
        kind,
        inputs,
        tracks_max: 0,
        properties_max: 0,
    }
}

pub(crate) fn curve() -> InputInfoOwned {
    InputInfoOwned {
        label: "Curve".to_owned(),
        tables_min: 1,
        tables_max: 1,
        needs: vec![
            need("Across", KindNeeded::Number, RoleNeeded::Independent),
            need("Up", KindNeeded::Number, RoleNeeded::Measured),
        ],
    }
}

/// The rows of the curve that have a place across: which, where, and how high.
async fn rows(desk: &mut Desk) -> Result<Vec<(u32, f64, f64)>> {
    let table = desk.numbers(ROWS_MAX).await?.pop().unwrap_or_default();
    let [x, y] = <[Vec<f64>; 2]>::try_from(table).expect("the kit checked the request");
    let rows = (0..).zip(x.into_iter().zip(y)).map(|(row, (x, y))| (row, x, or_gap(y)));
    Ok(rows.filter(|(_, x, _)| is_place(*x)).collect())
}

/// Each row as a point, whose click selects the row.
struct Points;

impl Chart for Points {
    fn info(&self) -> ChartInfoOwned {
        info("points", ChartKind::Tile, vec![curve()])
    }

    fn draw(&self, _: RequestOwned, mut desk: Desk) -> Work<Result<Sent>> {
        Box::pin(async move {
            let rows = rows(&mut desk).await?;
            desk.rest(Some(share(0.5))).await;
            let mut sheet = Sheet::default();
            let x = sheet.numbers(rows.iter().map(|(_, x, _)| *x));
            let y = sheet.numbers(rows.iter().map(|(_, _, y)| *y));
            let mut points = layer("", MarkOwned::Points(series(x, y)), Role::Series(0));
            points.card = vec![number("Up", "", y)];
            points.click = Some(ClickOwned::Select { table: 0, rows: sheet.whole(rows.iter().map(|(row, ..)| *row)) });
            Ok(sheet.chart(vec![pane(xy(axis("Across", ""), axis("Up", "")), vec![points])], &["Made for a test."]))
        })
    }
}

/// A cell per track in a row, in the colour of the first numbers. A click shows the track.
struct Cells;

impl Chart for Cells {
    fn info(&self) -> ChartInfoOwned {
        ChartInfoOwned { tracks_max: 96, ..info("cells", ChartKind::Tile, vec![curve()]) }
    }

    fn draw(&self, request: RequestOwned, mut desk: Desk) -> Work<Result<Sent>> {
        Box::pin(async move {
            let mut heights = Vec::new();
            // block by block, as a chart does that keeps only what it draws
            while let Some(block) = desk.next().await {
                let cells = block.columns.get(1).and_then(|cells| cells.as_numbers()).unwrap_or_default();
                heights.extend(cells.iter().copied().take(request.tracks.len() - heights.len().min(request.tracks.len())));
            }
            let count = heights.len() as u32;
            let mut sheet = Sheet::default();
            let warmth = sheet.numbers(heights.into_iter().map(or_gap));
            let mark = Circles {
                x: even(0.0, 1.0, count),
                y: even(0.0, 0.0, count),
                radius: even(0.4, 0.0, count),
            };
            let mut cells = layer("", MarkOwned::Circles(mark), Role::Series(0));
            cells.shades = Some(ShadesOwned { values: warmth, heat: axis("Warmth", "°C") });
            cells.card = vec![number("Warmth", "°C", warmth)];
            cells.click = Some(ClickOwned::Show { track: Track::Each(even(0.0, 1.0, count)), at: None });
            Ok(sheet.chart(vec![pane(xy(axis("Cell", ""), axis("", "")), vec![cells])], &[]))
        })
    }
}

/// Steps of 1 V. A click sets the first property to its step, where a person allowed it.
struct Supply;

impl Chart for Supply {
    fn info(&self) -> ChartInfoOwned {
        ChartInfoOwned { properties_max: 1, ..info("supply", ChartKind::Tile, vec![]) }
    }

    fn draw(&self, request: RequestOwned, _: Desk) -> Work<Result<Sent>> {
        Box::pin(async move {
            let steps = even(1.0, 1.0, 5);
            let mut points = layer("", MarkOwned::Points(series(steps, steps)), Role::Busy);
            points.card = vec![number("Voltage", "V", steps)];
            if let Some(property) = request.properties.first().filter(|_| request.may_set) {
                points.click = Some(ClickOwned::Set { property: 0, unit: property.unit.clone(), values: steps });
            }
            Ok(Sheet::default().chart(vec![pane(xy(axis("Step", "V"), axis("", "V")), vec![points])], &[]))
        })
    }
}

/// A limit over a chart of the app that counts volts.
struct Limit;

impl Chart for Limit {
    fn info(&self) -> ChartInfoOwned {
        info("limit", ChartKind::Overlay, vec![])
    }

    fn draw(&self, request: RequestOwned, _: Desk) -> Work<Result<Sent>> {
        Box::pin(async move {
            let is_volts = |on: &OnOwned| matches!(on, OnOwned::Xy { y, .. } if y.unit == "V");
            let mut grounds = request.grounds.into_iter().zip(0_u16..);
            let Some((ground, pane)) = grounds.find(|(ground, _)| is_volts(&ground.on)) else {
                return Err(unfit(eventfull_chart_module::tables::Place::All, "The limit needs a chart with volts."));
            };
            let limit = layer("limit", MarkOwned::Rule(Rule::Y(3.3)), Role::Fault);
            Ok(Sheet::default().overlay(vec![OverOwned { pane, on: ground.on, layers: vec![limit] }]))
        })
    }
}
