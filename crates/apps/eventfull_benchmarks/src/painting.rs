//! egui on the CPU alone for the lane benchmarks: the theme's fonts bound, a frame of a lane's texts and its body's
//! GPU instances built on the CPU (`eventfull_gpu::Instances`), then the texts' tessellation into meshes. What a frame
//! pays before the renderer uploads and draws.

use std::cell::RefCell;

use egui::{LayerId, Painter, Rect, pos2, vec2};
use eventfull_core::TrackId;
use eventfull_gpu::Instances;
use eventfull_timeline::surface::{Body, Layer, Surface};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{events, series};
use eventfull_view::Orientation;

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

/// An egui context with the theme's fonts bound, for painting lanes without a GPU, and the instances a lane body
/// builds, kept across frames.
pub(crate) struct Painting {
    ctx: egui::Context,
    theme: Theme,
    instances: RefCell<Instances>,
}

/// What a painted frame cost.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Painted {
    /// egui's frame with the lane's texts and its body's instances.
    pub(crate) paint: std::time::Duration,
    /// Its shapes tessellated into meshes.
    pub(crate) tessellate: std::time::Duration,
}

impl Painting {
    pub(crate) fn new(theme: &Theme) -> Res<Self> {
        let theme = *theme;
        let ctx = egui::Context::default();
        bind_fonts(&ctx, |_| {}, |_| ())?;
        Ok(Self { ctx, theme, instances: RefCell::default() })
    }

    /// One frame of the lane `body` over a screen of `size` points, time running `o`: its body's instances built and
    /// its texts painted with the theme, then egui tessellates the texts.
    pub(crate) fn lane(&self, size: egui::Vec2, o: Orientation, body: Body<'_>) -> Painted {
        self.frame(size, |p, rect, theme| {
            let surface = Surface {
                track: eventfull_store::LaneTrack::of(TrackId(0)),
                rect,
                clip: rect,
                orientation: o,
                body,
                layer: Layer::default(),
                focus: None,
                highlight: None,
                filter: None,
                kept: &eventfull_timeline::kept::Kept::default(),
            };
            std::hint::black_box(self.instances.borrow_mut().fill(theme, &surface, 1.0));
            match body {
                Body::Events(lane) => {
                    events::paint_texts(p, (rect, o), theme, lane, None);
                }
                Body::Series(lane) => series::paint_over(p, rect, o, theme, lane),
                Body::Packets(lane) => eventfull_timeline::packets::paint_texts(p, (rect, o), theme, (lane, None, None)),
                Body::Icons(lane) => eventfull_timeline::icons::paint(p, (rect, o), theme, lane, Layer::default()),
                Body::Pictures(lane) => eventfull_timeline::pictures::paint_marks(p, (rect, o), theme, lane),
                Body::Logic(lane) => eventfull_timeline::logic::paint_texts(p, (rect, o), theme, lane),
                Body::Heatmap(lane) => {
                    eventfull_timeline::heatmap::paint(p, (rect, o), (theme, theme.colors.heat_map), lane, (surface.kept, surface.track));
                }
            }
        })
    }

    /// One frame over a screen of `size` points: `paint` draws into a layer of it with the theme, then egui
    /// tessellates what it drew.
    pub(crate) fn frame(&self, size: egui::Vec2, mut paint: impl FnMut(&Painter, Rect, &Theme)) -> Painted {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
        let start = std::time::Instant::now();
        let mut out = self.ctx.run_ui(input(screen), |ui| {
            let p = ui.ctx().layer_painter(LayerId::new(egui::Order::Foreground, egui::Id::unique("lane")));
            paint(&p, screen, &self.theme);
        });
        let paint = start.elapsed();
        let start = std::time::Instant::now();
        // no renderer takes the font atlas's updates
        out.textures_delta.clear();
        std::hint::black_box(self.ctx.tessellate(out.shapes, out.pixels_per_point));
        Painted { paint, tessellate: start.elapsed() }
    }
}
