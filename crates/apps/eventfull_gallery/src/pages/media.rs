//! The media page (TL-107): a file played with sound.
//!
//! Open a file by its path or by dropping it on the window, play it through
//! `eventfull_player` over `eventfull_ffmpeg` and the sound device (`eventfull_audio_out`), see its frame in the frame
//! view and its thumbnails in the picture lane, and drive it from the timeline: Space, J, K and L, a click seeks, follow
//! keeps the playhead in view. The player owns time (`PlaySource::Host`); the timeline only shows it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{RichText, Sense, Ui, UiBuilder, vec2};
use eventfull_audio_out::{CpalOut, DeviceChoice, OutputSettings, opener};
use eventfull_ffmpeg::{DecodeThreads, SoundReader, VideoOptions, VideoReader, probe};
use eventfull_gpu::pictures::paint_picture_lane;
use eventfull_picture::HwDecode;
use eventfull_player::{AudioOut, Player, PlayerFrames, PlayerInput, PlayerSettings, VideoInput};
use eventfull_store::{Store, StoreOptions};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::frames::{FrameView, PictureLane, PictureLaneInput};
use eventfull_view::{
    Follow, IdleMode, LayoutOwned, NO_SPANS, Orientation, PlayClock, SystemPlayClock, TimeAxis, ViewState, Viewport, Window,
};

use super::ruler::view_orientation;
use super::viewer;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Media",
        group: "Assembly",
        element: "Media",
        order: 1000,
        story: Story {
            problem: "A recording comes with a real video file with sound, in whatever codec the camera used. The \
                      timeline has to decode it, play its sound in sync, and seek to any instant.",
            setup: "A file played with sound: eventfull_player over eventfull_ffmpeg and the sound device. The frame \
                    view shows the frame, the picture lane its thumbnails, and the timeline drives it.",
            try_it: "Type a file's path and press Open, or drop a file on the window. Press Space to play with sound, \
                     J, K and L for speed; click on the timeline to seek. Over the frame view the wheel zooms the picture, \
                     and F shows it fullscreen.",
            solution: "The player owns time while playing (the host player as source), and the timeline only shows it. \
                       Decoding runs on the player's threads, so the window keeps its frame rate.",
        },
        make: || Box::new(MediaPage::new()),
    }
}

/// The environment variable naming a file to open when the page is first shown.
pub const OPEN_ENV: &str = "EVENTFULL_GALLERY_MEDIA";
/// The window shown first, in seconds.
const WINDOW: FloatSecs = FloatSecs::of(10.0);
/// The picture lane's name for assistive tools and tests: the strip that seeks.
pub const LANE_LABEL: &str = "media lane";
/// The picture lane's thickness, points.
const LANE_PX: f32 = 54.0;
/// The share of the page's height the frame view takes.
const FRAME_VIEW_SHARE: f32 = 0.45;

/// An open file: its player, the view the player drives and the timeline over an empty store.
struct Session {
    path: PathBuf,
    player: Player,
    frames: PlayerFrames,
    view: ViewState,
    timeline: Option<Timeline>,
    store: Arc<Store>,
    extent: TickSpan,
    /// What the open found: the decoder, the sound, a missing device.
    notes: Vec<String>,
    _dir: tempfile::TempDir,
}

/// The page: a path field, the open file's player and what it shows.
pub struct MediaPage {
    path: String,
    /// A sound device given by a test; none opens the system's default for each file.
    out: Option<Arc<dyn AudioOut>>,
    /// The wall clock the player runs on until it hears the sound: the system's, or a test's.
    wall: Arc<dyn PlayClock>,
    session: Option<Session>,
    layout: LayoutOwned,
    frame_view: FrameView,
    lane: PictureLane,
    global: Option<Orientation>,
    /// A path to open on the next frame.
    pending: Option<PathBuf>,
    error: Option<String>,
}

impl MediaPage {
    fn new() -> Self {
        let pending = std::env::var_os(OPEN_ENV).map(PathBuf::from);
        let path = pending.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        Self {
            path,
            out: None,
            wall: Arc::new(SystemPlayClock::default()),
            session: None,
            layout: LayoutOwned::new("media"),
            frame_view: FrameView::new(),
            lane: PictureLane::default(),
            global: None,
            pending,
            error: None,
        }
    }

    /// A page that opens `path` on its first frame and plays through `out`, or through the system's default device when none is given.
    pub fn opening(path: &Path, out: Option<Arc<dyn AudioOut>>) -> Self {
        Self {
            out,
            path: path.display().to_string(),
            pending: Some(path.to_owned()),
            ..Self::new_empty()
        }
    }

    /// The page with its player on `wall`, not the system's clock: a test moves the wall itself.
    #[must_use]
    pub fn with_wall(self, wall: Arc<dyn PlayClock>) -> Self {
        Self { wall, ..self }
    }

    fn new_empty() -> Self {
        Self { pending: None, path: String::new(), ..Self::new() }
    }

    /// The open file's player, for a test to read the clock and the frame on screen.
    pub fn player(&mut self) -> Option<&mut Player> {
        self.session.as_mut().map(|s| &mut s.player)
    }

    /// The open file's view.
    pub fn view(&self) -> Option<&ViewState> {
        self.session.as_ref().map(|s| &s.view)
    }

    /// The last failure to open a file, or of the view.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        self.session = None;
        match Session::open(path, self.out.clone(), Arc::clone(&self.wall), ctx) {
            Ok(s) => {
                self.error = None;
                self.session = Some(s);
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    /// Lays out and paints the picture lane in `strip`, along the timeline's lanes as they were last frame.
    fn picture_lane(&mut self, ui: &Ui, g: &Globals, strip: egui::Rect, along: Option<egui::Rect>) {
        let (Some(s), Some(pictures)) = (self.session.as_ref(), g.pictures.as_ref()) else {
            return;
        };
        let o = self.layout.arrangement.orientation;
        let body = match (o, along) {
            (Orientation::Horizontal, Some(a)) => egui::Rect::from_x_y_ranges(a.x_range(), strip.y_range()),
            (Orientation::Vertical, Some(a)) => egui::Rect::from_x_y_ranges(strip.x_range(), a.y_range()),
            (_, None) => strip,
        };
        let len = match o {
            Orientation::Horizontal => body.width(),
            Orientation::Vertical => body.height(),
        };
        let Some(vp) = Viewport::new(f64::from(len)) else { return };
        let axis = match TimeAxis::new(s.view.clock(), s.view.window(), vp, NO_SPANS, IdleMode::Folded) {
            Ok(a) => a,
            Err(e) => return self.error = Some(e.to_string()),
        };
        let input = PictureLaneInput {
            clock: s.view.clock(),
            map: None,
            axis: &axis,
            orientation: o,
            thickness: LANE_PX,
            pixels_per_point: ui.ctx().pixels_per_point(),
            cursor: s.view.cursor(),
        };
        if let Err(e) = self.lane.layout(&s.frames, &input) {
            return self.error = Some(e.to_string());
        }
        paint_picture_lane(ui.painter(), body, o, &g.theme, &mut pictures.borrow_mut(), &self.lane);
        // the strip is the media's lane: a click or a drag on it puts the playhead there (the player seeks or scrubs)
        let lane = ui.interact(body, ui.scope_id().with("media-lane"), Sense::click_and_drag());
        lane.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, LANE_LABEL));
        if (lane.clicked() || lane.dragged())
            && let Some(p) = lane.interact_pointer_pos()
        {
            let along = match o {
                Orientation::Horizontal => p.x - body.left(),
                Orientation::Vertical => p.y - body.top(),
            };
            let ns = (axis.offset_at(f64::from(along)).get() * 1e9).round();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a rounded count of nanoseconds, clamped to the file below"
            )]
            let t = Tick(axis.anchor().tick.0.saturating_add(ns as i64));
            let (first, last) = (s.extent.start(), Tick(s.extent.end().0.saturating_sub(1)));
            if let Some(s) = self.session.as_mut() {
                s.view.set_cursor(Some(t.clamp(first, last)));
            }
        }
    }

    /// The path field and Open; a dropped file opens too.
    fn open_bar(&mut self, ui: &mut Ui) {
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(p) = dropped {
            self.path = p.display().to_string();
            self.pending = Some(p);
        }
        ui.horizontal(|ui| {
            ui.label("file");
            let path = egui::TextEdit::singleline(&mut self.path)
                .desired_width(ui.available_width() - 90.0)
                .hint_text("path to a video file, or drop one here");
            let field = eventfull_timeline::theme::field(ui, |ui| ui.add(path));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Open").clicked() || enter) && !self.path.trim().is_empty() {
                self.pending = Some(PathBuf::from(self.path.trim()));
            }
        });
    }
}

impl Session {
    fn open(path: &Path, out: Option<Arc<dyn AudioOut>>, wall: Arc<dyn PlayClock>, ctx: &egui::Context) -> Result<Self, String> {
        let mut notes = Vec::new();
        let info = probe(path).map_err(|e| e.to_string())?;
        let options = VideoOptions {
            device: HwDecode::Vaapi,
            fallback: HwDecode::Software,
            threads: DecodeThreads::ONE,
            ..VideoOptions::default()
        };
        let video = VideoReader::open(path, options).map_err(|e| e.to_string())?;
        let decode = video.info().decode;
        notes.push(format!("decoding on {decode:?}"));
        let thumbs = VideoReader::open(path, options).map_err(|e| e.to_string())?;
        let sound = if info.audio.is_some() {
            Some(SoundReader::open(path).map_err(|e| e.to_string())?)
        } else {
            notes.push("no sound in the file".to_owned());
            None
        };
        // a device given is a test's: only the PC's own is opened again
        let reopens = out.is_none();
        let out: Option<Arc<dyn AudioOut>> = match (out, sound.is_some()) {
            (given @ Some(_), _) => given,
            (None, true) => match CpalOut::open_default(OutputSettings::default()) {
                Ok(o) => Some(Arc::new(o)),
                Err(e) => {
                    notes.push(format!("no sound device: {e}"));
                    None
                }
            },
            (None, false) => None,
        };
        let clock = eventfull_samples::ns_clock().map_err(|e| e.to_string())?;
        let repaint_ctx = ctx.clone();
        let mut player = Player::new(PlayerInput {
            video: Some(VideoInput { video, thumbs: Some(thumbs), index: None, fast: None }),
            sound,
            out,
            wall,
            clock: clock.key(),
            extent: None,
            settings: PlayerSettings::default(),
            repaint: Some(Arc::new(move || repaint_ctx.request_repaint())),
        })
        .map_err(|e| e.to_string())?;
        if reopens {
            let device = opener(DeviceChoice::Default, OutputSettings::default());
            player.reopen_with(device).map_err(|e| e.to_string())?;
        }
        let extent = player.extent();
        let span_s = (extent.end().0 - extent.start().0) as f64 / 1e9;
        let window = Window::new(
            AxisAnchor::new(clock.key(), extent.start()),
            FloatSecs::of(0.0),
            FloatSecs::of(WINDOW.get().min(span_s.max(0.001))),
        )
        .map_err(|e| e.to_string())?;
        let mut view = ViewState::new(clock, window).map_err(|e| e.to_string())?;
        view.set_cursor(Some(extent.start()));
        view.set_following(true).map_err(|e| e.to_string())?;
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let store = Store::open(&dir.path().join("media.project"), StoreOptions::deterministic()).map_err(|e| e.to_string())?;
        Ok(Self {
            path: path.to_owned(),
            frames: player.frames().ok_or("the player has no video")?,
            player,
            view,
            timeline: None,
            store: Arc::new(store),
            extent,
            notes,
            _dir: dir,
        })
    }
}

fn time_of(t: Tick) -> FloatSecs {
    FloatSecs::of(t.0 as f64 / 1e9)
}

/// J, K, L, mute and follow: the keys do the same in the timeline.
fn controls(ui: &mut Ui, theme: &eventfull_timeline::theme::Theme, s: &mut Session) {
    ui.label(
        RichText::new(super::transport::keys_hint(ui.ctx(), false, "click: seek · Ctrl+drag: scrub, leaves follow"))
            .font(theme.ui_font())
            .color(theme.colors.ink2),
    );
    ui.horizontal(|ui| {
        let t = s.view.transport_mut();
        if ui.button("J ◀").clicked() {
            t.reverse();
        }
        if ui.button("K ⏸").clicked() {
            t.pause();
        }
        if ui.button("L ▶").clicked() {
            t.forward();
        }
        ui.separator();
        let mut muted = s.player.is_muted();
        if ui.checkbox(&mut muted, "mute").changed() {
            s.player.set_muted(muted);
        }
        ui.separator();
        // on while follow holds the view: a let-go view shows it off, and a click takes the view back
        let mut following = s.view.transport().holds();
        if ui.checkbox(&mut following, "follow").changed()
            && let Err(e) = s.view.set_following(following)
        {
            ui.label(format!("follow: {e}"));
        }
        let t = s.view.transport_mut();
        let mut follow = t.follow();
        ui.radio_value(&mut follow, Follow::Page, "pages");
        ui.radio_value(&mut follow, Follow::Place, "at the handle");
        t.set_follow(follow);
    });
    let state = s
        .view
        .transport()
        .playing()
        .map_or_else(|| "paused".to_owned(), |sp| format!("playing {}×", sp.times()));
    let at = s.view.cursor().map_or_else(|| "-".to_owned(), |c| format!("{:.3} s", time_of(c).get()));
    let clock = if s.player.on_sound_clock() { "sound clock" } else { "wall clock" };
    let shown = s.player.on_screen().map_or_else(|| "-".to_owned(), |f| f.ordinal.to_string());
    let line = format!(
        "{state} · at {at} of {:.3} s · {clock} · frame {shown} · {} · {}",
        time_of(s.extent.end()).get(),
        s.path.display(),
        s.notes.join(" · ")
    );
    ui.label(RichText::new(line).font(theme.ui_font()).color(theme.colors.ink2));
    if let Some(f) = s.player.sound_fault() {
        ui.label(RichText::new(format!("sound stopped: {}", f.message)).color(theme.colors.error));
    }
    if let Some(f) = s.player.reader_fault() {
        ui.label(RichText::new(f.to_string()).color(theme.colors.error));
    }
}

impl Page for MediaPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.open_bar(ui);
        if let Some(p) = self.pending.take() {
            self.open(ui.ctx(), &p);
        }
        if g.pictures.is_none() {
            ui.label(RichText::new("Video frames draw with wgpu: run the gallery on eframe's wgpu renderer.").color(g.theme.colors.error));
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let Some(session) = self.session.as_mut() else {
            ui.label("Type a path and press Open, or drop a video file on the window. It plays with sound.");
            return;
        };
        if let Err(e) = session.player.drive(&mut session.view) {
            self.error = Some(e.to_string());
        }
        if session.view.transport().playing().is_some() {
            ui.ctx().request_repaint();
        }
        viewer::keys(ui, &mut session.view);
        controls(ui, &g.theme, session);
        let timeline = session
            .timeline
            .get_or_insert_with(|| Timeline::new(Arc::clone(&session.store), ui.ctx(), &session.view));
        let area = ui.available_rect_before_wrap();
        let (top, rest) = area.split_top_bottom_at_y(area.top() + (area.height() * FRAME_VIEW_SHARE).round());
        let rest = rest.with_min_y(rest.min.y + 4.0);
        let (strip, lanes) = match self.layout.arrangement.orientation {
            Orientation::Horizontal => rest.split_top_bottom_at_y(rest.top() + LANE_PX),
            Orientation::Vertical => rest.split_left_right_at_x(rest.left() + LANE_PX * 16.0 / 9.0),
        };
        ui.allocate_rect(area, Sense::hover());
        let name = session.path.file_name().map_or_else(|| "media".to_owned(), |n| n.to_string_lossy().into_owned());
        let frame = Frame {
            title: &name,
            clock_name: "media · 1 ns",
            markers: &[],
            run: Some(session.extent),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(lanes));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        let shown = timeline.show(&mut child, lanes, &g.theme, &mut session.view, &mut self.layout, &frame, provider);
        let along = timeline.bodies_rect();
        match shown {
            Ok(_) => {}
            Err(e) => self.error = Some(e.to_string()),
        }
        if let Some(pictures) = g.pictures.as_ref() {
            self.frame_view.update(&session.frames, session.view.cursor());
            let fv = top.shrink2(vec2(0.0, 2.0));
            viewer::show(ui, fv, &g.theme, &mut pictures.borrow_mut(), &mut self.frame_view, &mut session.view);
        }
        self.picture_lane(ui, g, strip, along);
    }
}
