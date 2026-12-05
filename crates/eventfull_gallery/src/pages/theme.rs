//! The theme pages (E1), one per part: the swatch board live, the lane colour families (TL-161), every font at its
//! sizes, and a pixel grid to judge crispness.

use egui::epaint::PathStroke;
use egui::{Align2, Color32, FontFamily, FontId, Mesh, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use eventfull_core::ColourFamily;
use eventfull_timeline::theme::board::{self, BOARD_PX, COLUMN_PX};
use eventfull_timeline::theme::{FAMILY_MONO, FAMILY_MONO_BOLD, FAMILY_SANS, FAMILY_SANS_SEMIBOLD, SHADES, Theme, contrast};

use crate::{Globals, Orientation, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Colour tokens",
        group: "Foundations",
        element: "Theme",
        order: 10,
        story: Story {
            problem: "A timeline draws hundreds of small marks: items, groups, errors, a cursor, a selection. If each painter \
                      picks its own colours, the error red in the event lane differs from the one in the ruler, and dark mode \
                      is a second set of guesses.",
            setup: "The swatch board of both themes side by side: every colour token with its name and hex value, then a \
                    few samples painted with them.",
            try_it: "Switch Light and Dark on top: the page's own background follows, while the board keeps showing both \
                     themes so they can be compared. Switch the orientation to stack the two columns.",
            solution: "Every painter reads its colours from one Theme value (eventfull_timeline::theme). A token names a role, \
                       such as ink2 or error, never a colour, so both modes share one set of painters.",
        },
        make: || Box::new(ThemePage::Swatches),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lane colour families",
        group: "Foundations",
        element: "Theme",
        order: 11,
        story: Story {
            problem: "A run with dozens of lanes reads faster when lanes of one kind share a colour: every sensor in one \
                      group of colours, every motion signal in another. Colours picked by lane order change when a track \
                      is added, and red and green apart by hue alone vanish for a colour-blind person.",
            setup: "Each colour family of both themes: its shades as traces on a lane's background and on the alternate \
                    lanes' stripe, with each shade's contrast against the background.",
            try_it: "Switch Light and Dark on top: the page follows, the board keeps both themes side by side. Switch the \
                     orientation to stack them.",
            solution: "A producer hints a family and a channel key (ColourHint); the view maps the key to a shade, the same \
                       one in every run. The families differ in hue and lightness, every shade keeps 3:1 against both lane \
                       backgrounds, and a lane of several channels takes the family's next shades. The lane menu sets a \
                       shade or an own colour over the hint.",
        },
        make: || Box::new(ThemePage::Families),
    }
}

inventory::submit! {
    PageEntry {
        name: "Fonts and text sizes",
        group: "Foundations",
        element: "Theme",
        order: 12,
        story: Story {
            problem: "Tick labels, item labels and UI text sit centimetres apart on one screen. In mismatched fonts and \
                      sizes the timeline looks noisy, and a digit that changes width makes a running clock jitter.",
            setup: "Each text role (label, tick, ui, caption) at its size in the theme, with a sample line. Below, each \
                    bundled family from 9 to 24 px.",
            try_it: "Change Text on top: every role grows by the same factor, and the px column shows the new size. The \
                     families below stay at fixed sizes for reference.",
            solution: "The theme's Sizes hold the design's four text sizes, and the theme bundles its own fonts: a mono \
                       with even digits for times and values, a sans for UI text. An app scales the sizes for its text \
                       size setting; painters only ask the theme for a role's font.",
        },
        make: || Box::new(ThemePage::Fonts),
    }
}

inventory::submit! {
    PageEntry {
        name: "Pixel grid",
        group: "Foundations",
        element: "Theme",
        order: 13,
        story: Story {
            problem: "At 125 % or 150 % scale a 1 px line can land between two physical pixels and blur into two grey \
                      lines. Hairlines of a ruler or a lane border then look soft or uneven.",
            setup: "1 px lines drawn five ways (segments and paths at pixel centres and at pixel edges, 1 pt paths, 1 px \
                    rects), then a checkerboard of 1 px cells.",
            try_it: "Change Zoom on top and look closely: crisp lines are one pixel of full ink, blurred ones two of half \
                     ink. The checkerboard stays sharp at every zoom.",
            solution: "The painters put thin lines at pixel centres and fill rects on whole pixels, as the crisp samples \
                       do here. This page checks that at the display's real scale.",
        },
        make: || Box::new(ThemePage::Grid),
    }
}

/// The theme page, one of its four parts; it holds no state.
#[derive(Clone, Copy)]
enum ThemePage {
    Swatches,
    Families,
    Fonts,
    Grid,
}

impl Page for ThemePage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        ScrollArea::both().auto_shrink(false).show(ui, |ui| match self {
            Self::Swatches => swatch_board(ui, g),
            Self::Families => families(ui, g),
            Self::Fonts => fonts(ui, g),
            Self::Grid => pixel_grid(ui, g),
        });
    }
}

/// The board of the theme's kittest, the columns side by side or one above the other.
fn swatch_board(ui: &mut Ui, g: &Globals) {
    let column = vec2(COLUMN_PX, BOARD_PX);
    let step = match g.orientation {
        Orientation::Horizontal => vec2(COLUMN_PX, 0.0),
        Orientation::Vertical => vec2(0.0, BOARD_PX),
    };
    let (rect, _) = ui.allocate_exact_size(column + step, Sense::hover());
    let p = ui.painter();
    board::column(p, &Theme::LIGHT, Rect::from_min_size(rect.min, column));
    board::column(p, &Theme::DARK, Rect::from_min_size(rect.min + step, column));
}

/// Width of one theme's column of families.
const FAMILY_COLUMN_PX: f32 = 420.0;
/// Height of one family's row: a band on the background and one on the stripe.
const FAMILY_ROW_PX: f32 = 64.0;
/// Room for a family's name.
const FAMILY_NAME_PX: f32 = 80.0;

/// The lane colour families of both themes, side by side or one above the other.
fn families(ui: &mut Ui, g: &Globals) {
    let column = vec2(FAMILY_COLUMN_PX, 40.0 + FAMILY_ROW_PX * ColourFamily::ALL.len() as f32);
    let step = match g.orientation {
        Orientation::Horizontal => vec2(FAMILY_COLUMN_PX + 12.0, 0.0),
        Orientation::Vertical => vec2(0.0, column.y + 12.0),
    };
    let (rect, _) = ui.allocate_exact_size(column + step, Sense::hover());
    for (k, theme) in [Theme::LIGHT, Theme::DARK].iter().enumerate() {
        family_column(ui, theme, Rect::from_min_size(rect.min + step * k as f32, column));
    }
}

/// One theme's families in `rect`: per family its name, then a trace per shade over a band of the lane background and
/// one of the stripe, each shade's contrast against the background under it.
fn family_column(ui: &Ui, theme: &Theme, rect: Rect) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let c = &theme.colors;
    p.rect_filled(rect, 0.0, c.bg);
    let title = match theme.mode {
        eventfull_timeline::theme::Mode::Light => "Light",
        eventfull_timeline::theme::Mode::Dark => "Dark",
    };
    p.text(rect.left_top() + vec2(12.0, 10.0), Align2::LEFT_TOP, title, theme.caption_font(), c.ink);
    let traces = rect.width() - FAMILY_NAME_PX - 24.0;
    let width = traces / SHADES as f32;
    for (row, family) in ColourFamily::ALL.iter().enumerate() {
        let top = rect.top() + 40.0 + row as f32 * FAMILY_ROW_PX;
        let left = rect.left() + 12.0;
        p.text(pos2(left, top + 4.0), Align2::LEFT_TOP, family.name(), theme.ui_font(), c.ink2);
        let x0 = left + FAMILY_NAME_PX;
        let stripe = Rect::from_min_size(pos2(x0, top + FAMILY_ROW_PX / 2.0 - 4.0), vec2(traces, FAMILY_ROW_PX / 2.0 - 4.0));
        p.rect_filled(stripe, 0.0, c.stripe);
        for k in 0..SHADES {
            let shade = c.shade(*family, k);
            let a = x0 + k as f32 * width + 4.0;
            let w = width - 8.0;
            for (band_top, h) in [(top + 2.0, FAMILY_ROW_PX / 2.0 - 10.0), (stripe.top() + 3.0, stripe.height() - 6.0)] {
                let points: Vec<Pos2> = (0..=24)
                    .map(|i| {
                        let t = i as f32 / 24.0;
                        pos2(a + t * w, band_top + h * (0.5 - 0.45 * (t * core::f32::consts::TAU + k as f32).sin()))
                    })
                    .collect();
                p.add(Shape::line(points, PathStroke::new(1.5, shade)));
            }
            let ratio = format!("{:.1}:1", contrast(shade, c.bg));
            p.text(pos2(a, top + FAMILY_ROW_PX - 4.0), Align2::LEFT_BOTTOM, ratio, theme.tick_font(), c.ink3);
        }
    }
}

/// The text sizes of the timeline.
const SIZES_PX: [f32; 9] = [9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 16.0, 20.0, 24.0];

/// Each role at its own size, then each family over [SIZES_PX].
fn fonts(ui: &mut Ui, g: &Globals) {
    let t = &g.theme;
    let c = &t.colors;
    let roles = [
        ("label", t.label_font()),
        ("label bold", t.label_bold_font()),
        ("tick", t.tick_font()),
        ("tick bold", t.tick_bold_font()),
        ("ui", t.ui_font()),
        ("caption", t.caption_font()),
    ];
    egui::Grid::new("theme-font-roles").num_columns(3).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
        for (name, font) in roles {
            ui.label(RichText::new(name).font(t.ui_font()).color(c.ink2));
            ui.label(RichText::new(format!("{:.1} px", font.size)).font(t.tick_font()).color(c.ink3));
            ui.label(RichText::new("12:03:14.452 820 can0.frames -> Skip 34.7 s idle").font(font).color(c.ink));
            ui.end_row();
        }
    });
    ui.add_space(10.0);
    let families = [FAMILY_MONO, FAMILY_MONO_BOLD, FAMILY_SANS, FAMILY_SANS_SEMIBOLD];
    let one = |ui: &mut Ui, family: &str| {
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(family).font(t.ui_font()).color(c.ink2)).extend());
            for size in SIZES_PX {
                let font = FontId::new(size, FontFamily::Name(family.into()));
                ui.add(egui::Label::new(RichText::new(format!("{size:>2} 0123456789 Hamburgefonts")).font(font).color(c.ink)).extend());
            }
        });
    };
    match g.orientation {
        Orientation::Horizontal => {
            ui.horizontal_top(|ui| families.iter().for_each(|f| one(ui, f)));
        }
        Orientation::Vertical => families.iter().for_each(|f| one(ui, f)),
    }
}

/// Distance between the grid's lines, in physical pixels.
const PITCH_PX: f32 = 4.0;
/// Lines per sample.
const LINES: usize = 12;
/// Length of each line.
const LINE_PT: f32 = 20.0;
/// Room for a sample's name.
const NAME_PT: f32 = 300.0;
/// Edge of the 1 px checkerboard, in physical pixels.
const CHECKER_PX: usize = 24;

/// 1 px lines at pixel centres and at pixel edges, as egui segments (rounded to pixel centres by egui), as paths
/// (where they are put), as 1 pt strokes and as 1 px rects; then a 1 px checkerboard. Crisp lines show one pixel
/// of full ink, blurred ones two of half ink.
fn pixel_grid(ui: &mut Ui, g: &Globals) {
    let c = &g.theme.colors;
    let ppp = ui.ctx().pixels_per_point();
    let px = 1.0 / ppp;
    ui.label(
        RichText::new(format!("{ppp:.2} pixels per point: 1 px = {px:.3} pt. Lines every {PITCH_PX} px."))
            .font(g.theme.ui_font())
            .color(c.ink2),
    );
    let ink = Stroke::new(px, c.ink);
    let samples: [(&str, Sample); 6] = [
        ("segment, 1 px, at pixel centres", Sample::Segment { stroke: ink, offset_px: 0.5 }),
        ("segment, 1 px, at pixel edges (egui rounds)", Sample::Segment { stroke: ink, offset_px: 0.0 }),
        ("path, 1 px, at pixel centres", Sample::Path { stroke: ink, offset_px: 0.5 }),
        ("path, 1 px, at pixel edges", Sample::Path { stroke: ink, offset_px: 0.0 }),
        ("path, 1 pt, at whole points", Sample::PointPath { stroke: Stroke::new(1.0, c.ink) }),
        ("rect, 1 px wide, on whole pixels", Sample::Rect { fill: c.ink }),
    ];
    // room for the 1 pt sample, the widest at 1 pixel per point and above
    let span_pt = LINES as f32 * PITCH_PX * px.max(1.0);
    let (along, across) = match g.orientation {
        Orientation::Horizontal => (vec2(1.0, 0.0), vec2(0.0, 1.0)),
        Orientation::Vertical => (vec2(0.0, 1.0), vec2(1.0, 0.0)),
    };
    for (name, sample) in samples {
        ui.horizontal(|ui| {
            let (name_rect, _) = ui.allocate_exact_size(vec2(NAME_PT, 28.0), Sense::hover());
            ui.painter().text(name_rect.left_center(), Align2::LEFT_CENTER, name, g.theme.ui_font(), c.ink2);
            // lines across the time axis, then lines along it
            for (dir, cross) in [(along, across), (across, along)] {
                let (rect, _) = ui.allocate_exact_size(dir * span_pt + cross * LINE_PT, Sense::hover());
                let origin = snap(rect.min, ppp);
                for i in 0..LINES {
                    sample.paint(ui, origin, (dir, cross), i as f32 * PITCH_PX);
                }
                ui.add_space(12.0);
            }
        });
    }
    ui.horizontal(|ui| {
        let (name_rect, _) = ui.allocate_exact_size(vec2(NAME_PT, 28.0), Sense::hover());
        ui.painter()
            .text(name_rect.left_center(), Align2::LEFT_CENTER, "checkerboard, 1 px cells", g.theme.ui_font(), c.ink2);
        checkerboard(ui, c.ink, c.bg);
    });
}

/// A [CHECKER_PX] square of 1 px cells, `ink` where column plus row is even, `bg` elsewhere; its rect.
fn checkerboard(ui: &mut Ui, ink: Color32, bg: Color32) -> Rect {
    let ppp = ui.ctx().pixels_per_point();
    let px = 1.0 / ppp;
    let edge = CHECKER_PX as f32 * px;
    let (rect, _) = ui.allocate_exact_size(vec2(edge, edge) + Vec2::splat(px), Sense::hover());
    let o = snap(rect.min + Vec2::splat(px), ppp);
    let square = Rect::from_min_size(o, vec2(edge, edge));
    // One mesh, not rect shapes: epaint draws a rect thinner than two feather widths as a line segment, which
    // for a 1 px square covers no pixel centre. A mesh is not feathered; its edges on pixel edges cover whole pixels.
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(square, bg);
    for y in 0..CHECKER_PX {
        for x in (y % 2..CHECKER_PX).step_by(2) {
            mesh.add_colored_rect(Rect::from_min_size(o + vec2(x as f32, y as f32) * px, vec2(px, px)), ink);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    square
}

/// `p` moved down to a whole physical pixel.
fn snap(p: Pos2, ppp: f32) -> Pos2 {
    pos2((p.x * ppp).floor() / ppp, (p.y * ppp).floor() / ppp)
}

/// One way of drawing a thin line.
#[derive(Clone, Copy)]
enum Sample {
    /// `Shape::LineSegment`, which egui rounds to pixel centres when axis-aligned.
    Segment { stroke: Stroke, offset_px: f32 },
    /// `Shape::Path`, drawn where it is put.
    Path { stroke: Stroke, offset_px: f32 },
    /// A path on whole points, `stroke` 1 pt wide.
    PointPath { stroke: Stroke },
    /// A filled rect one pixel wide.
    Rect { fill: Color32 },
}

impl Sample {
    /// Paints line `at_px`, in physical pixels from `origin` along `dir`, [LINE_PT] long along `cross`.
    fn paint(self, ui: &Ui, origin: Pos2, (dir, cross): (Vec2, Vec2), at_px: f32) {
        let px = 1.0 / ui.ctx().pixels_per_point();
        let len_pt = LINE_PT;
        let p = ui.painter();
        let ends = |offset_px: f32| {
            let a = origin + dir * (at_px + offset_px) * px;
            [a, a + cross * len_pt]
        };
        match self {
            Self::Segment { stroke, offset_px } => {
                p.line_segment(ends(offset_px), stroke);
            }
            Self::Path { stroke, offset_px } => {
                p.add(Shape::line(ends(offset_px).to_vec(), PathStroke::from(stroke)));
            }
            Self::PointPath { stroke } => {
                // the same pitch in points as the others have in pixels, so lines land on whole points
                let a = origin + dir * at_px;
                p.add(Shape::line(vec![a, a + cross * len_pt], PathStroke::from(stroke)));
            }
            Self::Rect { fill } => {
                let a = origin + dir * at_px * px;
                p.rect_filled(Rect::from_two_pos(a, a + cross * len_pt + dir * px), 0.0, fill);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Rect, vec2};
    use egui_kittest::Harness;

    use super::{CHECKER_PX, checkerboard};
    use crate::Scale;

    const INK: Color32 = Color32::from_rgb(0x10, 0x20, 0x30);
    const BG: Color32 = Color32::from_rgb(0xf0, 0xe0, 0xd0);

    /// The checkerboard rendered at `ppp`, a fraction of a point off the pixel grid: every cell is one physical
    /// pixel of exactly ink or bg, alternating.
    fn alternates_at(ppp: f32) {
        let mut h = Harness::builder().with_size(vec2(80.0, 80.0)).with_pixels_per_point(ppp).build_ui_state(
            |ui, rect: &mut Rect| {
                ui.add_space(3.3);
                ui.horizontal(|ui| {
                    ui.add_space(5.7);
                    *rect = checkerboard(ui, INK, BG);
                });
            },
            Rect::NOTHING,
        );
        h.run();
        let rect = *h.state();
        let img = h.render().expect("render with wgpu (software renderer is fine)");
        let (x0, y0) = ((rect.min.x * ppp).round() as u32, (rect.min.y * ppp).round() as u32);
        let mut wrong = Vec::new();
        for y in 0..CHECKER_PX as u32 {
            for x in 0..CHECKER_PX as u32 {
                let px = img.get_pixel(x0 + x, y0 + y).0;
                let want = if (x + y) % 2 == 0 { INK } else { BG };
                if Color32::from_rgb(px[0], px[1], px[2]) != want {
                    wrong.push((x, y, px));
                }
            }
        }
        let first: Vec<_> = wrong.iter().take(6).collect();
        assert!(
            wrong.is_empty(),
            "at {ppp} px/pt, {} of {} cells off, first {first:?}",
            wrong.len(),
            CHECKER_PX * CHECKER_PX
        );
    }

    #[test]
    fn checkerboard_alternates_at_scale_1() {
        alternates_at(1.0);
    }

    #[test]
    fn checkerboard_alternates_at_scale_2() {
        alternates_at(2.0);
    }

    #[test]
    fn checkerboard_alternates_at_fractional_scales() {
        alternates_at(1.25);
        alternates_at(1.5);
    }

    #[test]
    fn checkerboard_alternates_at_every_zoom_on_native_1_and_2() {
        for native in [1.0, 2.0] {
            for scale in Scale::ALL {
                alternates_at(native * scale.zoom_factor());
            }
        }
    }
}
