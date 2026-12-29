//! The XY view's controls, one row at its upper right: the tube, the screen with its glass (TL-361) and the grid (TL-355),
//! each choice a picture of itself, the Phosphor switch with its persistence (TL-329), the Selection switch, and Fit.

use egui::{Align2, Color32, FontId, Mesh, Painter, Popup, PopupCloseBehavior, Rect, Shape, Stroke, Ui, pos2, vec2};
use eventfull_view::xy::{PERSISTENCE_CHOICES, XyGrid, XyGridLook, XyLook, XyModulation, XyScreen, XyStyle, XyTube, persistence_text};
use ve_theme::menu::{Group, LinkButton, Picture, Row, StopSlider, Tile, Tiles};
use ve_theme::segments::{Segment, SegmentLook, SegmentSize, Segments, SegmentsResponse, picture};

use super::{PAD_PX, screen};
use crate::theme::{Mode, Theme};

/// The strengths a grid is offered in, percent, and how the menu writes them.
const STRENGTHS: [(u8, &str); 5] = [(0, "Off"), (25, "25 %"), (50, "50 %"), (75, "75 %"), (100, "Full")];
/// The strengths of the glass, percent, and how the menu writes them.
const GLASS: [(u8, &str); 5] = [(0, "Off"), (25, "25 %"), (50, "50 %"), (75, "75 %"), (100, "100 %")];
/// Why light and glass are off without a GPU.
const NO_GPU: &str = "Phosphor is drawn on the GPU: it needs the app to run on eframe's wgpu renderer";
const NO_GPU_GLASS: &str = "Glass is drawn on the GPU: it needs the app to run on eframe's wgpu renderer";
/// The width of a menu and the tiles in a line of it.
const MENU_PX: f32 = 300.0;
const TILES: usize = 4;
/// A picture in a tile and in the bar, in points.
const TILE_PICTURE_PX: [f32; 2] = [44.0, 20.0];
const BAR_PICTURE_PX: [f32; 2] = [14.0, 14.0];
/// Columns a swatch blends its colours over.
const SWATCH_COLUMNS: u32 = 16;
/// The corners of a small screen.
const SCREEN_CORNER_PX: f32 = 3.0;
/// How far the lines between the controls keep from the row's top and bottom.
const LINE_INSET_PX: f32 = 3.0;
/// Room for a strength beside its slider.
const STRENGTH_PX: f32 = 36.0;

/// The view's controls, in their order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    /// The phosphor the path is drawn on.
    Tube,
    /// The ground the path is drawn on, and its glass.
    Screen,
    /// The grid under the path.
    Grid,
    /// The path as light, or as lines.
    Phosphor,
    /// How long that light stays.
    Persistence,
    /// The selected stretch outlined on the path.
    Selection,
    /// The paths fitted in the view.
    Fit,
}

/// The height of the row, a medium row of segments.
const ROW_PX: f32 = 20.0;
/// The height of the row with its distance from the view's edge.
pub(super) const ROOM_PX: f32 = ROW_PX + PAD_PX;

/// How much the row gives up for a narrow view.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Words.
    Whole,
    /// Pictures in place of the words that have one.
    Short,
    /// The pictures closer together too.
    Tight,
}

/// What the controls stand at.
#[derive(Clone, Copy)]
pub(super) struct Now {
    pub(super) look: XyLook,
    /// There is a GPU to draw light.
    pub(super) can_glow: bool,
    /// There is a path to fit.
    pub(super) has_path: bool,
}

/// Shows the controls at the upper right of `rect`, one row in one neutral look: the look after a person's choice, and
/// whether the paths are to be fitted. Each says why it is off.
pub(super) fn show(ui: &Ui, theme: &Theme, rect: Rect, now: Now) -> (XyLook, bool) {
    let painter = ui.painter_at(rect);
    let room = rect.width() - 2.0 * PAD_PX;
    let measured = |form| {
        let row = row(ui, theme, now, form);
        let row = if form == Form::Whole { row } else { row.room(room) };
        let width = row.measure(&painter).x;
        (row, width)
    };
    let mut fitted = measured(Form::Whole);
    for form in [Form::Short, Form::Tight] {
        if fitted.1 > room {
            fitted = measured(form);
        }
    }
    let (row, width) = fitted;
    let out = row.show_at(ui, &painter, pos2(rect.right() - PAD_PX - width, rect.top() + PAD_PX));
    part(&painter, theme, &out);
    let mut look = now.look;
    menus(theme, &out, now, &mut look);
    if out.picked == Some(Control::Phosphor) {
        look.style = if glows(look) { XyStyle::Lines } else { XyStyle::Phosphor };
    }
    if out.picked == Some(Control::Selection) {
        look.selection = !look.selection;
    }
    (look, out.picked == Some(Control::Fit))
}

/// Whether the look draws the path as light.
fn glows(look: XyLook) -> bool {
    look.style.known() == XyStyle::Phosphor
}

/// The timeline's segments without an outline and without red: they lie on the picture, where red is the cursor.
fn neutral(theme: &Theme) -> SegmentLook {
    let c = &theme.colors;
    // on the light theme what is raised has the view's own white
    let well = match theme.mode {
        Mode::Dark => c.raised,
        Mode::Light => c.surface,
    };
    SegmentLook { well, edge: well, accent: c.ink2, ..theme.segment_look() }
}

/// The row in `form`.
fn row(ui: &Ui, theme: &Theme, Now { look, can_glow, has_path }: Now, form: Form) -> Segments<Control> {
    let size = vec2(BAR_PICTURE_PX[0], BAR_PICTURE_PX[1]);
    let (tube, grid) = (look.tube.known(), look.grid.kind.known());
    let own = [theme.colors.beam, theme.colors.beam_hot];
    let no_gpu = (!can_glow).then_some(NO_GPU);
    let no_light = no_gpu.or((!glows(look)).then_some("Switch Phosphor on to set how long it glows"));
    let no_path = (!has_path).then_some("No path to fit: the view shows no samples");
    let word = |name: &str, lines: picture::Picture, tip: &str| {
        if form == Form::Whole {
            Segment::text(name, tip)
        } else {
            Segment::picture(lines, name, tip)
        }
    };
    let tubes = Segment::picture(
        swatch(size, tube, theme.colors.bg, own),
        "Tube",
        format!("The phosphor the path is drawn on. Now {}: {}", tube.name(), tube.used_in()),
    );
    let ground = look.screen.known();
    let screens = Segment::picture(
        screen_picture(size, look, theme, can_glow),
        "Screen",
        format!("The ground the path is drawn on, and its glass. Now {}: {}", ground.name(), ground.used_in()),
    );
    let grids = Segment::picture(
        bar_picture_of(size, grid),
        "Grid",
        format!("The grid under the path. Now {}: {}", grid.name(), grid.about()),
    );
    let phosphor = word(
        "Phosphor",
        picture::WAVE,
        "Draw the path as a CRT does: bright where it is slow or crosses itself, faint where it is fast",
    );
    let glow = Segment::text(
        persistence_text(look.persistence),
        "How long the phosphor glows: the time in which its light falls to a tenth",
    );
    // the widest choice has its room, so the row holds still
    let glow = PERSISTENCE_CHOICES.into_iter().fold(glow, |s, p| s.holding(persistence_text(p)));
    let selection = word(
        "Selection",
        picture::RANGE,
        "Outline the stretch selected on the timeline. Off, the selection stays, and so do the cursor's dot and the skim's ring",
    );
    let fit = word("Fit", picture::RECT, "Fit the paths in the view (double-click off the path)");
    Segments::new(ui.scope_id().with("eventfull-xy-controls"))
        .menus([
            (Control::Tube, tubes.off_because(no_gpu)),
            (Control::Screen, screens),
            (Control::Grid, grids),
        ])
        .toggles([(Control::Phosphor, phosphor.off_because(no_gpu), glows(look))])
        .menus([(Control::Persistence, glow.off_because(no_light))])
        .toggles([(Control::Selection, selection, look.selection)])
        .actions([(Control::Fit, fit.off_because(no_path))])
        .size(if form == Form::Tight {
            SegmentSize::Small
        } else {
            SegmentSize::Medium
        })
        .height(ROW_PX)
        .look(neutral(theme))
}

/// Parts the row's sections by the short line that parts the segments of one.
fn part(painter: &Painter, theme: &Theme, out: &SegmentsResponse<Control>) {
    for first in [Control::Phosphor, Control::Persistence, Control::Selection, Control::Fit] {
        if let Some(r) = out.segment(&first) {
            let x = painter.round_to_pixel_center(r.rect.left() - 0.5);
            painter.vline(x, r.rect.shrink(LINE_INSET_PX).y_range(), Stroke::new(1.0, theme.colors.line));
        }
    }
}

/// The menus of the row that are open.
fn menus(theme: &Theme, out: &SegmentsResponse<Control>, now: Now, look: &mut XyLook) {
    let pictures = |c: Control| {
        let menu = Popup::menu(out.segment(&c)?);
        Some(menu.close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(MENU_PX))
    };
    if let Some(m) = pictures(Control::Tube).filter(|_| now.can_glow) {
        m.show(|ui| tube_menu(ui, theme, look));
    }
    if let Some(m) = pictures(Control::Screen) {
        m.show(|ui| screen_menu(ui, theme, now.can_glow, look));
    }
    if let Some(m) = pictures(Control::Grid) {
        m.show(|ui| grid_menu(ui, look));
    }
    if let Some(r) = out.segment(&Control::Persistence) {
        Popup::menu(r).show(|ui| persistence_menu(ui, theme, look));
    }
}

/// How long the light may stay.
fn persistence_menu(ui: &mut Ui, theme: &Theme, look: &mut XyLook) {
    crate::theme::compact(ui);
    for p in PERSISTENCE_CHOICES {
        let text = egui::RichText::new(persistence_text(p)).font(theme.ui_font());
        if ui.selectable_label(p == look.persistence, text).clicked() {
            look.persistence = p;
        }
    }
}

/// Every tube as its own light; a click draws the path on it and lets it glow as long as the tube did.
fn tube_menu(ui: &mut Ui, theme: &Theme, look: &mut XyLook) {
    crate::theme::compact(ui);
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

/// Every screen with the path's light on it, and the strength of its glass.
fn screen_menu(ui: &mut Ui, theme: &Theme, can_glow: bool, look: &mut XyLook) {
    crate::theme::compact(ui);
    let size = vec2(TILE_PICTURE_PX[0], TILE_PICTURE_PX[1]);
    Group::new("Screen").show(ui, |ui| {
        let picked = look.screen.known();
        let tiles = XyScreen::ALL.into_iter().fold(Tiles::new(TILES), |tiles, screen| {
            let picture = screen_picture(size, XyLook { screen, ..*look }, theme, can_glow);
            tiles.tile(Tile::new(marked(picture, screen == picked), screen.name()).tooltip(screen.used_in()))
        });
        if let Some(screen) = tiles.show(ui).and_then(|i| XyScreen::ALL.get(i)) {
            look.screen = *screen;
        }
        glass(ui, can_glow, &mut look.glass);
    });
}

/// How much the screen looks like glass.
fn glass(ui: &mut Ui, can_glow: bool, glass: &mut u8) {
    Row::new("Glass").disabled_because((!can_glow).then_some(NO_GPU_GLASS)).show(ui, |ui| {
        let mut stop = nearest(&GLASS, *glass);
        let slider = StopSlider::new("Glass strength", &mut stop, GLASS.map(|(_, name)| name))
            .value_width(STRENGTH_PX)
            .tooltip("A tube's glass: rounded corners, darker towards them, the beam's light spread faintly around bright parts");
        if ui.add(slider).changed()
            && let Some((s, _)) = GLASS.get(stop)
        {
            *glass = *s;
        }
    });
}

/// The stop of `stops` nearest to `value` percent.
fn nearest(stops: &[(u8, &str)], value: u8) -> usize {
    let near = |(_, (s, _)): &(usize, &(u8, &str))| s.abs_diff(value);
    stops.iter().enumerate().min_by_key(near).map_or(0, |(i, _)| i)
}

/// Every grid as a small one, its strength, and for a constellation the modulation and its fit.
fn grid_menu(ui: &mut Ui, look: &mut XyLook) {
    crate::theme::compact(ui);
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
            let mut stop = nearest(&STRENGTHS, grid.strength);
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
            painter.hline(under.x_range(), under.center().y + 0.5, Stroke::new(2.0, ink));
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

/// The screen of `look` with one wave of its path on it.
fn screen_picture(size: egui::Vec2, look: XyLook, theme: &Theme, can_glow: bool) -> Picture {
    let c = screen::theme_of(&look, theme, can_glow).colors;
    let path = if can_glow && glows(look) { c.beam } else { c.ink2 };
    let edge = theme.colors.ink4;
    Picture::painted(size, move |painter, rect, _| {
        painter.rect(rect, SCREEN_CORNER_PX, c.bg, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        let inner = rect.shrink2(vec2(rect.width() * 0.15, rect.height() * 0.28));
        let wave = (0..=SWATCH_COLUMNS).map(|i| {
            let k = i as f32 / SWATCH_COLUMNS as f32;
            pos2(
                egui::lerp(inner.x_range(), k),
                inner.center().y - (k * core::f32::consts::TAU).sin() * inner.height() / 2.0,
            )
        });
        painter.add(Shape::line(wave.collect(), Stroke::new(1.2, path)));
    })
}

/// [picture_of] for the bar, where nothing says what is picked from: no grid is a faint one.
fn bar_picture_of(size: egui::Vec2, grid: XyGrid) -> Picture {
    let (shown, strength) = if grid == XyGrid::None { (XyGrid::Lines, 0.4) } else { (grid, 1.0) };
    Picture::painted(size, move |painter, rect, ink| {
        paint_picture(painter, rect.shrink(1.0), ink.gamma_multiply(strength), shown);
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
