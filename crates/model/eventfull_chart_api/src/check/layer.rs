//! Layers and their marks: how many rows each has, and what goes with what.

use super::structure::{Counts, Floor, PlaneKind, is_place, unit};
use crate::limits::{CIRCLES_MAX, FIELDS_MAX, GAPS_MAX, GRIDS_MAX, LEVEL_CELLS_MAX, LEVELS_MAX, MARKS_MAX, SIZE_MAX, WIDTH_MAX};
use crate::refused::{at_most, require};
use crate::{
    Bars, Cells, Click, Contours, Dash, Data, Error, Field, FieldValues, Gap, GapWhy, Grow, Layer, Look, Mark, RegionMark, Role, Rule,
    Series, Side, Symbol, Track, What, Why,
};

impl Counts<'_, '_> {
    pub(super) fn layer(&mut self, layer: &Layer<'_>, floor: Floor) -> Result<(), Why> {
        self.text_or_none(layer.name)?;
        look(layer.look)?;
        let is_xy = floor.plane == PlaneKind::Xy;
        match layer.side {
            Side::Left => {}
            Side::Right => require(floor.has_right, Why::NoPlace(What::Axis))?,
            Side::Unknown(_) => return Err(Why::Newer(What::Axis)),
        }
        require(is_place(layer.lift) && (is_xy || layer.lift == 0.0), Why::Number(What::Lift))?;
        let only_xy = matches!(
            layer.mark,
            Mark::Bars(_) | Mark::Sticks(_) | Mark::Band(_) | Mark::Region(_) | Mark::Rule(_) | Mark::Cells(_)
        );
        require(is_xy || !only_xy, Why::Unfit(What::Mark))?;
        let rows = self.mark(&layer.mark)?;
        if let Some(shades) = &layer.shades {
            let takes = matches!(layer.mark, Mark::Points(_) | Mark::Circles(_) | Mark::Boxes(_));
            require(takes, Why::Unfit(What::Shade))?;
            self.rows(shades.values, What::Shade, rows)?;
            self.heat(&shades.heat)?;
            if matches!(layer.mark, Mark::Points(ref s) if s.x_error.is_none() && s.y_error.is_none()) {
                // each has a colour of its own, so they are drawn one by one
                self.singles(rows)?;
            }
        }
        self.together()?;
        if let Some(ids) = layer.ids {
            self.whole(ids, What::Id, rows)?;
        }
        at_most(What::Field, layer.card.len() as u64, FIELDS_MAX as u64)?;
        for field in layer.card.iter() {
            self.field(&field.map_err(Why::Bytes)?, rows)?;
        }
        match &layer.click {
            Some(click) => {
                // a mark over the app's own data must not be what sets a device
                let sets = matches!(click, Click::Set { .. });
                require(!(sets && floor.is_overlay), Why::NotAllowed(What::Click))?;
                self.click(click, rows, layer.card.len())
            }
            None => Ok(()),
        }
    }

    /// Checks the marks and gives how many rows they have.
    fn mark(&mut self, mark: &Mark<'_>) -> Result<u32, Why> {
        match mark {
            Mark::Line(s) | Mark::Area(s) | Mark::Sticks(s) => self.series(s),
            Mark::Points(s) => {
                let rows = self.series(s)?;
                // points without errors are reduced to the pixels there are, errors are drawn one by one
                let singles = if s.x_error.is_some() || s.y_error.is_some() { rows } else { 0 };
                self.singles(singles)?;
                Ok(rows)
            }
            Mark::Outline(s) => {
                let rows = self.series(s)?;
                self.singles(rows)
            }
            Mark::Bars(bars) => self.bars(bars),
            Mark::Band(band) => {
                let rows = self.data(band.x, What::Spot)?;
                self.rows(band.low, What::Value, rows)?;
                self.rows(band.high, What::Value, rows)?;
                Ok(rows)
            }
            Mark::Region(RegionMark { x, y }) => {
                require(x.is_some() || y.is_some(), Why::TooFew(What::Spot))?;
                let fits = [x, y].into_iter().flatten().all(|r| is_place(r.from) && is_place(r.to) && r.from <= r.to);
                require(fits, Why::Number(What::Spot))?;
                Ok(1)
            }
            Mark::Rule(rule) => {
                let (Rule::X(v) | Rule::Y(v)) = rule else {
                    return Err(Why::Newer(What::Mark));
                };
                require(is_place(*v), Why::Number(What::Spot))?;
                Ok(1)
            }
            Mark::Cells(Cells { x_edges, y_edges, values, heat, written }) => {
                let cells = self.grid([*x_edges, *y_edges], *values)?;
                self.heat(heat)?;
                self.grids += 1;
                at_most(What::Grid, self.grids, GRIDS_MAX)?;
                if *written {
                    self.written(cells)?;
                }
                Ok(cells)
            }
            Mark::Contours(contours) => self.contours(contours),
            Mark::Circles(circles) => {
                let rows = self.spots(&[circles.x, circles.y], &[circles.radius])?;
                self.circles = self.circles.saturating_add(rows.into());
                at_most(What::Circle, self.circles, CIRCLES_MAX)?;
                Ok(rows)
            }
            Mark::Arrows(a) => self.spots(&[a.from_x, a.from_y, a.to_x, a.to_y], &[]),
            Mark::Boxes(b) => self.spots(&[b.from_x, b.from_y, b.to_x, b.to_y], &[]),
            Mark::Names(names) => {
                let rows = self.spots(&[names.x, names.y], &[])?;
                let has = names.texts.len() as u64;
                require(has == u64::from(rows), Why::Unequal { what: What::Text, has, want: rows.into() })?;
                self.texts(&names.texts)?;
                Ok(rows)
            }
            Mark::Unknown(_) => Err(Why::Newer(What::Mark)),
        }
    }

    /// Counts marks that are drawn one by one.
    fn singles(&mut self, rows: u32) -> Result<u32, Why> {
        self.marks = self.marks.saturating_add(rows.into());
        at_most(What::Mark, self.marks, MARKS_MAX)?;
        Ok(rows)
    }

    /// Marks with a place each, from columns that are as long as each other.
    fn spots(&mut self, places: &[Data], radii: &[Data]) -> Result<u32, Why> {
        let mut rows = None;
        for (data, what) in places.iter().map(|d| (*d, What::Spot)).chain(radii.iter().map(|d| (*d, What::Radius))) {
            match rows {
                None => rows = Some(self.data(data, what)?),
                Some(rows) => self.rows(data, what, rows)?,
            }
        }
        self.singles(rows.unwrap_or(0))
    }

    fn series(&mut self, series: &Series<'_>) -> Result<u32, Why> {
        let rows = self.data(series.x, What::Spot)?;
        self.rows(series.y, What::Value, rows)?;
        self.gaps += series.gaps.len();
        at_most(What::Gap, self.gaps as u64, GAPS_MAX as u64)?;
        let mut end = 0;
        for gap in series.gaps.iter() {
            let Gap { from, to, why } = gap.map_err(Why::Bytes)?;
            require(!matches!(why, GapWhy::Unknown(_)), Why::Newer(What::Gap))?;
            require(end <= from && from < to && to <= rows, Why::Order(What::Gap))?;
            end = to;
        }
        for error in [series.x_error, series.y_error].into_iter().flatten() {
            match error {
                Error::Same(v) => require(is_place(v) && v >= 0.0, Why::Number(What::Error))?,
                Error::Each(each) => self.rows(each, What::Error, rows)?,
                Error::Between { under, over } => {
                    self.rows(under, What::Error, rows)?;
                    self.rows(over, What::Error, rows)?;
                }
                Error::Count => {}
                Error::Unknown(_) => return Err(Why::Newer(What::Error)),
            }
        }
        Ok(rows)
    }

    fn bars(&mut self, bars: &Bars) -> Result<u32, Why> {
        require(!matches!(bars.grow, Grow::Unknown(_)), Why::Newer(What::Mark))?;
        let rows = self.data(bars.heights, What::Value)?;
        self.rows(bars.edges, What::Edge, rows.saturating_add(1))?;
        if let Some(base) = bars.base {
            self.rows(base, What::Value, rows)?;
        }
        Ok(rows)
    }

    /// The cells of a grid, at least one.
    fn grid(&mut self, edges: [Data; 2], values: Data) -> Result<u32, Why> {
        let mut want = 1u64;
        for edges in edges {
            let edges = self.data(edges, What::Edge)?;
            require(edges >= 2, Why::TooFew(What::Edge))?;
            want *= u64::from(edges) - 1;
        }
        let has = self.data(values, What::Value)?;
        require(u64::from(has) == want, Why::Unequal { what: What::Value, has: has.into(), want })?;
        Ok(has)
    }

    fn contours(&mut self, contours: &Contours<'_>) -> Result<u32, Why> {
        let Contours { x_edges, y_edges, values, levels } = contours;
        let cells = self.grid([*x_edges, *y_edges], *values)?;
        let count = levels.len() as u64;
        require(count > 0, Why::TooFew(What::Level))?;
        at_most(What::Level, count, LEVELS_MAX as u64)?;
        self.level_cells = self.level_cells.saturating_add(count * u64::from(cells));
        at_most(What::LevelCell, self.level_cells, LEVEL_CELLS_MAX)?;
        let mut before = f64::NEG_INFINITY;
        for level in levels.iter() {
            let level = level.map_err(Why::Bytes)?;
            require(is_place(level), Why::Number(What::Level))?;
            require(before < level, Why::Order(What::Level))?;
            before = level;
        }
        Ok(1)
    }

    fn field(&mut self, field: &Field<'_>, rows: u32) -> Result<(), Why> {
        self.text(field.name)?;
        match &field.values {
            FieldValues::Number { unit: of, values } => {
                unit(of)?;
                self.rows(*values, What::Field, rows)
            }
            FieldValues::Text { texts, which } => {
                self.texts(texts)?;
                self.whole(*which, What::Field, rows)
            }
            FieldValues::Unknown(_) => Err(Why::Newer(What::Field)),
        }
    }

    fn click(&mut self, click: &Click<'_>, rows: u32, fields: usize) -> Result<(), Why> {
        let tables = self.offered.tables;
        match click {
            Click::Show { track, at } => {
                match track {
                    Track::Same(track) => require((*track as usize) < self.offered.tracks.len(), Why::NoPlace(What::Track))?,
                    Track::Each(tracks) => self.whole(*tracks, What::Track, rows)?,
                    Track::Unknown(_) => return Err(Why::Newer(What::Track)),
                }
                at.map_or(Ok(()), |at| self.whole(at, What::Tick, rows))
            }
            Click::Select { table, rows: of } => {
                require(tables.get(usize::from(*table)).is_some(), Why::NoPlace(What::Table))?;
                self.whole(*of, What::Row, rows)
            }
            Click::Filter { table, column, from, to } => {
                let table = tables.get(usize::from(*table)).ok_or(Why::NoPlace(What::Table))?;
                let column = table.columns.get(usize::from(*column)).ok_or(Why::NoPlace(What::Table))?;
                require(column.is_some(), Why::Unfit(What::Table))?;
                self.rows(*from, What::Click, rows)?;
                self.rows(*to, What::Click, rows)
            }
            Click::Copy { field } => require(usize::from(*field) < fields, Why::NoPlace(What::Field)),
            Click::Set { property, unit, values } => {
                require(self.offered.may_set, Why::NotAllowed(What::Click))?;
                let property = self.offered.properties.get(usize::from(*property)).ok_or(Why::NoPlace(What::Property))?;
                require(property.unit == *unit, Why::Unfit(What::Unit))?;
                self.rows(*values, What::Property, rows)
            }
            Click::Unknown(_) => Err(Why::Newer(What::Click)),
        }
    }
}

fn look(look: Look) -> Result<(), Why> {
    let newer = matches!(look.role, Role::Unknown(_)) || matches!(look.dash, Dash::Unknown(_)) || matches!(look.symbol, Symbol::Unknown(_));
    require(!newer, Why::Newer(What::Look))?;
    // NaN is not over 0
    let fits = |v: f32, max: f32| v > 0.0 && v <= max;
    require(fits(look.width, WIDTH_MAX) && fits(look.size, SIZE_MAX), Why::Number(What::Look))
}
