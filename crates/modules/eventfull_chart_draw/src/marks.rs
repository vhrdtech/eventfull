//! Layers and their marks.

use std::collections::BTreeMap;

use eventfull_chart_api::{
    Bars, CellsOwned, Checked, ContoursOwned, Dash, Data, Error, Gap, GapWhy, Grow, LayerOwned, Look, MarkOwned, Place, Role, Rule,
    SeriesOwned, ShadesOwned, Side, Symbol,
};
use eventfull_table_api::Region;
use ve_chart as ve;

use crate::DrawError;
use crate::axes::{Bad, axis};

/// Makes marks from the numbers of a drawing.
pub(crate) struct Marks<'a> {
    checked: &'a Checked,
    /// The columns made so far, by where they come from: marks that use the same one share it.
    columns: BTreeMap<(bool, u16, u16), ve::Column>,
}

impl<'a> Marks<'a> {
    pub(crate) const fn new(checked: &'a Checked) -> Self {
        Self { checked, columns: BTreeMap::new() }
    }

    /// The layers of the pane at `pane`.
    pub(crate) fn layers(&mut self, pane: usize, layers: &[LayerOwned]) -> Result<Vec<ve::Layer>, DrawError> {
        let layer = |(layer, from): (usize, &LayerOwned)| self.layer(from).map_err(|bad| DrawError::at(Place::Layer { pane, layer }, bad));
        layers.iter().enumerate().map(layer).collect()
    }

    fn layer(&mut self, from: &LayerOwned) -> Result<ve::Layer, Bad> {
        let mut layer = ve::Layer::new(from.name.as_str(), self.mark(&from.mark)?, look(from.look, from.click.is_some())?).lift(from.lift);
        match from.side {
            Side::Left => {}
            Side::Right => layer = layer.right(),
            Side::Unknown(_) => return Err(Bad::Newer),
        }
        if let Some(ShadesOwned { values, heat }) = &from.shades {
            layer = layer.shaded(ve::Shades::new(self.list(values), axis(heat)?)?);
        }
        Ok(layer)
    }

    fn mark(&mut self, mark: &MarkOwned) -> Result<ve::Mark, Bad> {
        Ok(match mark {
            MarkOwned::Line(s) => ve::Mark::Line(self.series(s)?),
            MarkOwned::Points(s) => ve::Mark::Points(self.series(s)?),
            MarkOwned::Sticks(s) => ve::Mark::Sticks(self.series(s)?),
            MarkOwned::Area(s) => ve::Mark::Area(self.series(s)?),
            MarkOwned::Outline(s) => ve::Mark::Outline(self.series(s)?),
            MarkOwned::Bars(bars) => self.bars(bars)?,
            MarkOwned::Band(band) => ve::Mark::Band(ve::Band::new(self.column(&band.x), self.column(&band.low), self.column(&band.high))?),
            MarkOwned::Region(region) => {
                let ends = |of: Option<Region>| of.map(|r| [r.from, r.to]);
                ve::Mark::Region { x: ends(region.x), y: ends(region.y) }
            }
            MarkOwned::Rule(Rule::X(v)) => ve::Mark::Rule(ve::Rule::X(*v)),
            MarkOwned::Rule(Rule::Y(v)) => ve::Mark::Rule(ve::Rule::Y(*v)),
            MarkOwned::Cells(CellsOwned { x_edges, y_edges, values, heat, written }) => {
                let cells = ve::Cells::new(self.column(x_edges), self.column(y_edges), self.list(values), axis(heat)?)?;
                ve::Mark::Cells { cells, written: *written }
            }
            MarkOwned::Contours(ContoursOwned { x_edges, y_edges, values, levels }) => {
                let plain = ve::Axis::new("", "");
                let cells = ve::Cells::new(self.column(x_edges), self.column(y_edges), self.list(values), plain)?;
                ve::Mark::Contours(ve::Contours::new(&cells, levels))
            }
            MarkOwned::Circles(circles) => {
                let [x, y, radius] = [&circles.x, &circles.y, &circles.radius].map(|data| self.checked.numbers(data));
                let all = (0..x.len()).map(|row| ve::Circle::new([x.at(row), y.at(row)], radius.at(row)));
                ve::Mark::Circles(all.collect())
            }
            MarkOwned::Arrows(a) => ve::Mark::Arrows(self.pairs([&a.from_x, &a.from_y, &a.to_x, &a.to_y])),
            MarkOwned::Boxes(b) => ve::Mark::Boxes(ve::Boxes::new(self.pairs([&b.from_x, &b.from_y, &b.to_x, &b.to_y]))),
            MarkOwned::Names(names) => {
                let [x, y] = [&names.x, &names.y].map(|data| self.checked.numbers(data));
                let all = names.texts.iter().enumerate();
                ve::Mark::Names(all.map(|(row, text)| ve::Name::new([x.at(row), y.at(row)], text.as_str())).collect())
            }
            MarkOwned::Rule(Rule::Unknown(_)) | MarkOwned::Unknown(_) => return Err(Bad::Newer),
        })
    }

    /// Two places for each row.
    fn pairs(&self, data: [&Data; 4]) -> Vec<[[f64; 2]; 2]> {
        let [a, b, c, d] = data.map(|data| self.checked.numbers(data));
        (0..a.len()).map(|row| [[a.at(row), b.at(row)], [c.at(row), d.at(row)]]).collect()
    }

    fn list(&self, data: &Data) -> Vec<f64> {
        self.checked.numbers(data).iter().collect()
    }

    fn column(&mut self, data: &Data) -> ve::Column {
        let key = match data {
            // a step of 0 is no even column there
            Data::Even { start, step, rows } if *step != 0.0 => {
                return ve::Column::Even { start: *start, step: *step, len: *rows as usize };
            }
            Data::Sent(column) => (false, 0, *column),
            Data::Offered(at) => (true, at.table, at.column),
            Data::Even { .. } | Data::Unknown(_) => return self.list(data).into(),
        };
        if let Some(made) = self.columns.get(&key) {
            return made.clone();
        }
        let made = ve::Column::from(self.list(data));
        self.columns.insert(key, made.clone());
        made
    }

    fn series(&mut self, from: &SeriesOwned) -> Result<ve::Series, Bad> {
        let gap = |Gap { from, to, why }: &Gap| {
            let why = match why {
                GapWhy::NotRecorded => ve::GapWhy::NotRecorded,
                GapWhy::NotTrusted => ve::GapWhy::NotTrusted,
                GapWhy::LeftOut => ve::GapWhy::LeftOut,
                GapWhy::Unknown(_) => return Err(Bad::Newer),
            };
            Ok(ve::Gap { rows: *from as usize..*to as usize, why })
        };
        let gaps = from.gaps.iter().map(gap).collect::<Result<_, _>>()?;
        let series = ve::Series::with_gaps(self.column(&from.x), self.column(&from.y), gaps)?;
        if from.x_error.is_none() && from.y_error.is_none() {
            return Ok(series);
        }
        let errors = [self.error(from.x_error)?, self.error(from.y_error)?];
        Ok(series.with_errors(errors)?)
    }

    fn error(&mut self, error: Option<Error>) -> Result<Option<ve::Error>, Bad> {
        Ok(match error {
            None => None,
            Some(Error::Same(v)) => Some(ve::Error::Same(v)),
            Some(Error::Each(each)) => Some(ve::Error::Each(self.column(&each))),
            Some(Error::Between { under, over }) => Some(ve::Error::Between { under: self.column(&under), over: self.column(&over) }),
            Some(Error::Count) => Some(ve::Error::Count),
            Some(Error::Unknown(_)) => return Err(Bad::Newer),
        })
    }

    fn bars(&mut self, bars: &Bars) -> Result<ve::Mark, Bad> {
        let mut bins = ve::Bins::new(self.column(&bars.edges), self.column(&bars.heights))?;
        if let Some(base) = &bars.base {
            bins = bins.with_base(self.column(base))?;
        }
        let grow = match bars.grow {
            Grow::Up => ve::Grow::Up,
            Grow::Right => ve::Grow::Right,
            Grow::Unknown(_) => return Err(Bad::Newer),
        };
        Ok(ve::Mark::Bars { bins, grow })
    }
}

/// The least width of a line and size of a point in a layer with a click, in points: what can be clicked can be seen.
const CLICKED_MIN: [f32; 2] = [1.0, 3.0];

fn look(look: Look, has_click: bool) -> Result<ve::Look, Bad> {
    let role = match look.role {
        Role::Series(n) => ve::Role::Series(n),
        Role::Outline => ve::Role::Outline,
        Role::Quiet => ve::Role::Quiet,
        Role::Busy => ve::Role::Busy,
        Role::Warning => ve::Role::Warning,
        Role::Fault => ve::Role::Fault,
        Role::Unknown(_) => return Err(Bad::Newer),
    };
    let dash = match look.dash {
        Dash::Solid => ve::Dash::Solid,
        Dash::Dashed => ve::Dash::Dashed,
        Dash::Dotted => ve::Dash::Dotted,
        Dash::DashDot => ve::Dash::DashDot,
        Dash::Unknown(_) => return Err(Bad::Newer),
    };
    let symbol = match look.symbol {
        Symbol::Dot => ve::Symbol::Dot,
        Symbol::Ring => ve::Symbol::Ring,
        Symbol::Square => ve::Symbol::Square,
        Symbol::Triangle => ve::Symbol::Triangle,
        Symbol::Diamond => ve::Symbol::Diamond,
        Symbol::Plus => ve::Symbol::Plus,
        Symbol::Cross => ve::Symbol::Cross,
        Symbol::Unknown(_) => return Err(Bad::Newer),
    };
    let [width, size] = if has_click { CLICKED_MIN } else { [0.0; 2] };
    let made = ve::Look::role(role)
        .dash(dash)
        .symbol(symbol)
        .width(look.width.max(width))
        .size(look.size.max(size));
    Ok(if look.named { made } else { made.unnamed() })
}
