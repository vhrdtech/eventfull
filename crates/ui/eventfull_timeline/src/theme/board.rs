//! The swatch board: every colour token of a theme with its name and value, then the text styles in each ink.
//!
//! The board is the "Visual language" section of the UI prototype note as pixels. The theme's kittest snapshots it
//! and the gallery shows it live.

use egui::{Align2, Color32, Painter, Rect, Stroke, StrokeKind, pos2, vec2};

use super::{Mode, Theme};

/// Width of one theme's column.
pub const COLUMN_PX: f32 = 300.0;
/// Height of one token's row.
pub const SWATCH_ROW_PX: f32 = 18.0;
/// Height of one text band (on bg, on surface).
const BAND_PX: f32 = 104.0;
/// The colour tokens of a theme, a row each: 23 roles and 2 x 6 categories.
pub const TOKENS: u8 = 35;
/// Height of the title above the token rows.
const TITLE_PX: f32 = 36.0;
/// Height of the dimmed swatch below the token rows, with the gap above it.
const DIM_PX: f32 = 36.0;
/// Height of one theme's column: the title, a row per token, the dimmed swatch, two text bands and a small margin.
pub const BOARD_PX: f32 = TITLE_PX + TOKENS as f32 * SWATCH_ROW_PX + DIM_PX + 2.0 * BAND_PX + 2.0;

fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// Paints one theme's column into `rect`: every colour token, then the four text styles in each ink.
///
/// The theme's fonts must be bound ([install_fonts](super::install_fonts) answered true).
pub fn column(painter: &Painter, theme: &Theme, rect: Rect) {
    let p = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let c = &theme.colors;
    let s = &theme.sizes;
    p.rect_filled(rect, 0.0, c.bg);
    let left = rect.left() + 12.0;
    let top = rect.top() + 10.0;
    let title = match theme.mode {
        Mode::Light => "Light",
        Mode::Dark => "Dark",
    };
    p.text(pos2(left, top), Align2::LEFT_TOP, title, theme.caption_font(), c.ink);
    let mut y = rect.top() + TITLE_PX;
    for (name, colour) in c.named() {
        let swatch = Rect::from_min_size(pos2(left, y + 2.0), vec2(36.0, SWATCH_ROW_PX - 4.0));
        p.rect_filled(swatch, s.corner_px, colour);
        p.rect_stroke(swatch, s.corner_px, Stroke::new(s.hairline_px, c.line), StrokeKind::Inside);
        let mid = y + SWATCH_ROW_PX / 2.0;
        p.text(pos2(left + 46.0, mid), Align2::LEFT_CENTER, &name, theme.label_font(), c.ink);
        p.text(pos2(left + 150.0, mid), Align2::LEFT_CENTER, hex(colour), theme.tick_font(), c.ink3);
        y += SWATCH_ROW_PX;
    }
    let dim = Rect::from_min_size(pos2(left, y + 10.0), vec2(36.0, 14.0));
    p.rect_filled(dim, s.corner_px, c.cat[0].gamma_multiply(c.dim));
    p.text(
        pos2(left + 46.0, dim.center().y),
        Align2::LEFT_CENTER,
        format!("dim {:.2}", c.dim),
        theme.label_font(),
        c.ink,
    );
    y += DIM_PX;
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
