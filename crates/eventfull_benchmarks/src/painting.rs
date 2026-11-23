//! egui on the CPU alone for the lane benchmarks: the theme's fonts bound, a frame of a lane's painter, then its
//! tessellation into meshes. What a frame pays before the renderer uploads and draws.

use egui::{LayerId, Painter, Rect, pos2, vec2};
use eventfull_timeline::theme::{self, Theme};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Frames egui needs to bind the theme's fonts, at most.
const FONT_FRAMES_MAX: usize = 4;

/// The input of a frame over `screen`, one pixel a point.
pub(crate) fn input(screen: Rect) -> egui::RawInput {
    egui::RawInput { screen_rect: Some(screen), ..Default::default() }
}

/// Runs frames on `ctx` until the theme's fonts are bound, handing each frame's textures to `textures`; then one
/// more frame whose painter is handed to `bound`.
pub(crate) fn bind_fonts<T>(
    ctx: &egui::Context,
    mut textures: impl FnMut(&egui::TexturesDelta),
    bound: impl FnOnce(&Painter) -> T,
) -> Res<T> {
    let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
    let mut bound = Some(bound);
    for _ in 0..FONT_FRAMES_MAX {
        let mut made = None;
        let mut out = ctx.run_ui(input(screen), |ui| {
            if theme::install_fonts(ui.ctx()) {
                made = bound.take().map(|b| b(&ui.ctx().layer_painter(LayerId::background())));
            }
        });
        textures(&out.textures_delta);
        out.textures_delta.clear();
        if let Some(m) = made {
            return Ok(m);
        }
    }
    Err("the theme's fonts never bound".into())
}

/// An egui context with the theme's fonts bound, for painting lanes without a GPU.
pub(crate) struct Painting {
    ctx: egui::Context,
    theme: Theme,
}

/// What a painted frame cost.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Painted {
    /// egui's frame with the painter, ms.
    pub(crate) paint_ms: f64,
    /// Its shapes tessellated into meshes, ms.
    pub(crate) tessellate_ms: f64,
}

impl Painting {
    pub(crate) fn new(theme: &Theme) -> Res<Self> {
        let theme = *theme;
        let ctx = egui::Context::default();
        bind_fonts(&ctx, |_| {}, |_| ())?;
        Ok(Self { ctx, theme })
    }

    /// One frame over a screen of `size` points: `paint` draws into a layer of it with the theme, then egui
    /// tessellates what it drew.
    pub(crate) fn frame(&self, size: egui::Vec2, mut paint: impl FnMut(&Painter, Rect, &Theme)) -> Painted {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
        let start = std::time::Instant::now();
        let mut out = self.ctx.run_ui(input(screen), |ui| {
            let p = ui.ctx().layer_painter(LayerId::new(egui::Order::Foreground, egui::Id::new("lane")));
            paint(&p, screen, &self.theme);
        });
        let paint_ms = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        // no renderer takes the font atlas's updates
        out.textures_delta.clear();
        std::hint::black_box(self.ctx.tessellate(out.shapes, out.pixels_per_point));
        Painted { paint_ms, tessellate_ms: start.elapsed().as_secs_f64() * 1e3 }
    }
}
