//! Video frames on the GPU (TL-38).
//!
//! [GpuPictures] uploads a picture's planes as textures (YUV turned into RGB in the shader; gray, RGB and RGBA, the formats of stills, as they are); [paint_frame_view]
//! draws the frame at the cursor, [paint_picture_lane] a picture lane's tiles. [show_frame_view] is the frame view with
//! zoom, pan and fullscreen (TL-168, IX-24).
//!
//! A picture is uploaded once and kept by its `Arc` while it is drawn; pictures not drawn go when more than
//! 256 MiB or 512 of them are kept. The planes are sampled bilinearly, so a tile draws a full-size picture as well
//! as a thumbnail; a host decoding thumbnails at the lane's height saves the upload.

mod gpu;
mod viewer;

use std::fmt;
use std::sync::Arc;

use egui::{Align2, Color32, Painter, Rect, Shape, Vec2, pos2, vec2};
use egui_wgpu::RenderState;
use eventfull_picture::Picture;
use eventfull_timeline::frame::{Frame, PixelGrid};
use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;
use eventfull_view::frames::{FrameView, PictureLane};
use ve_gpu::RetainedCallback;

use crate::NoWgpu;
use gpu::{Draw, PicturesRenderer, Slot, SlotCallback};
pub use viewer::{EXIT_FULLSCREEN_LABEL, VIEWER_LABEL, show_frame_view};

/// Draws pictures on the GPU from their planes: one paint callback for each [GpuPictures::begin] to
/// [GpuPictures::finish].
///
/// Keep one with the view and hand it every frame. Each begin to finish in a frame fills a slot of its own, so a frame
/// view and a picture lane drawn in the same frame each get theirs.
pub struct GpuPictures {
    ctx: egui::Context,
    render_state: RenderState,
    slots: Vec<(Arc<Slot>, RetainedCallback)>,
    /// Slots taken in the current pass.
    used: usize,
    pass: u64,
    /// What the pictures taken since [Self::begin] cover.
    bounds: Rect,
    /// The slot [Self::finish] ended last in this pass: what [Self::moved] draws again.
    last: Option<usize>,
}

impl fmt::Debug for GpuPictures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuPictures")
            .field("slots", &self.slots.len())
            .field("used", &self.used)
            .finish_non_exhaustive()
    }
}

impl GpuPictures {
    /// Pictures drawn in `ctx` through the wgpu `render_state` (eframe: `CreationContext::wgpu_render_state`). Without
    /// one (the glow renderer) it refuses, as [GpuLanes](crate::GpuLanes) does.
    pub fn new(ctx: &egui::Context, render_state: Option<&RenderState>) -> Result<Self, NoWgpu> {
        let render_state = render_state.ok_or(NoWgpu)?;
        PicturesRenderer::install(render_state);
        Ok(Self {
            ctx: ctx.clone(),
            render_state: render_state.clone(),
            slots: Vec::new(),
            used: 0,
            pass: u64::MAX,
            bounds: Rect::NOTHING,
            last: None,
        })
    }

    /// The slot [Self::begin] took; none outside a begin to finish.
    fn current(&self) -> Option<&(Arc<Slot>, RetainedCallback)> {
        self.slots.get(self.used)
    }

    /// Starts a callback's pictures.
    pub fn begin(&mut self) {
        let pass = self.ctx.cumulative_pass_nr();
        if pass != self.pass {
            (self.pass, self.used, self.last) = (pass, 0, None);
        }
        if self.used == self.slots.len() {
            let slot = Arc::new(Slot::default());
            let callback = RetainedCallback::new(SlotCallback(Arc::clone(&slot)));
            self.slots.push((slot, callback));
        }
        self.bounds = Rect::NOTHING;
        if let Some((slot, _)) = self.current() {
            let mut d = slot.draws.lock();
            d.draws.clear();
            d.pass = pass;
        }
    }

    /// Draws the part `uv` (0 to 1 both ways) of `picture` over `rect`, points; nothing outside a begin to finish.
    pub fn picture(&mut self, rect: Rect, uv: Rect, picture: &Arc<Picture>) {
        let Some((slot, _)) = self.current().filter(|_| rect.is_positive()) else {
            return;
        };
        slot.draws.lock().draws.push(Draw {
            picture: Arc::clone(picture),
            rect: [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            uv: [uv.min.x, uv.min.y, uv.max.x, uv.max.y],
        });
        self.bounds = self.bounds.union(rect);
    }

    /// Ends the callback: the shape that draws its pictures; none when it took none or nothing began.
    pub fn finish(&mut self) -> Option<Shape> {
        let (slot, callback) = self.current()?;
        let shape = (!slot.draws.lock().draws.is_empty()).then(|| callback.shape(self.bounds));
        self.last = Some(self.used);
        self.used += 1;
        shape
    }

    /// After [Self::finish]: the pictures it ended drawn again, moved by `offset` points, in a slot of their own (a
    /// sweep's part, TL-197); none when it drew none.
    pub fn moved(&mut self, offset: Vec2) -> Option<Shape> {
        let from = self.last?;
        let draws: Vec<_> = self.slots.get(from)?.0.draws.lock().draws.clone();
        let last = self.last;
        self.begin();
        for d in &draws {
            let [x0, y0, x1, y1] = d.rect;
            let [u0, v0, u1, v1] = d.uv;
            let rect = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)).translate(offset);
            self.picture(rect, Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)), &d.picture);
        }
        let shape = self.finish();
        // the next moved paint copies the same pictures
        self.last = last;
        shape
    }

    /// Pictures kept on the GPU and their texture bytes, as the last frame left them.
    pub fn kept(&self) -> (usize, u64) {
        self.render_state
            .renderer
            .read()
            .callback_resources
            .get::<PicturesRenderer>()
            .map_or((0, 0), PicturesRenderer::kept)
    }
}

/// `size` (pixels, width then height) fitted inside `rect`, its aspect kept, centred.
pub fn fit(rect: Rect, size: [u32; 2]) -> Rect {
    let [w, h] = size.map(|s| s.max(1) as f32);
    let k = (rect.width() / w).min(rect.height() / h);
    Rect::from_center_size(rect.center(), vec2(w * k, h * k))
}

/// Draws a picture over `full` cut to `shown`: the part of it inside.
fn cut(pictures: &mut GpuPictures, full: Rect, shown: Rect, picture: &Arc<Picture>) {
    let r = full.intersect(shown);
    if !r.is_positive() {
        return;
    }
    let uv = |p: egui::Pos2| pos2((p.x - full.min.x) / full.width(), (p.y - full.min.y) / full.height());
    pictures.picture(r, Rect::from_min_max(uv(r.min), uv(r.max)), picture);
}

/// Where `view`'s picture of `size` pixels sits over `rect` at its zoom: [fit] while it is not zoomed.
fn placed(rect: Rect, size: [u32; 2], view: &FrameView) -> Rect {
    let area = [f64::from(rect.width()), f64::from(rect.height())];
    match view.zoom().placed(area, size) {
        Some([x, y, w, h]) if !view.zoom().is_fit() => Rect::from_min_size(rect.min + vec2(x as f32, y as f32), vec2(w as f32, h as f32)),
        _ => fit(rect, size),
    }
}

/// Draws the frame view in `rect`: the shown picture, fitted or zoomed (TL-168), and notes on it.
///
/// The notes are the frame's number, and a line while the cursor's frame decodes or when there is none at the cursor.
pub fn paint_frame_view(painter: &Painter, rect: Rect, theme: &Theme, pictures: &mut GpuPictures, view: &FrameView) {
    let c = &theme.colors;
    // a picture's letterbox is black in every theme, as a video player's
    painter.rect_filled(rect, 0.0, Color32::BLACK); // spirit-level: allow(ui-colour-literal) video's letterbox
    let note = |text: &str, at: Align2| {
        let pos = at.pos_in_rect(&rect.shrink(6.0));
        painter.text(pos, at, text, theme.ui_font(), c.ink3);
    };
    let Some(shown) = view.shown() else {
        let text = match view.waiting() {
            Some(f) => format!("decoding frame {}", f.ordinal),
            None if view.reading() => "reading the frame index".to_owned(),
            None => "no frame at the cursor".to_owned(),
        };
        note(&text, Align2::CENTER_CENTER);
        return;
    };
    let p = &shown.picture;
    let full = placed(rect, [p.width(), p.height()], view);
    pictures.begin();
    cut(pictures, full, painter.clip_rect().intersect(rect), p);
    if let Some(shape) = pictures.finish() {
        painter.add(shape);
    }
    let key = if shown.frame.keyframe { " · key" } else { "" };
    let zoom = view.zoom();
    let zoomed = if zoom.is_fit() {
        String::new()
    } else {
        format!(" · {:.1}×", zoom.zoom())
    };
    note(&format!("frame {}{key}{zoomed}", shown.frame.ordinal), Align2::LEFT_BOTTOM);
    if let Some(f) = view.waiting() {
        note(&format!("decoding frame {}", f.ordinal), Align2::RIGHT_BOTTOM);
    } else if view.reading() {
        note("reading the frame index", Align2::RIGHT_BOTTOM);
    }
}

/// Draws the pictures of `lane`'s tiles laid out in `f` into `pictures`, each cut to `shown`.
pub(crate) fn draw_tiles(pictures: &mut GpuPictures, f: &Frame, shown: Rect, lane: &PictureLane) {
    for t in &lane.tiles {
        let Some(p) = &t.picture else { continue };
        let (full, cell) = eventfull_timeline::pictures::cells(f, lane, t);
        cut(pictures, full, cell.intersect(shown), p);
    }
}

/// Draws a picture lane over `body` with time along `o`: each tile's picture from its cell's start, a stripe where a
/// picture is still decoding, and an outline round the cursor's tile.
///
/// Tiles whose frames are still read are not in the lane: their room is left bare. A lane in the
/// [widget](eventfull_timeline::widget) is drawn by [GpuLanes](crate::GpuLanes) instead.
pub fn paint_picture_lane(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, pictures: &mut GpuPictures, lane: &PictureLane) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let shown = painter.clip_rect().intersect(body);
    painter.rect_filled(body, 0.0, theme.colors.surface);
    pictures.begin();
    draw_tiles(pictures, &f, shown, lane);
    if let Some(shape) = pictures.finish() {
        painter.add(shape);
    }
    eventfull_timeline::pictures::paint_marks(&painter.with_clip_rect(shown), (body, o), theme, lane);
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};

    use super::{GpuPictures, NoWgpu, fit};

    /// Without a wgpu render state, as under eframe's glow renderer, there are no pictures, as there are no lanes.
    #[test]
    fn glow_is_refused() {
        assert_eq!(GpuPictures::new(&egui::Context::default(), None).err(), Some(NoWgpu));
    }

    #[test]
    fn a_tall_picture_fits_a_wide_rect_by_its_height() {
        let r = fit(Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 100.0)), [90, 160]);
        assert_eq!((r.width(), r.height(), r.center().x), (56.25, 100.0, 200.0));
    }
}
