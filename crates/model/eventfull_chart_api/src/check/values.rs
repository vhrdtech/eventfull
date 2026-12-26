//! The numbers of a drawing: each is one that its mark may have.

use std::collections::BTreeMap;

use eventfull_table_api::{ColumnAt, ValuesOwned};

use super::checked::{Checked, Kept, Tables};
use super::structure::is_place;
use crate::limits::{SCATTERED_LAYER_MAX, SCATTERED_MAX};
use crate::refused::{at_most, require};
use crate::{
    ClickOwned, Data, DrawingOwned, Error, FieldValuesOwned, LayerOwned, MarkOwned, Place, Refused, SeriesOwned, Track, What, Why,
};

/// The rows of a mark that are wrong, or what else.
type Found = Result<(), (Option<usize>, Why)>;

/// Checks the numbers of `drawing`, whose structure is right.
pub(super) fn check(drawing: DrawingOwned, sent: Vec<ValuesOwned>, tables: &impl Tables, kept: Kept) -> Result<Checked, Refused> {
    let mut checked = Checked { drawing, sent, offered: BTreeMap::new(), kept };
    let mut columns = BTreeMap::new();
    for pane in 0..checked.panes() {
        for (layer, info) in checked.layers(pane).iter().enumerate() {
            let at = |why| Refused { at: Place::Layer { pane, layer }, why };
            for data in all(info) {
                if let Data::Offered(place) = data {
                    take(&mut columns, *place, tables, &checked.kept).map_err(at)?;
                }
            }
        }
    }
    checked.offered = columns;
    let mut scattered = 0u64;
    for pane in 0..checked.panes() {
        for (layer, info) in checked.layers(pane).iter().enumerate() {
            let at = |(row, why): (Option<usize>, Why)| {
                let place = Place::Layer { pane, layer };
                Refused {
                    at: row.map_or(place, |row| Place::Mark { pane, layer, row }),
                    why,
                }
            };
            let look = Look { checked: &checked };
            look.layer(info).map_err(at)?;
            scattered = scattered.saturating_add(look.scattered(pane, info));
            at_most(What::Scattered, scattered, SCATTERED_MAX).map_err(|why| at((None, why)))?;
        }
    }
    Ok(checked)
}

/// Takes a column of the app, once however many marks use it.
fn take(columns: &mut BTreeMap<(u16, u16), ValuesOwned>, at: ColumnAt, tables: &impl Tables, kept: &Kept) -> Result<(), Why> {
    let key = (at.table, at.column);
    if columns.contains_key(&key) {
        return Ok(());
    }
    let table = kept.tables.get(usize::from(at.table)).ok_or(Why::NoPlace(What::Table))?;
    let stored = table.columns.get(usize::from(at.column)).copied().flatten();
    let values = tables.column(table.key, at.column).ok_or(Why::NoPlace(What::Table))?;
    let has = values.len() as u64;
    require(stored.is_some() && values.stored() == stored, Why::Unfit(What::Table))?;
    require(has == u64::from(table.rows), Why::Unequal { what: What::Row, has, want: table.rows.into() })?;
    columns.insert(key, values);
    Ok(())
}

/// Every column of numbers that a layer names.
fn all(layer: &LayerOwned) -> Vec<&Data> {
    let mut all = Vec::new();
    match &layer.mark {
        MarkOwned::Line(s) | MarkOwned::Points(s) | MarkOwned::Sticks(s) | MarkOwned::Area(s) | MarkOwned::Outline(s) => {
            all.extend([&s.x, &s.y]);
            for error in [&s.x_error, &s.y_error].into_iter().flatten() {
                match error {
                    Error::Each(each) => all.push(each),
                    Error::Between { under, over } => all.extend([under, over]),
                    Error::Same(_) | Error::Count | Error::Unknown(_) => {}
                }
            }
        }
        MarkOwned::Bars(bars) => {
            all.extend([&bars.edges, &bars.heights]);
            all.extend(&bars.base);
        }
        MarkOwned::Band(band) => all.extend([&band.x, &band.low, &band.high]),
        MarkOwned::Cells(cells) => all.extend([&cells.x_edges, &cells.y_edges, &cells.values]),
        MarkOwned::Contours(lines) => all.extend([&lines.x_edges, &lines.y_edges, &lines.values]),
        MarkOwned::Circles(circles) => all.extend([&circles.x, &circles.y, &circles.radius]),
        MarkOwned::Arrows(a) => all.extend([&a.from_x, &a.from_y, &a.to_x, &a.to_y]),
        MarkOwned::Boxes(b) => all.extend([&b.from_x, &b.from_y, &b.to_x, &b.to_y]),
        MarkOwned::Names(names) => all.extend([&names.x, &names.y]),
        MarkOwned::Region(_) | MarkOwned::Rule(_) | MarkOwned::Unknown(_) => {}
    }
    all.extend(layer.shades.as_ref().map(|shades| &shades.values));
    all.extend(&layer.ids);
    all.extend(layer.card.iter().filter_map(|field| match &field.values {
        FieldValuesOwned::Number { values, .. } => Some(values),
        FieldValuesOwned::Text { which, .. } => Some(which),
        FieldValuesOwned::Unknown(_) => None,
    }));
    match &layer.click {
        Some(ClickOwned::Show { track, at }) => {
            if let Track::Each(tracks) = track {
                all.push(tracks);
            }
            all.extend(at);
        }
        Some(ClickOwned::Select { rows, .. }) => all.push(rows),
        Some(ClickOwned::Filter { from, to, .. }) => all.extend([from, to]),
        Some(ClickOwned::Set { values, .. }) => all.push(values),
        Some(ClickOwned::Copy { .. } | ClickOwned::Unknown(_)) | None => {}
    }
    all
}

struct Look<'a> {
    checked: &'a Checked,
}

impl Look<'_> {
    /// What `layer` adds to the rows that no search along x reduces.
    fn scattered(&self, pane: usize, layer: &LayerOwned) -> u64 {
        let (MarkOwned::Line(s) | MarkOwned::Points(s) | MarkOwned::Sticks(s) | MarkOwned::Area(s)) = &layer.mark else {
            return 0;
        };
        let x = self.checked.numbers(&s.x);
        let keeps = |goes: fn(&f64, &f64) -> bool| (1..x.len()).all(|row| goes(&x.at(row - 1), &x.at(row)));
        let is_in_order = self.checked.is_xy(pane) && (keeps(f64::le) || keeps(f64::ge));
        if is_in_order {
            0
        } else {
            (x.len() as u64).min(SCATTERED_LAYER_MAX)
        }
    }

    fn layer(&self, layer: &LayerOwned) -> Found {
        self.mark(&layer.mark)?;
        if let Some(shades) = &layer.shades {
            self.values(&shades.values, What::Shade)?;
        }
        if let Some(ids) = &layer.ids {
            self.whole(ids, What::Id, |id| u64::try_from(id).is_ok())?;
        }
        for field in &layer.card {
            match &field.values {
                FieldValuesOwned::Number { values, .. } => self.values(values, What::Field)?,
                FieldValuesOwned::Text { texts, which } => self.below(which, What::Field, texts.len())?,
                FieldValuesOwned::Unknown(_) => return Err((None, Why::Newer(What::Field))),
            }
        }
        layer.click.as_ref().map_or(Ok(()), |click| self.click(click))
    }

    fn mark(&self, mark: &MarkOwned) -> Found {
        match mark {
            MarkOwned::Line(s) | MarkOwned::Points(s) | MarkOwned::Sticks(s) | MarkOwned::Area(s) => self.series(s),
            MarkOwned::Outline(s) => {
                self.series(s)?;
                self.places(&[&s.y])
            }
            MarkOwned::Bars(bars) => {
                self.edges(&bars.edges)?;
                self.values(&bars.heights, What::Value)?;
                bars.base.as_ref().map_or(Ok(()), |base| self.places(&[base]))
            }
            MarkOwned::Band(band) => {
                self.places(&[&band.x])?;
                self.values(&band.low, What::Value)?;
                self.values(&band.high, What::Value)
            }
            MarkOwned::Cells(cells) => self.grid([&cells.x_edges, &cells.y_edges], &cells.values),
            MarkOwned::Contours(lines) => self.grid([&lines.x_edges, &lines.y_edges], &lines.values),
            MarkOwned::Circles(circles) => {
                self.places(&[&circles.x, &circles.y])?;
                self.each(&circles.radius, What::Radius, |v| is_place(v) && v >= 0.0)
            }
            MarkOwned::Arrows(a) => self.places(&[&a.from_x, &a.from_y, &a.to_x, &a.to_y]),
            MarkOwned::Boxes(b) => self.places(&[&b.from_x, &b.from_y, &b.to_x, &b.to_y]),
            MarkOwned::Names(names) => self.places(&[&names.x, &names.y]),
            // their numbers are in the drawing itself
            MarkOwned::Region(_) | MarkOwned::Rule(_) => Ok(()),
            MarkOwned::Unknown(_) => Err((None, Why::Newer(What::Mark))),
        }
    }

    fn series(&self, series: &SeriesOwned) -> Found {
        self.places(&[&series.x])?;
        self.values(&series.y, What::Value)?;
        for error in [&series.x_error, &series.y_error].into_iter().flatten() {
            let fits = |v: f64| is_place(v) && v >= 0.0;
            match error {
                Error::Each(each) => self.each(each, What::Error, fits)?,
                Error::Between { under, over } => {
                    self.each(under, What::Error, fits)?;
                    self.each(over, What::Error, fits)?;
                }
                Error::Same(_) | Error::Count | Error::Unknown(_) => {}
            }
        }
        Ok(())
    }

    /// Edges that rise. The row of a wrong one is that of the cell or bar before it.
    fn edges(&self, edges: &Data) -> Found {
        self.places(&[edges])?;
        let edges = self.checked.numbers(edges);
        let falls = (1..edges.len()).find(|at| edges.at(*at) <= edges.at(at - 1));
        falls.map_or(Ok(()), |at| Err((Some(at - 1), Why::Order(What::Edge))))
    }

    fn grid(&self, edges: [&Data; 2], values: &Data) -> Found {
        edges.into_iter().try_for_each(|edges| self.edges(edges))?;
        self.values(values, What::Value)
    }

    fn click(&self, click: &ClickOwned) -> Found {
        let kept = &self.checked.kept;
        match click {
            ClickOwned::Show { track, at } => {
                if let Track::Each(tracks) = track {
                    self.below(tracks, What::Track, kept.tracks.len())?;
                }
                at.as_ref().map_or(Ok(()), |at| self.whole(at, What::Tick, |tick| i64::try_from(tick).is_ok()))
            }
            ClickOwned::Select { table, rows } => {
                let of = kept.tables.get(usize::from(*table)).map_or(0, |table| table.rows);
                self.below(rows, What::Row, of as usize)
            }
            ClickOwned::Filter { from, to, .. } => {
                self.values(from, What::Click)?;
                self.values(to, What::Click)?;
                let (from, to) = (self.checked.numbers(from), self.checked.numbers(to));
                let turned = (0..from.len()).find(|row| from.at(*row) > to.at(*row));
                turned.map_or(Ok(()), |row| Err((Some(row), Why::Order(What::Click))))
            }
            ClickOwned::Set { property, values, .. } => {
                let (_, [min, max]) = *kept.properties.get(usize::from(*property)).ok_or((None, Why::NoPlace(What::Property)))?;
                self.each(values, What::Property, |v| min <= v && v <= max)
            }
            ClickOwned::Copy { .. } => Ok(()),
            ClickOwned::Unknown(_) => Err((None, Why::Newer(What::Click))),
        }
    }

    /// Numbers that are a place: none is missing.
    fn places(&self, all: &[&Data]) -> Found {
        all.iter().try_for_each(|data| self.each(data, What::Spot, is_place))
    }

    /// Numbers that may be missing.
    fn values(&self, data: &Data, what: What) -> Found {
        self.each(data, what, |v| v.is_nan() || is_place(v))
    }

    /// Whole numbers that are the place of something among `count`.
    fn below(&self, data: &Data, what: What, count: usize) -> Found {
        let numbers = self.checked.numbers(data);
        let is_there = |row: usize| numbers.whole(row).and_then(|v| usize::try_from(v).ok()).is_some_and(|v| v < count);
        let wrong = (0..numbers.len()).find(|row| !is_there(*row));
        wrong.map_or(Ok(()), |row| Err((Some(row), Why::NoPlace(what))))
    }

    fn whole(&self, data: &Data, what: What, fits: impl Fn(i128) -> bool) -> Found {
        let numbers = self.checked.numbers(data);
        let wrong = (0..numbers.len()).find(|row| !numbers.whole(*row).is_some_and(&fits));
        wrong.map_or(Ok(()), |row| Err((Some(row), Why::Number(what))))
    }

    fn each(&self, data: &Data, what: What, fits: impl Fn(f64) -> bool) -> Found {
        let numbers = self.checked.numbers(data);
        let wrong = numbers.iter().position(|v| !fits(v));
        wrong.map_or(Ok(()), |row| Err((Some(row), Why::Number(what))))
    }
}
