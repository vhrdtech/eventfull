//! The theme (E1): every token in both themes on one board, text contrast, the lane colour families (TL-161), and the
//! fonts not touching egui's own.
//!
//! The board ([theme::board]) is the "Visual language" section of the UI prototype note as pixels: put
//! `theme_swatches.png` beside the note's colour table and the frames' PNG files.

use crate::cpu_harness;
use egui::{Color32, FontFamily, LayerId, Pos2, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_timeline::theme::board::{self, BOARD_PX, COLUMN_PX, SWATCH_ROW_PX};
use eventfull_timeline::theme::{self, Colors, Mode, Theme};

use eventfull_timeline::theme::{FAMILIES, LANE_CONTRAST_MIN, SHADES, contrast};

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
    assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 1e-4);
    assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-6);
}

/// Every shade of every lane colour family (TL-161) keeps 3 to 1 against both lane backgrounds, the canvas and the
/// alternate lanes' stripe, in both themes.
#[test]
fn every_family_shade_reaches_3_to_1_on_both_lane_backgrounds() {
    for theme in [Theme::LIGHT, Theme::DARK] {
        let c = theme.colors;
        for (f, shades) in c.families.iter().enumerate() {
            for (k, shade) in shades.iter().enumerate() {
                for (ground, ground_c) in [("bg", c.bg), ("stripe", c.stripe)] {
                    let r = contrast(*shade, ground_c);
                    assert!(r >= LANE_CONTRAST_MIN, "{:?}: family {f} shade {k} on {ground} is {r:.2}:1", theme.mode);
                }
            }
            // the shade that stands out most comes first
            let r: Vec<f32> = shades.iter().map(|s| contrast(*s, c.bg)).collect();
            assert!(r.windows(2).all(|w| w[0] > w[1]), "{:?}: family {f} ordered by contrast: {r:?}", theme.mode);
        }
    }
}

/// An sRGB colour in OKLab, after a colour vision deficiency's simulation in linear RGB (Machado et al. 2009, severity
/// 1); none simulates normal vision.
fn seen(c: Color32, cvd: Option<[[f32; 3]; 3]>) -> [f32; 3] {
    let lin = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.040_45 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let rgb = [lin(c.r()), lin(c.g()), lin(c.b())];
    let [r, g, b] = match cvd {
        None => rgb,
        Some(m) => m.map(|row| (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0)),
    };
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// The distance of two colours in OKLab as a person with `cvd` sees them.
fn apart(a: Color32, b: Color32, cvd: Option<[[f32; 3]; 3]>) -> f32 {
    let (p, q) = (seen(a, cvd), seen(b, cvd));
    p.iter().zip(&q).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

/// Machado et al. 2009's matrices at severity 1: protanopia, deuteranopia, tritanopia.
const CVD: [(&str, [[f32; 3]; 3]); 3] = [
    (
        "protan",
        [
            [0.152_286, 1.052_583, -0.204_868],
            [0.114_503, 0.786_281, 0.099_216],
            [-0.003_882, -0.048_116, 1.051_998],
        ],
    ),
    (
        "deutan",
        [
            [0.367_322, 0.860_646, -0.227_968],
            [0.280_085, 0.672_501, 0.047_413],
            [-0.011_82, 0.042_94, 0.968_881],
        ],
    ),
    (
        "tritan",
        [
            [1.255_528, -0.076_749, -0.178_779],
            [-0.078_411, 0.930_809, 0.147_602],
            [0.004_733, 0.691_367, 0.303_9],
        ],
    ),
];

/// Families differ: each pair's shades of one place stay apart in OKLab for normal vision and, by hue and lightness
/// together, under simulated protanopia, deuteranopia and tritanopia; a family's neighbouring shades differ too.
#[test]
fn families_differ_also_without_full_colour_vision() {
    /// The least OKLab distance of two families' shades of one place, normal vision and with a deficiency.
    const NORMAL_MIN: f32 = 0.10;
    const CVD_MIN: f32 = 0.05;
    /// The least OKLab distance of a family's neighbouring shades.
    const STEP_MIN: f32 = 0.07;
    assert_eq!((FAMILIES, SHADES), (eventfull_core::ColourFamily::ALL.len(), 4));
    for theme in [Theme::LIGHT, Theme::DARK] {
        let fam = &theme.colors.families;
        for (f, shades) in fam.iter().enumerate() {
            for k in 1..SHADES {
                let d = apart(shades[k - 1], shades[k], None);
                assert!(d >= STEP_MIN, "{:?}: family {f} shades {} and {k} are {d:.3} apart", theme.mode, k - 1);
            }
            for (g, other) in fam.iter().enumerate().skip(f + 1) {
                for k in 0..SHADES {
                    let d = apart(shades[k], other[k], None);
                    assert!(d >= NORMAL_MIN, "{:?}: families {f} and {g}, shade {k}: {d:.3}", theme.mode);
                    for (name, m) in CVD {
                        let d = apart(shades[k], other[k], Some(m));
                        assert!(d >= CVD_MIN, "{:?} {name}: families {f} and {g}, shade {k}: {d:.3}", theme.mode);
                    }
                }
            }
        }
    }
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

/// True when two colours are within `tol` per channel.
fn near(a: Color32, b: Color32, tol: u8) -> bool {
    a.to_array().iter().zip(b.to_array()).all(|(x, y)| x.abs_diff(y) <= tol)
}
