//! A chart with what each of its layers is of, and the way from a hit back to a module's mark.

use ve_chart as ve;

use crate::DrawError;

/// A chart that has marks of a module.
///
/// Its layers are not in the order a module sent them: [Self::hit] says whose mark it found.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    chart: ve::Chart,
    /// Where each layer of each pane is from. A hit on them has no row.
    layers: Vec<Vec<Origin>>,
    /// The app's own chart under an overlay.
    app: Option<ve::Chart>,
}

/// The farthest a place may lie from the picture, in points. ve_chart cuts lines off at a tenth of that.
const PLACE_MAX: f32 = 1e6;

/// Whose mark it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A mark of the app's own chart.
    App {
        /// The pane.
        pane: usize,
        /// The layer of that pane in the app's chart, before the overlay.
        layer: usize,
        /// The row, where the mark has rows.
        row: Option<usize>,
    },
    /// A mark of the module, as [Checked](eventfull_chart_api::Checked) counts: `layers(pane)[layer]` and `row`.
    Module {
        /// The pane; of an overlay, its entry.
        pane: usize,
        /// The layer.
        layer: usize,
        /// The row.
        row: usize,
    },
}

impl Drawn {
    pub(crate) const fn new(chart: ve::Chart, layers: Vec<Vec<Origin>>) -> Self {
        Self { chart, layers, app: None }
    }

    pub(crate) const fn over(chart: ve::Chart, layers: Vec<Vec<Origin>>, app: ve::Chart) -> Self {
        Self { chart, layers, app: Some(app) }
    }

    /// The chart.
    pub const fn chart(&self) -> &ve::Chart {
        &self.chart
    }

    /// The mark at `px`, or the nearest within `reach` points of it, and whose it is.
    ///
    /// Under an overlay a line or a point of the app in reach wins over every mark of the module, however near that is.
    /// `scene` is that of [Self::lay_out].
    pub fn hit(&self, scene: &ve::Scene, px: [f32; 2], reach: f32) -> Option<(ve::Hit, Origin)> {
        let hit = self.of_app(scene, px, reach).or_else(|| ve::hit(&self.chart, scene, px, reach))?;
        let origin = self.origin(&hit)?;
        has_room(hit.at).then_some((hit, origin))
    }

    /// The app's own line or point there, with its layer as it is in this chart.
    fn of_app(&self, scene: &ve::Scene, px: [f32; 2], reach: f32) -> Option<ve::Hit> {
        let app = self.app.as_ref()?;
        let hit = ve::hit(app, scene, px, reach)?;
        if crate::is_filled(app.panes.get(hit.pane)?.layers.get(hit.layer)?) {
            return None;
        }
        let is_it = |of: &Origin| matches!(of, Origin::App { layer, .. } if *layer == hit.layer);
        let layer = self.layers.get(hit.pane)?.iter().position(is_it)?;
        Some(ve::Hit { layer, ..hit })
    }

    /// Whose mark `hit` found. `None`: it is of another chart.
    fn origin(&self, hit: &ve::Hit) -> Option<Origin> {
        let mark = &self.chart.panes.get(hit.pane)?.layers.get(hit.layer)?.mark;
        Some(match *self.layers.get(hit.pane)?.get(hit.layer)? {
            Origin::App { pane, layer, .. } => Origin::App { pane, layer, row: hit.row },
            Origin::Module { pane, layer, .. } => {
                // these are one row for a module: the row of a hit is a line of equal value, or none
                let is_one = matches!(mark, ve::Mark::Contours(_) | ve::Mark::Rule(_) | ve::Mark::Region { .. });
                let row = if is_one { 0 } else { hit.row? };
                Origin::Module { pane, layer, row }
            }
        })
    }

    /// Lays the chart out, and gives the scene only when each of its shapes has a place.
    ///
    /// # Errors
    ///
    /// There is no room, an axis has no place for the values, or a value lies so far outside that its place is no
    /// place on a screen. Such a scene must not reach a painter.
    pub fn lay_out<'l>(&self, layout: &'l mut ve::Layout, canvas: &ve::Canvas<'_>) -> Result<&'l ve::Scene, DrawError> {
        layout.update(&self.chart, canvas).map_err(DrawError::Layout)?;
        let scene = layout.scene();
        let is_place = scene.shapes().iter().all(|shape| has_place(scene, &shape.form));
        if is_place { Ok(scene) } else { Err(DrawError::Far) }
    }
}

/// Whether `at` is a place that a painter can count with.
fn has_room(at: [f32; 2]) -> bool {
    at.iter().all(|v| v.abs() <= PLACE_MAX)
}

fn has_place(scene: &ve::Scene, form: &ve::Form) -> bool {
    match form {
        ve::Form::Line { points, .. }
        | ve::Form::Segments { points, .. }
        | ve::Form::Strip { points, .. }
        | ve::Form::Fill { points, .. }
        | ve::Form::Rects { points, .. }
        | ve::Form::Symbols { points, .. } => scene.points(*points).iter().copied().all(has_room),
        ve::Form::Hatch { rect, .. } | ve::Form::Raster { rect, .. } => has_room(rect.min) && has_room(rect.max),
        ve::Form::Text(text) => has_room(text.at),
    }
}
