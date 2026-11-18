//! The theme (E1): every token in both themes on one board, text contrast, and the fonts not touching egui's own.
//!
//! The board is the "Visual language" section of the UI prototype note as pixels: put `theme_swatches.png` beside
//! the note's colour table and the frames' PNGs.

use egui::{Align2, Color32, FontFamily, LayerId, Pos2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_timeline::theme::{self, Colors, Mode, Theme};

use crate::app::*;

/// WCAG relative luminance of an opaque sRGB colour.
fn luminance(c: Color32) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio between two opaque colours, 1 to 21.
fn contrast(a: Color32, b: Color32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[test]
fn text_inks_reach_4_5_to_1_on_bg_and_surface() {
    for theme in [Theme::LIGHT, Theme::DARK] {
        let c = theme.colors;
        for (ink, ink_c) in [("ink", c.ink), ("ink2", c.ink2), ("ink3", c.ink3)] {
            for (ground, ground_c) in [("bg", c.bg), ("surface", c.surface)] {
                let r = contrast(ink_c, ground_c);
                assert!(r >= 4.5, "{:?}: {ink} on {ground} is {r:.2}:1", theme.mode);
            }
        }
    }
}

#[test]
fn contrast_matches_known_pairs() {
    assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 1e-9);
    assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-9);
}

#[test]
fn every_token_differs_between_light_and_dark() {
    let light = Colors::LIGHT.named();
    let dark = Colors::DARK.named();
    assert_eq!(light.len(), 30, "18 tokens and 2 x 6 categories");
    for ((name, l), (_, d)) in light.iter().zip(&dark) {
        assert_ne!(l, d, "{name} is the same in both themes");
    }
    assert_eq!(Theme::of(Mode::Dark), Theme::for_egui(egui::Theme::Dark));
}

/// The fonts go in under their own names: egui's families keep their first font.
#[test]
fn install_fonts_leaves_egui_families_alone() {
    let first = |ctx: &egui::Context, f: FontFamily| ctx.fonts(|fonts| fonts.definitions().families.get(&f).cloned());
    let mut answers = Vec::new();
    let mut h = Harness::new_ui(|ui| answers.push(theme::install_fonts(ui.ctx())));
    let before = (first(&h.ctx, FontFamily::Proportional), first(&h.ctx, FontFamily::Monospace));
    h.run();
    let after = (first(&h.ctx, FontFamily::Proportional), first(&h.ctx, FontFamily::Monospace));
    assert_eq!(before, after);
    let mono = first(&h.ctx, FontFamily::Name(theme::FAMILY_MONO.into()));
    assert_eq!(mono, Some(vec!["JetBrainsMonoNL-Regular".to_owned(), "IBMPlexSans-Regular".to_owned()]));
    let caption = first(&h.ctx, FontFamily::Name(theme::FAMILY_SANS_SEMIBOLD.into()));
    let caption_chain = ["IBMPlexSans-SemiBold", "IBMPlexSans-Regular", "JetBrainsMonoNL-Regular"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(caption, Some(caption_chain));
    drop(h);
    assert_eq!(answers.first(), Some(&false), "not bound on the first frame");
    assert_eq!(answers.last(), Some(&true), "bound from the next frame on");
}

/// The legacy widget draws exactly as before with the theme's fonts installed beside it.
#[test]
fn legacy_overview_unchanged_with_theme_fonts() {
    let mut h = harness(&[Spec::bus()]);
    theme::install_fonts(&h.ctx);
    h.run();
    h.snapshot_options("overview", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
}

const COLUMN_PX: f32 = 300.0;
const SWATCH_ROW_PX: f32 = 18.0;
const BAND_PX: f32 = 104.0;
const BOARD_PX: f32 = 820.0;

fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// One theme's column: every colour token, then the four text styles in each ink.
fn column(ui: &Ui, theme: &Theme, rect: Rect) {
    let p = ui.ctx().layer_painter(LayerId::background()).with_clip_rect(rect);
    let c = &theme.colors;
    let s = &theme.sizes;
    p.rect_filled(rect, 0.0, c.bg);
    let left = rect.left() + 12.0;
    let mut y = rect.top() + 10.0;
    let title = match theme.mode {
        Mode::Light => "Light",
        Mode::Dark => "Dark",
    };
    p.text(pos2(left, y), Align2::LEFT_TOP, title, theme.caption_font(), c.ink);
    y += 26.0;
    for (name, colour) in c.named() {
        let swatch = Rect::from_min_size(pos2(left, y + 2.0), vec2(36.0, SWATCH_ROW_PX - 4.0));
        p.rect_filled(swatch, s.corner_px, colour);
        p.rect_stroke(swatch, s.corner_px, Stroke::new(s.hairline_px, c.line), StrokeKind::Inside);
        let mid = y + SWATCH_ROW_PX / 2.0;
        p.text(pos2(left + 46.0, mid), Align2::LEFT_CENTER, &name, theme.label_font(), c.ink);
        p.text(pos2(left + 150.0, mid), Align2::LEFT_CENTER, hex(colour), theme.tick_font(), c.ink3);
        y += SWATCH_ROW_PX;
    }
    y += 10.0;
    let dim = Rect::from_min_size(pos2(left, y), vec2(36.0, 14.0));
    p.rect_filled(dim, s.corner_px, c.cat[0].gamma_multiply(c.dim));
    p.text(
        pos2(left + 46.0, y + 7.0),
        Align2::LEFT_CENTER,
        format!("dim {:.2}", c.dim),
        theme.label_font(),
        c.ink,
    );
    y += 26.0;
    let bands = [(c.bg, "on bg"), (c.surface, "on surface")];
    for (ground, label) in bands {
        let band = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), BAND_PX));
        p.rect_filled(band, 0.0, ground);
        let mut ty = y + 8.0;
        p.text(pos2(left, ty), Align2::LEFT_TOP, label, theme.caption_font(), c.ink);
        ty += 20.0;
        for (ink, name) in [(c.ink, "ink"), (c.ink2, "ink2"), (c.ink3, "ink3")] {
            p.text(
                pos2(left, ty),
                Align2::LEFT_TOP,
                format!("{name:<5} 12:03:14.452 820 can0.frames"),
                theme.label_font(),
                ink,
            );
            ty += 15.0;
        }
        p.text(pos2(left, ty), Align2::LEFT_TOP, "ticks 452 820", theme.tick_font(), c.ink3);
        p.text(pos2(left + 120.0, ty), Align2::LEFT_TOP, "Δ 23.5 ms · 42.6 Hz", theme.tick_bold_font(), c.ink);
        ty += 15.0;
        p.text(pos2(left, ty), Align2::LEFT_TOP, "UI text: Skip 34.7 s idle ›", theme.ui_font(), c.ink2);
        y += BAND_PX;
    }
}

fn board(ui: &mut Ui) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let size = vec2(COLUMN_PX, BOARD_PX);
    column(ui, &Theme::LIGHT, Rect::from_min_size(Pos2::ZERO, size));
    column(ui, &Theme::DARK, Rect::from_min_size(pos2(COLUMN_PX, 0.0), size));
}

/// Every token of both themes, each with its name and value, and the text styles in each ink on bg and surface.
#[test]
fn theme_swatches_snapshot() {
    let mut h = Harness::builder().with_size(vec2(2.0 * COLUMN_PX, BOARD_PX)).build_ui(board);
    h.run();
    h.snapshot_options("theme_swatches", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let at = |p: Pos2| {
        let px = img.get_pixel(p.x as u32, p.y as u32).0;
        Color32::from_rgb(px[0], px[1], px[2])
    };
    // the accent swatch, 11th token, in each column: a pixel in its middle shows the colour exactly
    let accent_row = 10.0;
    let swatch_mid = |col: f32, row: f32| pos2(col * COLUMN_PX + 12.0 + 18.0, 36.0 + row * SWATCH_ROW_PX + SWATCH_ROW_PX / 2.0);
    assert!(near(at(swatch_mid(0.0, accent_row)), Colors::LIGHT.accent, 2));
    assert!(near(at(swatch_mid(1.0, accent_row)), Colors::DARK.accent, 2));
}
