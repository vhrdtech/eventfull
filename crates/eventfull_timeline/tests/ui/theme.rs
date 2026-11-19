//! The theme (E1): every token in both themes on one board, text contrast, and the fonts not touching egui's own.
//!
//! The board ([theme::board]) is the "Visual language" section of the UI prototype note as pixels: put
//! `theme_swatches.png` beside the note's colour table and the frames' PNGs.

use crate::cpu_harness;
use egui::{Color32, FontFamily, LayerId, Pos2, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_timeline::theme::board::{self, BOARD_PX, COLUMN_PX, SWATCH_ROW_PX};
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
    let mut h = cpu_harness().build_ui(|ui| answers.push(theme::install_fonts(ui.ctx())));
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

fn board(ui: &mut Ui) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    let size = vec2(COLUMN_PX, BOARD_PX);
    board::column(&p, &Theme::LIGHT, Rect::from_min_size(Pos2::ZERO, size));
    board::column(&p, &Theme::DARK, Rect::from_min_size(pos2(COLUMN_PX, 0.0), size));
}

/// Every token of both themes, each with its name and value, and the text styles in each ink on bg and surface.
#[test]
fn theme_swatches_snapshot() {
    let mut h = cpu_harness().with_size(vec2(2.0 * COLUMN_PX, BOARD_PX)).build_ui(board);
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
