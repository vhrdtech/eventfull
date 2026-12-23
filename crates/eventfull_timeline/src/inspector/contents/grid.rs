//! A grid: a heat map for each of its axes, the mean and the most along it, and its cells by value.

use std::fmt;
use std::sync::Arc;

use egui::{Align2, Color32, ColorImage, Context, Mesh, Rect, Shape, Stroke, TextureHandle, TextureId, TextureOptions, Ui, pos2, vec2};
use eventfull_spread::Report;
use eventfull_view::heatmap::ColourMap;
use eventfull_view::inspect::contents::{AxisFigure, GridFigure, HeatPicture};

use super::draw::{self, AXIS_PX, DATA_LINE_PX, GUTTER_PX, Ink, TEXT_GAP_PX};
use crate::inspector::parts;

/// A heat map.
const PICTURE_PX: f32 = 150.0;
/// The bar of the colours under it.
const SCALE_WIDTH_PX: f32 = 160.0;
const SCALE_PX: f32 = 8.0;
/// The room of that bar and its texts, and of the names of the lines along an axis.
const LEGEND_PX: f32 = 22.0;
/// Pieces the bar of the colours is drawn in.
const SCALE_STEPS: u32 = 64;
/// The figure along an axis.
const ALONG_WIDTH_PX: f32 = 560.0;
const ALONG_PX: f32 = 150.0;
/// The mark of a line's name.
const LEGEND_MARK_PX: f32 = 9.0;
/// The cells by value.
const VALUES_WIDTH_PX: f32 = 340.0;
const VALUES_PX: f32 = 150.0;
/// How strong the track's colour is in the bars.
const BARS_STRENGTH: f32 = 0.8;

/// The textures of a grid's heat maps, uploaded where the figures or the colours changed.
#[derive(Default)]
pub(super) struct Pictures {
    /// The report and the colours they show.
    of: Option<(Arc<Report>, ColourMap)>,
    textures: Vec<TextureHandle>,
}

impl fmt::Debug for Pictures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pictures").field("textures", &self.textures.len()).finish_non_exhaustive()
    }
}

impl Pictures {
    /// Whether the textures are those of `report` in the colours of `map`.
    pub(super) fn shows(&self, report: &Arc<Report>, map: ColourMap) -> bool {
        // the one shown is held, so no later report can stand at its address
        self.of.as_ref().is_some_and(|(shown, by)| Arc::ptr_eq(shown, report) && *by == map)
    }

    /// The textures of `axes`, the figures of `report`.
    fn show(&mut self, ctx: &Context, (report, map): (&Arc<Report>, ColourMap), axes: &[AxisFigure]) -> Vec<TextureId> {
        if !self.shows(report, map) {
            self.of = Some((Arc::clone(report), map));
            self.textures.truncate(axes.len());
            for (i, axis) in axes.iter().enumerate() {
                let image = image(&axis.picture, map);
                match self.textures.get_mut(i) {
                    Some(texture) => texture.set(image, TextureOptions::NEAREST),
                    None => {
                        let name = format!("eventfull inspector heat map {i}");
                        self.textures.push(ctx.load_texture(name, image, TextureOptions::NEAREST));
                    }
                }
            }
        }
        self.textures.iter().map(TextureHandle::id).collect()
    }
}

/// `picture` in the colours of `map`; a cell nothing is counted of is clear.
fn image(picture: &HeatPicture, map: ColourMap) -> ColorImage {
    let colour = |t: &f32| map.colour(f64::from(*t)).map_or(Color32::TRANSPARENT, |[r, g, b]| Color32::from_rgb(r, g, b));
    ColorImage::new(picture.size, picture.cells.iter().map(colour).collect())
}

/// Draws the page of `f`, laid out from `report`.
pub(super) fn page(ui: &mut Ui, ink: Ink<'_>, (f, report): (&GridFigure, &Arc<Report>), pictures: &mut Pictures) {
    let theme = ink.theme;
    let map = theme.colors.heat_map;
    let textures = pictures.show(ui.ctx(), (report, map), &f.axes);
    for (i, (axis, texture)) in f.axes.iter().zip(textures).enumerate() {
        let (heading, about) = if i == 0 {
            ("Along time".to_owned(), "mean of the cells under each point")
        } else {
            (format!("Along time, over {}", axis.name), "the same cells")
        };
        parts::heading(ui, theme, &heading, &format!("{} {}, bottom to top; {about}", axis.name, axis.extent));
        heat_map(ui, ink, (f, axis), texture);
        if i == 0 {
            scale(ui, ink, map, (&f.level_texts.0, &f.level_texts.1));
        }
        parts::heading(ui, theme, &format!("Along {}", axis.name), "over the whole track");
        along(ui, ink, axis);
    }
    by_value(ui, ink, f);
}

fn heat_map(ui: &mut Ui, ink: Ink<'_>, (f, axis): (&GridFigure, &AxisFigure), texture: TextureId) {
    let size = vec2(ui.available_width(), PICTURE_PX + AXIS_PX);
    let says = format!("Heat map over {} along time, 0 s to {}", axis.name, f.time.end);
    let Some((painter, r)) = draw::figure(ui, size, &says) else {
        return;
    };
    let plot = r.with_max_y(r.min.y + PICTURE_PX);
    let (from, to) = axis.picture.across;
    let cells = Rect::from_x_y_ranges(draw::x_of(plot, from)..=draw::x_of(plot, to), plot.y_range());
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.with_clip_rect(plot).image(texture, cells, whole, Color32::WHITE);
    draw::time_axis(&painter, ink.theme, (plot.x_range(), plot.max.y), &f.time);
}

/// The colours from the lowest level to the highest.
fn scale(ui: &mut Ui, ink: Ink<'_>, map: ColourMap, (lo, hi): (&str, &str)) {
    let Some((painter, r)) = draw::figure(ui, vec2(ui.available_width(), LEGEND_PX), &format!("Colours from {lo} to {hi}")) else {
        return;
    };
    let words = (ink.theme.tick_font(), ink.theme.colors.ink3);
    let low = painter.text(r.left_center(), Align2::LEFT_CENTER, lo, words.0.clone(), words.1);
    let at = pos2(low.max.x + TEXT_GAP_PX, r.center().y - SCALE_PX / 2.0);
    let bar = Rect::from_min_size(at, vec2(SCALE_WIDTH_PX, SCALE_PX));
    let mut mesh = Mesh::default();
    for i in 0..SCALE_STEPS {
        let share = |i: u32| f64::from(i) / f64::from(SCALE_STEPS);
        let Some([red, green, blue]) = map.colour(share(i) + share(1) / 2.0) else {
            continue;
        };
        let step = Rect::from_x_y_ranges(draw::x_of(bar, share(i))..=draw::x_of(bar, share(i + 1)), bar.y_range());
        mesh.add_colored_rect(step, Color32::from_rgb(red, green, blue));
    }
    painter.add(Shape::mesh(mesh));
    draw::text(&painter, r.with_min_x(bar.max.x + TEXT_GAP_PX), hi, words);
}

fn along(ui: &mut Ui, ink: Ink<'_>, axis: &AxisFigure) {
    let c = &ink.theme.colors;
    let size = vec2(ui.available_width().min(ALONG_WIDTH_PX), ALONG_PX + AXIS_PX + LEGEND_PX);
    let says = format!("Mean and most along {}, {}", axis.name, axis.extent);
    let Some((painter, r)) = draw::figure(ui, size, &says) else {
        return;
    };
    let plot = Rect::from_min_size(r.min, vec2(size.x - GUTTER_PX, ALONG_PX));
    for level in &axis.levels {
        let y = draw::y_of(plot, level.at);
        painter.hline(plot.x_range(), y, ink.hairline(c.grid));
        let at = pos2(plot.max.x + TEXT_GAP_PX, y);
        painter.text(at, Align2::LEFT_CENTER, &level.text, ink.theme.tick_font(), c.ink3);
    }
    let lines = [(&axis.most, c.ink3, "most at any time"), (&axis.mean, ink.colour, "mean over time")];
    let mut legend = Rect::from_min_max(pos2(plot.min.x, r.max.y - LEGEND_PX), r.max);
    for (points, colour, name) in lines {
        let points = points.iter().map(|[x, y]| pos2(draw::x_of(plot, *x), draw::y_of(plot, *y)));
        draw::line(&painter, points, Stroke::new(DATA_LINE_PX, colour));
        let mark = Rect::from_center_size(legend.left_center(), vec2(LEGEND_MARK_PX, LEGEND_MARK_PX));
        let mark = mark.translate(vec2(LEGEND_MARK_PX / 2.0, 0.0));
        painter.rect_filled(mark, 0.0, colour);
        let at = pos2(mark.max.x + TEXT_GAP_PX, mark.center().y);
        let drawn = painter.text(at, Align2::LEFT_CENTER, name, ink.theme.ui_font(), c.ink3);
        legend.min.x = drawn.max.x + 2.0 * TEXT_GAP_PX;
    }
    draw::axis(&painter, ink.theme, (plot.x_range(), plot.max.y), &axis.coords, None);
}

fn by_value(ui: &mut Ui, ink: Ink<'_>, f: &GridFigure) {
    let (Some(bars), Some((lo, hi, width))) = (&f.bars, &f.bar_texts) else {
        parts::heading(ui, ink.theme, "Every cell by value", "");
        draw::caption(ui, ink.theme, "Every cell is one value.".to_owned());
        return;
    };
    let about = width.as_ref().map(|w| format!("{w} a bar")).unwrap_or_default();
    parts::heading(ui, ink.theme, "Every cell by value", &about);
    let size = vec2(ui.available_width().min(VALUES_WIDTH_PX), VALUES_PX + AXIS_PX);
    let Some((painter, r)) = draw::figure(ui, size, &format!("Cells by value, {lo} to {hi}")) else {
        return;
    };
    let plot = r.with_max_y(r.min.y + VALUES_PX);
    let most = bars.most().max(1) as f64;
    let heights = bars.bars.iter().map(|(from, to, n)| (*from, *to, *n as f64 / most));
    draw::bars(&painter, plot, ink.faint(BARS_STRENGTH), heights);
    painter.hline(plot.x_range(), plot.max.y, ink.hairline(ink.theme.colors.ink4));
    draw::under(&painter, ink.theme, plot, (lo, hi));
}
