//! A drawing that can be shown.

use std::sync::Arc;

use eventfull_chart_api::{Card, ChartKind, Checked, Deed, Offered, Why};
use eventfull_chart_draw::{DrawError, Drawn, Origin, chart, overlay};
use ve_chart as ve;

use crate::{Ask, Failure};

/// The least size a picture is tried at, in points, its height for each pane: a small tile is no fault of the module.
const TRIED_MIN: [f32; 2] = [400.0, 200.0];

/// A module's drawing as a chart: checked, converted, and laid out once, so that a painter has only to paint it.
#[derive(Debug, Clone)]
pub struct Picture {
    checked: Checked,
    drawn: Drawn,
    under: Option<Arc<ve::Chart>>,
}

impl Picture {
    /// The picture of `checked`, which was drawn for `ask`.
    ///
    /// # Errors
    ///
    /// It is of the wrong kind, or has no layout.
    pub fn new(checked: Checked, ask: &Ask) -> Result<Self, Failure> {
        let under = ask.under().cloned();
        let drawn = match &under {
            Some(under) => overlay(&checked, under)?,
            None => chart(&checked)?,
        };
        let view = &ask.request().view;
        let panes = drawn.chart().panes.len() as f32;
        let size = [view.width.max(TRIED_MIN[0]), view.height.max(TRIED_MIN[1] * panes)];
        drawn.lay_out(&mut ve::Layout::new(), &ve::Canvas::new(size, &ve::Words::default()))?;
        Ok(Self { checked, drawn, under })
    }

    /// The chart to paint, with the way back from a hit to a mark. Lay it out with [Drawn::lay_out] and find marks with
    /// [Drawn::hit].
    pub const fn drawn(&self) -> &Drawn {
        &self.drawn
    }

    /// The drawing itself. For a click ask the [Tile](crate::Tile), which knows the rights.
    pub const fn checked(&self) -> &Checked {
        &self.checked
    }

    /// Whether it is an overlay.
    pub const fn kind(&self) -> ChartKind {
        if self.under.is_some() {
            ChartKind::Overlay
        } else {
            ChartKind::Tile
        }
    }

    /// The app's chart it was drawn over, for an overlay. When the app's chart is another by now, draw that one with
    /// [over](Self::over), or alone.
    pub const fn under(&self) -> Option<&Arc<ve::Chart>> {
        self.under.as_ref()
    }

    /// The layers of an overlay over `chart`, the app's chart of now. It takes as long as a layout of `chart`.
    ///
    /// # Errors
    ///
    /// It is no overlay, or `chart` has other planes, units or scales by now. Then draw `chart` alone.
    pub fn over(&self, chart: &ve::Chart) -> Result<Drawn, DrawError> {
        overlay(&self.checked, chart)
    }

    /// The card at the mark `origin`: the module's lines, and what a click does. `None`: it is no mark of the module.
    pub(crate) fn card(&self, origin: Origin, offered: &Offered<'_>) -> Option<Card<'_>> {
        let Origin::Module { pane, layer, row } = origin else {
            return None;
        };
        Some(self.checked.card(self.checked.layers(pane).get(layer)?, row, offered))
    }

    /// What a click on it does.
    pub(crate) fn deed(&self, origin: Origin, offered: &Offered<'_>) -> Result<Option<Deed>, Why> {
        let Origin::Module { pane, layer, row } = origin else {
            return Ok(None);
        };
        let layer = self.checked.layers(pane).get(layer);
        layer.map_or(Ok(None), |layer| self.checked.deed(layer, row, offered))
    }
}
