//! Turned 3D models drawn small and in bulk (TL-390): the icons of orientation lanes and the model in the card over one.
//!
//! Each picture is a cell of a page of ve_view3d's, a texture of 1024 pixels a side. A cell keeps its picture by its
//! model, its turn and its size in pixels, so a frame draws only what turned: a frame at rest and one that pans draw and
//! upload nothing. What is new goes to the GPU in one pass per page and model, and a model's triangles once.
//!
//! The pages take [MODEL_BYTES_MAX] at most. A frame that needs more shows the axes for the rest. A page none of whose
//! cells was shown for [PASSES_KEPT] passes is let go, and so is the room drawing takes, 38 MB, when nothing was drawn for as long.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use egui::{Color32, Rect, Shape, ViewportId, vec2};
use egui_wgpu::RenderState;
use eventfull_core::TrackId;
use eventfull_orientation::Turn;
use eventfull_timeline::models::{ModelAsk, ModelProvider};
use eventfull_view::icons::MODEL_EYE;
use ve_view3d::glam::{Quat, Vec3};
use ve_view3d::{Camera, Cell, CellLook, CellPage, Cells, Model, Projection, Stats, looking_from, shapes};

/// The most bytes the kept pictures take on the GPU: 16 pages.
pub const MODEL_BYTES_MAX: u64 = 64 << 20;
/// The bytes of a page: 1024 by 1024 pixels of 4 bytes.
const PAGE_BYTES: u64 = 4 << 20;
/// The most pages kept.
const PAGES_MAX: u64 = MODEL_BYTES_MAX / PAGE_BYTES;
/// The passes a page is kept that none shows.
const PASSES_KEPT: u64 = 240;
/// A cell's side is a multiple of this, in pixels: a lane made thicker takes new pictures every few points only.
const SIDE_STEP_PX: u32 = 8;
/// The smallest and the largest side of a cell, in pixels.
const SIDE_PX: (u32, u32) = (16, 512);

/// Why a model is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRefused {
    /// It has no triangle and no line.
    Empty,
    /// A mesh does not hold together: which one, and what is wrong with it.
    Mesh(usize, Vec<String>),
    /// A point of it is not a finite number.
    NotFinite,
}

impl fmt::Display for ModelRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the model has no triangles and no lines"),
            Self::Mesh(k, problems) => write!(f, "mesh {k} of the model: {}", problems.join(", ")),
            Self::NotFinite => f.write_str("a point of the model is not a finite number"),
        }
    }
}

impl std::error::Error for ModelRefused {}

/// Whether `model` can be drawn.
fn check(model: &Model) -> Result<(), ModelRefused> {
    let scene = model.scene();
    let has_line = scene.lines.iter().flat_map(|l| &l.polylines).any(|p| p.len() > 1);
    if scene.triangle_count() == 0 && !has_line {
        return Err(ModelRefused::Empty);
    }
    for (k, mesh) in scene.meshes.iter().enumerate() {
        let problems = mesh.problems();
        if !problems.is_empty() {
            return Err(ModelRefused::Mesh(k, problems));
        }
    }
    let points = scene.meshes.iter().flat_map(|m| m.positions.iter().chain(&m.normals));
    let ends = scene.lines.iter().flat_map(|l| l.polylines.iter().flatten());
    if points.chain(ends).all(|p| p.is_finite()) {
        Ok(())
    } else {
        Err(ModelRefused::NotFinite)
    }
}

/// What a cell shows: a model by its number, turned, in a cell of so many pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shown {
    model: u64,
    turn: [u32; 4],
    side: u32,
}

/// Where a picture is: its page's number and its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    page: u64,
    slot: u32,
}

/// A cell of a page: what it shows and the pass it was last asked for in.
#[derive(Debug, Clone, Copy)]
struct Slot {
    shown: Shown,
    used: u64,
}

struct Page {
    number: u64,
    cells: CellPage,
    /// The cells drawn so far, from the first.
    slots: Vec<Slot>,
    /// Where the search for a cell to draw again goes on.
    hand: usize,
    used: u64,
}

impl Page {
    /// A cell no shape of this pass or the last one shows; none where all are shown.
    fn free(&mut self, now: u64) -> Option<usize> {
        for _ in 0..self.slots.len() {
            let at = self.hand;
            self.hand = (at + 1) % self.slots.len();
            if self.slots.get(at).is_some_and(|s| s.used + 1 < now) {
                return Some(at);
            }
        }
        None
    }
}

/// A picture to draw.
#[derive(Debug, Clone, Copy)]
struct Queued {
    page: u64,
    slot: u32,
    model: u64,
    cell: Cell,
}

/// The number of the model a name without one shows.
const DEFAULT: u64 = 0;

/// The models of an app and their pictures on one graphics device: the [ModelProvider] of [GpuLanes](crate::GpuLanes).
pub(crate) struct Models {
    ctx: egui::Context,
    render_state: RenderState,
    /// Set up when the first model is asked for.
    cells: Option<Cells>,
    default: Model,
    named: BTreeMap<String, (u64, Model)>,
    /// Those of one track, taken before its name's.
    tracked: BTreeMap<TrackId, (u64, Model)>,
    /// The number the next model or page takes.
    next: u64,
    pages: Vec<Page>,
    places: HashMap<Shown, Place>,
    queue: Vec<Queued>,
    /// The cells of one page and model of the queue, kept for their room.
    batch: Vec<Cell>,
    /// Counts the passes of every window that shows models.
    now: u64,
    pass: Option<(ViewportId, u64)>,
    /// The pass something was last drawn in; none once the room for drawing is let go.
    drawn: Option<u64>,
}

impl Models {
    pub(crate) fn new(ctx: &egui::Context, render_state: &RenderState) -> Self {
        Self {
            ctx: ctx.clone(),
            render_state: render_state.clone(),
            cells: None,
            default: Model::new(shapes::orientation()),
            named: BTreeMap::new(),
            tracked: BTreeMap::new(),
            next: DEFAULT + 1,
            pages: Vec::new(),
            places: HashMap::new(),
            queue: Vec::new(),
            batch: Vec::new(),
            now: 0,
            pass: None,
            drawn: None,
        }
    }

    /// Shows `model` for `name` from now on; None shows the default one again.
    pub(crate) fn set(&mut self, name: &str, model: Option<Model>) -> Result<(), ModelRefused> {
        let Some(model) = model else {
            self.named.remove(name);
            return Ok(());
        };
        check(&model)?;
        let number = self.take_number();
        self.named.insert(name.to_owned(), (number, model));
        Ok(())
    }

    /// Shows `model` for `track` from now on, whatever its name; None shows its name's again.
    pub(crate) fn set_track(&mut self, track: TrackId, model: Option<Model>) -> Result<(), ModelRefused> {
        let Some(model) = model else {
            self.tracked.remove(&track);
            return Ok(());
        };
        check(&model)?;
        let number = self.take_number();
        self.tracked.insert(track, (number, model));
        Ok(())
    }

    pub(crate) fn stats(&self) -> Stats {
        self.cells.as_ref().map(Cells::stats).unwrap_or_default()
    }

    /// The bytes the kept pictures take.
    pub(crate) fn bytes(&self) -> u64 {
        self.pages.len() as u64 * PAGE_BYTES
    }

    fn take_number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;
        number
    }

    /// Notes the pass of the window drawn in, and lets go of what no pass showed for long.
    fn start_pass(&mut self) {
        let pass = (self.ctx.viewport_id(), self.ctx.cumulative_pass_nr());
        if self.pass == Some(pass) {
            return;
        }
        self.pass = Some(pass);
        self.now += 1;
        let now = self.now;
        let old = |used: u64| used + PASSES_KEPT < now;
        if self.pages.iter().any(|p| old(p.used)) {
            self.pages.retain(|p| !old(p.used));
            let pages = &self.pages;
            self.places.retain(|_, at| pages.iter().any(|p| p.number == at.page));
            self.queue.retain(|q| pages.iter().any(|p| p.number == q.page));
        }
        if self.drawn.is_some_and(old) {
            self.drawn = None;
            if let Some(cells) = &mut self.cells {
                cells.trim();
            }
        }
    }

    /// The cell that shows `shown`, marked as used by this pass, and whether it does so already. None where all the pages are full.
    fn place(&mut self, shown: Shown) -> Option<(Place, bool)> {
        let now = self.now;
        if let Some(at) = self.places.get(&shown).copied() {
            let page = self.pages.iter_mut().find(|p| p.number == at.page)?;
            page.used = now;
            page.slots.get_mut(at.slot as usize)?.used = now;
            return Some((at, true));
        }
        let of_side = |p: &&mut Page| p.cells.cell_side() == shown.side;
        for page in self.pages.iter_mut().filter(of_side) {
            let slot = Slot { shown, used: now };
            let index = if page.slots.len() < page.cells.slots() as usize {
                page.slots.push(slot);
                page.slots.len() - 1
            } else if let Some(index) = page.free(now) {
                let before = page.slots.get_mut(index).map(|s| std::mem::replace(s, slot));
                before.map(|s| self.places.remove(&s.shown));
                index
            } else {
                continue;
            };
            page.used = now;
            let at = Place { page: page.number, slot: u32::try_from(index).ok()? };
            // a picture asked for in a pass that ended before it was drawn
            self.queue.retain(|q| (q.page, q.slot) != (at.page, at.slot));
            self.places.insert(shown, at);
            return Some((at, false));
        }
        if self.pages.len() as u64 >= PAGES_MAX {
            // one of another size that this pass and the last one did not show
            let unused = self.pages.iter().position(|p| p.used + 1 < now)?;
            let gone = self.pages.swap_remove(unused).number;
            self.places.retain(|_, at| at.page != gone);
            self.queue.retain(|q| q.page != gone);
        }
        let number = self.take_number();
        let cells = self.cells.get_or_insert_with(|| Cells::new(&self.render_state));
        self.pages.push(Page {
            number,
            cells: cells.page(shown.side),
            slots: vec![Slot { shown, used: now }],
            hand: 0,
            used: now,
        });
        let at = Place { page: number, slot: 0 };
        self.places.insert(shown, at);
        Some((at, false))
    }
}

/// The side of the cell a picture `points` long is drawn in at `pixels_per_point`.
fn cell_side(points: f32, pixels_per_point: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float to an integer saturates"
    )]
    let pixels = (points * pixels_per_point).ceil() as u32;
    pixels.clamp(SIDE_PX.0, SIDE_PX.1).next_multiple_of(SIDE_STEP_PX)
}

/// The turn as ve_view3d takes it, the one of its two signs with `w` above zero.
fn quat(turn: Turn) -> Quat {
    #[expect(clippy::cast_possible_truncation, reason = "a picture's turn needs no more digits")]
    let [w, x, y, z] = turn.parts().map(|v| v as f32);
    // no zero with a sign, so equal turns have equal bits
    let sign = if w < 0.0 { -1.0 } else { 1.0 };
    let [w, x, y, z] = [w, x, y, z].map(|v| v * sign + 0.0);
    Quat::from_xyzw(x, y, z, w)
}

/// Looks at a model as the axes are looked at.
fn camera() -> Camera {
    #[expect(clippy::cast_possible_truncation, reason = "a direction")]
    let [x, y, z] = MODEL_EYE.map(|v| v as f32);
    Camera {
        rotation: looking_from(Vec3::new(x, y, z), Vec3::Z),
        projection: Projection::Orthographic,
        ..Camera::default()
    }
}

impl ModelProvider for Models {
    fn model(&mut self, ask: &ModelAsk<'_>) -> Option<Shape> {
        self.start_pass();
        let own = self.tracked.get(&ask.track).or_else(|| self.named.get(ask.name));
        let model = own.map_or(DEFAULT, |(number, _)| *number);
        let turn = quat(ask.turn);
        let points = ask.rect.width().min(ask.rect.height());
        if !(turn.is_finite() && points > 0.0 && points.is_finite()) {
            return None;
        }
        let side = cell_side(points, self.ctx.pixels_per_point());
        let shown = Shown { model, turn: turn.to_array().map(f32::to_bits), side };
        let (at, is_drawn) = self.place(shown)?;
        if !is_drawn {
            self.queue.push(Queued {
                page: at.page,
                slot: at.slot,
                model,
                cell: Cell::new(at.slot, turn),
            });
        }
        let page = self.pages.iter_mut().find(|p| p.number == at.page)?;
        let texture = page.cells.texture_in(&self.render_state)?;
        let rect = Rect::from_center_size(ask.rect.center(), vec2(points, points));
        // spirit-level: allow(ui-colour-literal) white is no tint: the picture keeps its own colours
        let shape = egui::epaint::RectShape::filled(rect, 0.0, Color32::WHITE).with_texture(texture, page.cells.uv(at.slot));
        Some(shape.into())
    }

    fn draw(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let _marked = logweaver_marks::span!(Level::Debug, "gpu.models.draw");
        let Some(cells) = &mut self.cells else { return };
        self.queue.sort_unstable_by_key(|q| (q.page, q.model));
        let look = CellLook { camera: camera(), pixels_per_point: self.ctx.pixels_per_point() };
        for of_one in self.queue.chunk_by(|a, b| (a.page, a.model) == (b.page, b.model)) {
            let Some(first) = of_one.first() else { continue };
            let Some(page) = self.pages.iter().find(|p| p.number == first.page) else {
                continue;
            };
            let own = self.named.values().chain(self.tracked.values()).find(|(number, _)| *number == first.model);
            let model = own.map_or(&self.default, |(_, model)| model);
            self.batch.clear();
            self.batch.extend(of_one.iter().map(|q| q.cell));
            cells
                .draw(&page.cells, model, &look, &self.batch)
                .expect("a cell the page has, on the device both were made on");
        }
        self.queue.clear();
        self.drawn = Some(self.now);
    }
}
