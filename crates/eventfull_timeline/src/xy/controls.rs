//! The XY view's choice of a tube and a grid (TL-355): two menus at its upper left, each choice a picture of itself.

use egui::{Align2, Color32, FontId, Mesh, Painter, Popup, PopupCloseBehavior, Rect, Shape, Stroke, Ui, pos2, vec2};
use eventfull_view::xy::{XyGrid, XyGridLook, XyLook, XyModulation, XyStyle, XyTube, persistence_text};
use ve_theme::menu::{Group, LinkButton, Picture, Row, StopSlider, Tile, Tiles};
use ve_theme::segments::{Segment, SegmentSize, Segments};

use super::FIT_PAD_PX;
use crate::theme::{Mode, Theme};

/// The strengths a grid is offered in, percent, and how the menu writes them.
const STRENGTHS: [(u8, &str); 5] = [(0, "Off"), (25, "25 %"), (50, "50 %"), (75, "75 %"), (100, "Full")];
/// The width of a menu and the tiles in a line of it.
const MENU_PX: f32 = 300.0;
const TILES: usize = 4;
/// A picture in a tile and in the bar, in points.
const TILE_PICTURE_PX: [f32; 2] = [44.0, 20.0];
const BAR_PICTURE_PX: [f32; 2] = [14.0, 14.0];
/// Columns a swatch blends its colours over.
const SWATCH_COLUMNS: u32 = 16;
/// A view narrower than this has the menus in a row of their own under the buttons.
const ONE_ROW_PX: f32 = 280.0;
const ROW_PX: f32 = 24.0;
/// Room for a strength beside its slider.
const STRENGTH_PX: f32 = 36.0;

/// A menu of the strip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Tube,
    Grid,
}

/// Shows the two menus at the upper left of `rect`; the look a person chose. Without a GPU to draw light the tubes are off,
/// saying why.
pub(super) fn show(ui: &Ui, theme: &Theme, rect: Rect, look: XyLook, can_glow: bool) -> Option<XyLook> {
    let size = vec2(BAR_PICTURE_PX[0], BAR_PICTURE_PX[1]);
    let (tube, grid) = (look.tube.known(), look.grid.kind.known());
    let own = [theme.colors.beam, theme.colors.beam_hot];
    let tubes = Segment::picture(
        swatch(size, tube, theme.colors.bg, own),
        "Tube",
        format!("The phosphor the path is drawn on. Now {}: {}", tube.name(), tube.used_in()),
    );
    let no_gpu = "The light of a tube is drawn on the GPU: it needs the app to run on eframe's wgpu renderer";
    let grids = Segment::picture(
        picture_of(size, grid),
        "Grid",
        format!("The grid under the path. Now {}: {}", grid.name(), grid.about()),
    );
    let down = if rect.width() < ONE_ROW_PX { ROW_PX } else { 0.0 };
    let strip = Segments::new(ui.id().with("eventfull-xy-screen"))
        .menus([(Menu::Tube, tubes.off_because((!can_glow).then_some(no_gpu))), (Menu::Grid, grids)])
        .size(SegmentSize::Medium)
        .look(theme.segment_look())
        .show_at(ui, ui.painter(), rect.min + vec2(FIT_PAD_PX, FIT_PAD_PX + down));
    let menu = |menu: Menu| {
        let r = strip.segment(&menu)?;
        Some(Popup::menu(r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(MENU_PX))
    };
    let mut to = look;
    if let Some(m) = menu(Menu::Tube).filter(|_| can_glow) {
        m.show(|ui| tube_menu(ui, theme, &mut to));
    }
    if let Some(m) = menu(Menu::Grid) {
        m.show(|ui| grid_menu(ui, &mut to));
    }
    (to != look).then_some(to)
}

/// Every tube as its own light; a click draws the path on it and lets it glow as long as the tube did.
fn tube_menu(ui: &mut Ui, theme: &Theme, look: &mut XyLook) {
    let size = vec2(TILE_PICTURE_PX[0], TILE_PICTURE_PX[1]);
    Group::new("Tube").show(ui, |ui| {
        let own = [theme.colors.beam, theme.colors.beam_hot];
        let picked = (look.style.known() == XyStyle::Phosphor).then(|| look.tube.known());
        let tiles = XyTube::ALL.into_iter().fold(Tiles::new(TILES), |tiles, tube| {
            let glows = tube.persistence().map(|p| format!(". Glows for {}", persistence_text(Some(p)))).unwrap_or_default();
            let picture = marked(swatch(size, tube, theme.colors.bg, own), Some(tube) == picked);
            tiles.tile(Tile::new(picture, tube.name()).tooltip(format!("{}{glows}", tube.used_in())))
        });
        if let Some(tube) = tiles.show(ui).and_then(|i| XyTube::ALL.get(i)) {
            *look = look.with_tube(*tube);
        }
    });
}

/// Every grid as a small one, its strength, and for a constellation the modulation and its fit.
fn grid_menu(ui: &mut Ui, look: &mut XyLook) {
    let size = vec2(TILE_PICTURE_PX[0], TILE_PICTURE_PX[1]);
    let kind = look.grid.kind.known();
    Group::new("Grid").show(ui, |ui| {
        let tiles = XyGrid::ALL.into_iter().fold(Tiles::new(TILES), |tiles, g| {
            tiles.tile(Tile::new(marked(picture_of(size, g), g == kind), g.name()).tooltip(g.about()))
        });
        if let Some(g) = tiles.show(ui).and_then(|i| XyGrid::ALL.get(i)) {
            *look = look.with_grid(*g);
        }
        strength(ui, &mut look.grid);
    });
    if kind == XyGrid::Constellation {
        modulation(ui, &mut look.grid);
    }
}

/// The grid's strength; off without a grid.
fn strength(ui: &mut Ui, grid: &mut XyGridLook) {
    let none = grid.kind.known() == XyGrid::None;
    Row::new("Strength")
        .disabled_because(none.then_some("There is no grid to draw stronger. Choose one above."))
        .show(ui, |ui| {
            let near = |(_, (s, _)): &(usize, (u8, &str))| s.abs_diff(grid.strength);
            let mut stop = STRENGTHS.into_iter().enumerate().min_by_key(near).map_or(0, |(i, _)| i);
            let slider = StopSlider::new("Grid strength", &mut stop, STRENGTHS.map(|(_, name)| name))
                .value_width(STRENGTH_PX)
                .tooltip("How strong the grid is drawn under the path");
            if ui.add(slider).changed()
                && let Some((s, _)) = STRENGTHS.get(stop)
            {
                grid.strength = *s;
            }
        });
}

/// Whose decision grid, and the button that fits it to the path again after its handle was dragged.
fn modulation(ui: &mut Ui, grid: &mut XyGridLook) {
    Group::new("Modulation").show(ui, |ui| {
        let now = grid.modulation.known();
        let choices = XyModulation::ALL.map(|m| (m, Segment::text(m.name(), format!("The decision grid of {}", m.name()))));
        let picked = Segments::new("eventfull-xy-modulation")
            .choice(&now, choices)
            .size(SegmentSize::Small)
            .show(ui)
            .picked;
        grid.modulation = picked.unwrap_or(now);
        let fits = "The grid is fitted to the path's power already. Drag its handle in the view to scale it by hand.";
        let fit = LinkButton::new("Fit to the path")
            .tooltip("Scale the grid to the path's power, the symbols sent equally often")
            .disabled_because(grid.level.is_none().then_some(fits));
        if ui.add(fit).clicked() {
            grid.level = None;
        }
    });
}

/// `picture` with a line under it while it is the one chosen.
fn marked(picture: Picture, on: bool) -> Picture {
    let size = picture.size();
    Picture::painted(size + vec2(0.0, 3.0), move |painter, rect, ink| {
        let (drawn, under) = rect.split_top_bottom_at_y(rect.top() + size.y);
        let tokens = ve_theme::Tokens::of(painter.ctx(), painter.ctx().theme());
        picture.paint(painter, &tokens, drawn, ink);
        if on {
            painter.hline(under.x_range(), under.center().y + 0.5, Stroke::new(2.0, tokens.colors.primary));
        }
    })
}

/// A stroke of light on `tube`, the beam at its right end: the core there, the afterglow behind it. `own` is the glow and
/// the core of the path's own colour, on the ground `bg`.
fn swatch(size: egui::Vec2, tube: XyTube, bg: Color32, own: [Color32; 2]) -> Picture {
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let light = tube.light().map_or(own, |l| [l.glow, l.hot].map(rgb));
    let head = tube.flash().map_or(light, |l| [l.glow, l.hot].map(rgb));
    let ground = if tube.light().is_some() {
        Theme::of(Mode::Dark).colors.bg
    } else {
        bg
    };
    Picture::painted(size, move |painter, rect, _| {
        painter.rect_filled(rect, 2.0, ground);
        let inner = rect.shrink(1.5);
        let mut mesh = Mesh::default();
        for i in 0..=SWATCH_COLUMNS {
            let k = i as f32 / SWATCH_COLUMNS as f32;
            // the glow grows towards the beam, the flash and the white core take its last part
            let glow = ground.lerp_to_gamma(light[0], 0.25 + 0.75 * k);
            let flash = glow.lerp_to_gamma(head[0], ((k - 0.55) / 0.25).clamp(0.0, 1.0));
            let core = flash.lerp_to_gamma(head[1], ((k - 0.8) / 0.15).clamp(0.0, 1.0));
            let x = egui::lerp(inner.x_range(), k);
            for (y, c) in [(inner.top(), ground), (inner.center().y, core), (inner.bottom(), ground)] {
                mesh.colored_vertex(pos2(x, y), c);
            }
            if i > 0 {
                let at = 3 * (i - 1);
                for row in [at, at + 1] {
                    mesh.add_triangle(row, row + 1, row + 3);
                    mesh.add_triangle(row + 1, row + 3, row + 4);
                }
            }
        }
        painter.add(Shape::mesh(mesh));
    })
}

/// A small `grid`.
fn picture_of(size: egui::Vec2, grid: XyGrid) -> Picture {
    Picture::painted(size, move |painter, rect, ink| paint_picture(painter, rect.shrink(1.0), ink, grid))
}

fn paint_picture(painter: &Painter, rect: Rect, ink: Color32, grid: XyGrid) {
    let painter = painter.with_clip_rect(rect.expand(0.5).intersect(painter.clip_rect()));
    let c = rect.center();
    let faint = Stroke::new(1.0, ink.gamma_multiply(0.6));
    let strong = Stroke::new(1.0, ink);
    let step = (rect.height() / 4.0).max(3.0);
    // the places of lines `step` apart, the middle one among them
    let along = |middle: f32, half: f32| {
        let n = (half / step).floor() as i32;
        (-n..=n).map(move |i| (i == 0, middle + i as f32 * step))
    };
    let columns = || along(c.x, rect.width() / 2.0);
    let rows = || along(c.y, rect.height() / 2.0);
    match grid.known() {
        XyGrid::Lines | XyGrid::Scope => {
            let scope = grid == XyGrid::Scope;
            let stroke = |middle: bool| if middle && scope { strong } else { faint };
            for (middle, x) in columns() {
                painter.vline(painter.round_to_pixel_center(x), rect.y_range(), stroke(middle));
            }
            for (middle, y) in rows() {
                painter.hline(rect.x_range(), painter.round_to_pixel_center(y), stroke(middle));
            }
            if scope {
                painter.rect_stroke(rect, 0.0, strong, egui::StrokeKind::Inside);
            }
        }
        XyGrid::Dots => {
            for (_, x) in columns() {
                painter.extend(rows().map(|(_, y)| Shape::circle_filled(pos2(x, y), 0.8, ink)));
            }
        }
        XyGrid::Polar => {
            painter.hline(rect.x_range(), painter.round_to_pixel_center(c.y), faint);
            painter.vline(painter.round_to_pixel_center(c.x), rect.y_range(), faint);
            for r in [0.5, 1.0] {
                painter.circle_stroke(c, rect.height() / 2.0 * r, strong);
            }
        }
        XyGrid::Constellation => {
            painter.hline(rect.x_range(), painter.round_to_pixel_center(c.y), faint);
            painter.vline(painter.round_to_pixel_center(c.x), rect.y_range(), faint);
            let half = rect.height() / 4.0;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                painter.circle_filled(c + vec2(sx, sy) * half, 1.4, ink);
            }
        }
        XyGrid::None | XyGrid::Unknown(_) => {
            painter.text(c, Align2::CENTER_CENTER, "–", FontId::proportional(rect.height().min(14.0)), ink);
        }
    }
}
