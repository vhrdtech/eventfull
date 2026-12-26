//! The structure of a drawing: what it names is there, what belongs together is as long, and nothing is over its limit.
//!
//! It reads the bytes as they are and takes no memory, so that a hostile drawing costs no more than its own length.

use eventfull_table_api::{ColumnAt, Stored, is_text};
use shrink_wrap::prelude::*;

use crate::limits::{
    CIRCLES_MAX, COLUMN_BYTES_MAX, COLUMNS_MAX, DRAWING_BYTES_MAX, LAYERS_MAX, LEVEL_CELLS_MAX, MARKS_MAX, NOTE_MAX, NOTES_MAX, PANES_MAX,
    SHARE_MAX, TEXT_MAX, TEXTS_MAX, UNIT_MAX, VALUE_MAX, VALUE_MIN, VALUES_MAX,
};
use crate::refused::{at_most, require};
use crate::{
    AngleUnit, Axis, AxisAt, AxisOf, Chart, ColumnInfo, Data, Drawing, Drawn, Flow, Layer, Mark, Offered, On, Overlay, Place, Plane, Polar,
    Refused, Shown, Triangle, What, Why, Xy, Zero,
};

/// The largest whole number up to which a float has every one.
const WHOLE_MAX: f64 = 9_007_199_254_740_992.0;

impl<'i> Drawing<'i> {
    /// The drawing in `bytes`, when its structure is that of a drawing within the limits, and all it names is in `offered`.
    ///
    /// The numbers of its columns are not there yet: a [Filler](crate::Filler) takes them.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong, with its place.
    pub fn read(bytes: &'i [u8], offered: &Offered<'_>) -> Result<Self, Refused> {
        let whole = |why| Refused { at: Place::Drawing, why };
        at_most(What::DrawingByte, bytes.len() as u64, DRAWING_BYTES_MAX as u64).map_err(whole)?;
        let drawing = Self::from_ww_bytes(bytes).map_err(|cause| whole(Why::Bytes(cause)))?;
        let mut counts = Counts::new(offered);
        counts.columns(&drawing.columns)?;
        match &drawing.drawn {
            Drawn::Chart(chart) => counts.chart(chart)?,
            Drawn::Overlay(overlay) => counts.overlay(overlay)?,
            Drawn::Unknown(_) => return Err(whole(Why::Newer(What::Pane))),
        }
        Ok(drawing)
    }
}

/// What a drawing holds so far, and what it may point at.
pub(super) struct Counts<'o, 'a> {
    pub(super) offered: &'o Offered<'a>,
    /// The columns, in memory on the stack: every mark looks for its own.
    infos: [ColumnInfo; COLUMNS_MAX],
    columns: usize,
    layers: usize,
    texts: usize,
    values: u64,
    pub(super) marks: u64,
    pub(super) circles: u64,
    pub(super) gaps: usize,
    pub(super) folds: usize,
    pub(super) level_cells: u64,
    pub(super) grids: u64,
}

/// What a layer lies on.
#[derive(Clone, Copy)]
pub(super) struct Floor {
    pub(super) plane: PlaneKind,
    pub(super) has_right: bool,
    /// Whether the app has a scale of colours there already.
    has_colours: bool,
    /// Whether it is a pane of the app.
    pub(super) is_overlay: bool,
}

/// What kind of plane a pane has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlaneKind {
    Xy,
    Smith,
    Polar,
    Triangle,
}

impl<'o, 'a> Counts<'o, 'a> {
    fn new(offered: &'o Offered<'a>) -> Self {
        let none = ColumnInfo { stored: Stored::U8, rows: 0 };
        Self {
            offered,
            infos: [none; COLUMNS_MAX],
            columns: 0,
            layers: 0,
            texts: 0,
            values: 0,
            marks: 0,
            circles: 0,
            gaps: 0,
            folds: 0,
            level_cells: 0,
            grids: 0,
        }
    }

    fn columns(&mut self, columns: &RefVec<'_, ColumnInfo>) -> Result<(), Refused> {
        let whole = |why| Refused { at: Place::Drawing, why };
        at_most(What::Column, columns.len() as u64, COLUMNS_MAX as u64).map_err(whole)?;
        let mut bytes = 0u64;
        for (column, (info, to)) in columns.iter().zip(&mut self.infos).enumerate() {
            let at = |why| Refused { at: Place::Column(column), why };
            let info = info.map_err(|cause| at(Why::Bytes(cause)))?;
            let size = size_of(info.stored).ok_or(at(Why::Newer(What::Column)))?;
            bytes = bytes.saturating_add(u64::from(info.rows) * size);
            at_most(What::ColumnByte, bytes, COLUMN_BYTES_MAX).map_err(at)?;
            *to = info;
        }
        self.columns = columns.len();
        Ok(())
    }

    fn chart(&mut self, chart: &Chart<'_>) -> Result<(), Refused> {
        let whole = |why| Refused { at: Place::Drawing, why };
        self.panes(chart.panes.len()).map_err(whole)?;
        require(!matches!(chart.flow, Flow::Unknown(_)), Why::Newer(What::Pane)).map_err(whole)?;
        at_most(What::Note, chart.notes.len() as u64, NOTES_MAX as u64).map_err(whole)?;
        for (note, text) in chart.notes.iter().enumerate() {
            let at = |why| Refused { at: Place::Note(note), why };
            let text = text.map_err(|cause| at(Why::Bytes(cause)))?;
            require(is_text(text, NOTE_MAX), Why::Text(What::Note)).map_err(at)?;
        }
        let mut is_after_xy = false;
        for (pane, info) in chart.panes.iter().enumerate() {
            let at = |why| Refused { at: Place::Pane(pane), why };
            let info = info.map_err(|cause| at(Why::Bytes(cause)))?;
            let share = info.share;
            require((1.0 / SHARE_MAX..=SHARE_MAX).contains(&share), Why::Number(What::Share)).map_err(at)?;
            let floor = self.plane(pane, &info.plane, is_after_xy)?;
            is_after_xy = floor.plane == PlaneKind::Xy;
            self.layers(pane, &info.layers, floor)?;
        }
        Ok(())
    }

    fn overlay(&mut self, overlay: &Overlay<'_>) -> Result<(), Refused> {
        self.panes(overlay.over.len()).map_err(|why| Refused { at: Place::Drawing, why })?;
        let mut seen = 0u32;
        for (pane, over) in overlay.over.iter().enumerate() {
            let at = |why| Refused { at: Place::Pane(pane), why };
            let over = over.map_err(|cause| at(Why::Bytes(cause)))?;
            let ground = self.offered.grounds.get(usize::from(over.pane)).ok_or(at(Why::NoPlace(What::Pane)))?;
            // there are at most as many panes as bits
            let bit = 1u32.checked_shl(over.pane.into()).ok_or(at(Why::NoPlace(What::Pane)))?;
            require(seen & bit == 0, Why::Order(What::Pane)).map_err(at)?;
            seen |= bit;
            require(fits(&over.on, &ground.on), Why::Unfit(What::Unit)).map_err(at)?;
            let (plane, has_right) = match &over.on {
                On::Xy { right, .. } => (PlaneKind::Xy, right.is_some()),
                On::Smith { .. } => (PlaneKind::Smith, false),
                On::Polar { .. } => (PlaneKind::Polar, false),
                On::Triangle { .. } => (PlaneKind::Triangle, false),
                On::Unknown(_) => return Err(at(Why::Newer(What::Plane))),
            };
            let floor = Floor {
                plane,
                has_right,
                has_colours: ground.has_colours,
                is_overlay: true,
            };
            self.layers(pane, &over.layers, floor)?;
        }
        Ok(())
    }

    #[expect(clippy::unused_self, reason = "it reads as the other counts")]
    fn panes(&self, panes: usize) -> Result<(), Why> {
        require(panes > 0, Why::TooFew(What::Pane))?;
        at_most(What::Pane, panes as u64, PANES_MAX as u64)
    }

    fn plane(&mut self, pane: usize, plane: &Plane<'_>, is_after_xy: bool) -> Result<Floor, Refused> {
        let at = |why| Refused { at: Place::Pane(pane), why };
        let mut has_right = false;
        let plane = match plane {
            Plane::Xy(Xy { x, y, right, square: _ }) => {
                for (of, axis) in [(x, AxisAt::X), (y, AxisAt::Y)] {
                    match of {
                        AxisOf::Own(own) => self.own_axis(pane, axis, own)?,
                        AxisOf::Before => require(is_after_xy, Why::NoPlace(What::Axis)).map_err(at)?,
                        AxisOf::Unknown(_) => return Err(at(Why::Newer(What::Axis))),
                    }
                }
                if let Some(right) = right {
                    self.own_axis(pane, AxisAt::Right, right)?;
                    has_right = true;
                }
                PlaneKind::Xy
            }
            Plane::Smith(smith) => {
                let fits = smith.reference.is_none_or(|ohms| ohms > 0.0 && is_place(ohms));
                require(fits, Why::Number(What::Plane)).map_err(at)?;
                PlaneKind::Smith
            }
            Plane::Polar(Polar { angle, zero, radius }) => {
                let newer = matches!(angle, AngleUnit::Unknown(_)) || matches!(zero, Zero::Unknown(_));
                require(!newer, Why::Newer(What::Plane)).map_err(at)?;
                self.own_axis(pane, AxisAt::Y, radius)?;
                PlaneKind::Polar
            }
            Plane::Triangle(Triangle { right, top, left, whole }) => {
                for corner in [right, top, left] {
                    self.text(corner).map_err(at)?;
                }
                require([1.0, 100.0].contains(whole), Why::Number(What::Plane)).map_err(at)?;
                PlaneKind::Triangle
            }
            Plane::Unknown(_) => return Err(at(Why::Newer(What::Plane))),
        };
        Ok(Floor { plane, has_right, has_colours: false, is_overlay: false })
    }

    fn own_axis(&mut self, pane: usize, axis: AxisAt, own: &Axis<'_>) -> Result<(), Refused> {
        self.axis(own).map_err(|why| Refused { at: Place::Axis { pane, axis }, why })
    }

    fn layers<'i>(&mut self, pane: usize, layers: &RefVec<'i, Layer<'i>>, floor: Floor) -> Result<(), Refused> {
        self.layers = self.layers.saturating_add(layers.len());
        at_most(What::Layer, self.layers as u64, LAYERS_MAX as u64).map_err(|why| Refused { at: Place::Pane(pane), why })?;
        // a pane shows one scale of colours, so all its layers must mean the same
        let mut colours: Option<Axis<'i>> = None;
        for (layer, info) in layers.iter().enumerate() {
            let at = |why| Refused { at: Place::Layer { pane, layer }, why };
            let info = info.map_err(|cause| at(Why::Bytes(cause)))?;
            let heat = match (&info.mark, &info.shades) {
                (Mark::Cells(cells), _) => Some(&cells.heat),
                (_, shades) => shades.as_ref().map(|shades| &shades.heat),
            };
            if let Some(heat) = heat {
                let same = |before: &Axis<'_>| before == heat && matches!(heat.range, Shown::Fixed(_));
                require(!floor.has_colours && colours.as_ref().is_none_or(same), Why::Unfit(What::Shade)).map_err(at)?;
                colours = Some(heat.clone());
            }
            self.layer(&info, floor).map_err(at)?;
        }
        Ok(())
    }

    /// Counts a text that must not be blank.
    pub(super) fn text(&mut self, text: &str) -> Result<(), Why> {
        self.texts += 1;
        at_most(What::Text, self.texts as u64, TEXTS_MAX as u64)?;
        require(is_text(text, TEXT_MAX), Why::Text(What::Text))
    }

    /// Counts a text, unless it is empty.
    pub(super) fn text_or_none(&mut self, text: &str) -> Result<(), Why> {
        if text.is_empty() { Ok(()) } else { self.text(text) }
    }

    /// Counts numbers that the app writes as texts.
    pub(super) fn written(&mut self, count: u32) -> Result<(), Why> {
        self.texts = self.texts.saturating_add(count as usize);
        at_most(What::Text, self.texts as u64, TEXTS_MAX as u64)
    }

    /// Checks that the marks which take time are within their limits together: one kind may take all of the time, or each
    /// a part of it.
    pub(super) fn together(&self) -> Result<(), Why> {
        let parts = [
            // a circle is counted as a circle here, not twice
            (self.marks.saturating_sub(self.circles), MARKS_MAX),
            (self.circles, CIRCLES_MAX),
            (self.level_cells, LEVEL_CELLS_MAX),
        ];
        let percent = parts.iter().map(|(has, max)| has * 100 / max).sum();
        at_most(What::Together, percent, 100)
    }

    /// Counts a list of texts.
    pub(super) fn texts(&mut self, texts: &RefVec<'_, &str>) -> Result<(), Why> {
        texts.iter().try_for_each(|text| self.text(text.map_err(Why::Bytes)?))
    }

    /// How many rows `data` has, counted as one more use of them. A refusal names `what`.
    pub(super) fn data(&mut self, data: Data, what: What) -> Result<u32, Why> {
        let rows = match data {
            Data::Even { start, step, rows } => {
                let end = start + step * f64::from(rows);
                let fits = is_place(start) && is_place(step) && end.abs() <= VALUE_MAX;
                require(fits, Why::Number(what))?;
                rows
            }
            Data::Sent(column) => self.sent(column).ok_or(Why::NoPlace(What::Column))?.rows,
            Data::Offered(at) => self.offered_column(at).ok_or(Why::NoPlace(What::Table))?.rows,
            Data::Unknown(_) => return Err(Why::Newer(what)),
        };
        self.values = self.values.saturating_add(u64::from(rows));
        at_most(What::Value, self.values, VALUES_MAX)?;
        Ok(rows)
    }

    /// As [Self::data], for `want` rows.
    pub(super) fn rows(&mut self, data: Data, what: What, want: u32) -> Result<(), Why> {
        let has = self.data(data, what)?;
        require(has == want, Why::Unequal { what, has: has.into(), want: want.into() })
    }

    /// As [Self::rows], for whole numbers.
    pub(super) fn whole(&mut self, data: Data, what: What, want: u32) -> Result<(), Why> {
        self.rows(data, what, want)?;
        let is_whole = |info: Option<ColumnInfo>| info.is_some_and(|info| !matches!(info.stored, Stored::F32 | Stored::F64));
        match data {
            Data::Even { start, step, rows } => {
                let exact = |v: f64| v.abs() <= WHOLE_MAX && v % 1.0 == 0.0;
                require([start, step, start + step * f64::from(rows)].into_iter().all(exact), Why::Number(what))
            }
            Data::Sent(column) => require(is_whole(self.sent(column)), Why::Unfit(what)),
            Data::Offered(at) => require(is_whole(self.offered_column(at)), Why::Unfit(what)),
            Data::Unknown(_) => Err(Why::Newer(what)),
        }
    }

    fn sent(&self, column: u16) -> Option<ColumnInfo> {
        self.infos.get(..self.columns)?.get(usize::from(column)).copied()
    }

    fn offered_column(&self, at: ColumnAt) -> Option<ColumnInfo> {
        let table = self.offered.tables.get(usize::from(at.table))?;
        let stored = (*table.columns.get(usize::from(at.column))?)?;
        Some(ColumnInfo { stored, rows: table.rows })
    }
}

/// Whether a layer that means `over` may lie on `ground`.
fn fits(over: &On<'_>, ground: &On<'_>) -> bool {
    match (over, ground) {
        (On::Xy { x, y, right }, On::Xy { x: of_x, y: of_y, right: of_right }) => {
            x == of_x && y == of_y && (right.is_none() || right == of_right)
        }
        _ => over == ground,
    }
}

/// Whether `unit` is none or can be shown.
pub(super) fn unit(unit: &str) -> Result<(), Why> {
    require(unit.is_empty() || is_text(unit, UNIT_MAX), Why::Text(What::Unit))
}

/// Whether `v` is 0, or finite and neither too far from 0 nor too close to it.
pub(crate) fn is_place(v: f64) -> bool {
    v == 0.0 || (VALUE_MIN..=VALUE_MAX).contains(&v.abs())
}

/// The bytes of one number.
pub(super) const fn size_of(stored: Stored) -> Option<u64> {
    Some(match stored {
        Stored::I8 | Stored::U8 => 1,
        Stored::I16 | Stored::U16 => 2,
        Stored::I32 | Stored::U32 | Stored::F32 => 4,
        Stored::I64 | Stored::U64 | Stored::F64 => 8,
        Stored::Unknown(_) => return None,
    })
}
