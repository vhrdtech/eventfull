//! A shot rendered to a PNG file, and a rendered shot compared with a committed one.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use eventfull_gpu::GpuLanes;
use eventfull_headless::gpu_harness;
use eventfull_timeline::theme::Theme;
use image::{ImageEncoder, RgbaImage};

use crate::board::{self, BoardError};
use crate::drive::Tapes;
use crate::shots::Shot;

/// The themes every shot renders in, with the suffix of its file name.
pub const THEMES: [(&str, Theme); 2] = [("light", Theme::LIGHT), ("dark", Theme::DARK)];

/// Pixels per point of every shot: sharp on a high-density screen and when zoomed.
pub const PIXELS_PER_POINT: f32 = 2.0;

/// A channel may differ by this much between two renders and still count as the same pixel.
pub const CHANNEL_SLACK: u8 = 2;
/// Pixels past [CHANNEL_SLACK] a committed shot may differ by: llvmpipe and lavapipe round a few edges apart.
pub const DIFFERENT_PIXELS_MAX: usize = 60;

/// Why a shot did not render.
#[derive(Debug)]
pub enum RenderError {
    /// The harness could not render on a CPU rasteriser.
    Harness(String),
    /// The shot's layout failed.
    Board(BoardError),
    /// The PNG could not be encoded or decoded.
    Png(image::ImageError),
}

/// The file name of `shot` in theme `suffix`.
pub fn file_name(shot: &Shot, suffix: &str) -> String {
    format!("{}-{suffix}.png", shot.name)
}

/// Render `shot` of `tapes` in `theme`.
///
/// # Errors
/// The harness found no CPU rasteriser, or a panel's layout failed.
pub fn render(tapes: &Arc<Tapes>, shot: Shot, theme: Theme) -> Result<RgbaImage, RenderError> {
    let failed: Rc<RefCell<Option<BoardError>>> = Rc::default();
    let (h2, f2) = (Arc::clone(tapes), Rc::clone(&failed));
    let (builder, render_state) = gpu_harness();
    let mut lanes: Option<GpuLanes> = None;
    let mut harness = builder
        .with_size(board::size(&theme, &shot))
        .with_pixels_per_point(PIXELS_PER_POINT)
        .build_ui(move |ui| {
            let lanes = match &mut lanes {
                Some(l) => l,
                None => match GpuLanes::new(ui.ctx(), Some(&render_state)) {
                    Ok(l) => lanes.insert(l),
                    Err(e) => {
                        *f2.borrow_mut() = Some(BoardError::Gpu(e));
                        return;
                    }
                },
            };
            if let Err(e) = board::paint(ui, &theme, (&h2, &shot), lanes) {
                *f2.borrow_mut() = Some(e);
            }
        });
    harness.run();
    let image = harness.render().map_err(RenderError::Harness)?;
    match failed.take() {
        Some(e) => Err(RenderError::Board(e)),
        None => Ok(image),
    }
}

/// `image` as PNG bytes, encoded alike on every PC: best compression, adaptive filters.
///
/// # Errors
/// The encoder failed.
pub fn png(image: &RgbaImage) -> Result<Vec<u8>, RenderError> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Adaptive,
    );
    enc.write_image(image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgba8)
        .map_err(RenderError::Png)?;
    Ok(out)
}

/// Pixels of `a` and `b` that differ by more than [CHANNEL_SLACK] in a channel; every pixel when their sizes differ.
pub fn different_pixels(a: &RgbaImage, b: &RgbaImage) -> usize {
    if a.dimensions() != b.dimensions() {
        return usize::try_from(u64::from(a.width()) * u64::from(a.height())).unwrap_or(usize::MAX).max(1);
    }
    a.pixels()
        .zip(b.pixels())
        .filter(|(x, y)| x.0.iter().zip(y.0).any(|(c, d)| c.abs_diff(d) > CHANNEL_SLACK))
        .count()
}
