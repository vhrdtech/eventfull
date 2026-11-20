//! The gallery's frame: the switches, the page list, and the chosen page.

use egui::{CentralPanel, Context, Frame, Panel, RichText, Ui};
use eventfull_timeline::theme::{self, Mode, Theme};
use serde::{Deserialize, Serialize};
use ve_basics::{build_info, build_info_label};

use crate::frames::{self, FrameTimes};
use crate::registry::{FrameReport, Page, PageEntry, PerfRun, entries};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::ProducerOwned;
use eventfull_selfperf::host::{Host, SystemHost};
use eventfull_selfperf::{LaneCost, SelfPerf};
use eventfull_time::Tick;
use ww_version::{FullVersionOwned, VersionOwned};

/// Light or dark, as the theme switch shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// The light tokens.
    #[default]
    Light,
    /// The dark tokens.
    Dark,
}

impl ThemeChoice {
    /// Both values, in the switch's order.
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    fn mode(self) -> Mode {
        match self {
            Self::Light => Mode::Light,
            Self::Dark => Mode::Dark,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Which way time runs on a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Orientation {
    /// Time runs left to right.
    #[default]
    Horizontal,
    /// Time runs top to bottom.
    Vertical,
}

impl Orientation {
    /// Both values, in the switch's order.
    pub const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];

    fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
        }
    }
}

/// The UI zoom: a factor on the display's native pixels per point (egui's zoom factor), so 100 % is what the
/// display asks for at every native scale.
///
/// Kept between runs as its percentage; a saved value not in [Scale::ALL] reads back as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scale {
    /// The display's native pixels per point.
    #[default]
    Z100,
    /// 1.25 times native.
    Z125,
    /// 1.5 times native.
    Z150,
    /// 2 times native.
    Z200,
}

impl Scale {
    /// Every value, in the switch's order.
    pub const ALL: [Self; 4] = [Self::Z100, Self::Z125, Self::Z150, Self::Z200];

    /// The zoom in percent of native.
    pub fn percent(self) -> u16 {
        match self {
            Self::Z100 => 100,
            Self::Z125 => 125,
            Self::Z150 => 150,
            Self::Z200 => 200,
        }
    }

    /// egui's zoom factor: pixels per point over the display's native pixels per point.
    pub fn zoom_factor(self) -> f32 {
        f32::from(self.percent()) / 100.0
    }

    /// The value of `percent`; none when the switch does not offer it.
    pub fn from_percent(percent: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.percent() == percent)
    }

    fn label(self) -> String {
        format!("{} %", self.percent())
    }
}

impl Serialize for Scale {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u16(self.percent())
    }
}

impl<'de> Deserialize<'de> for Scale {
    /// A percentage of [Scale::ALL]; anything else, a number off the set or an older form such as `Native`, is the
    /// default.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Percent(u16),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Percent(p) => Self::from_percent(p).unwrap_or_default(),
            Saved::Other(_) => Self::default(),
        })
    }
}

/// The gallery's switches and the chosen page: what the binary keeps between runs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The chosen page's name; an unknown name shows the first page.
    pub page: String,
    /// Light or dark.
    pub theme: ThemeChoice,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The UI zoom, relative to the display's native scale.
    pub scale: Scale,
    /// Repaint every frame, so the frame-time readout shows the full frame rate.
    pub continuous: bool,
    /// Record the gallery's own performance as tracks, shown under the Live page's stream; off by default.
    pub self_perf: bool,
    /// The run root the self-performance runs go to, a run each time the switch goes on; none: the system's temporary
    /// folder's `eventfull-gallery-selfperf`. Nothing removes them.
    pub self_perf_root: Option<PathBuf>,
}

impl Settings {
    /// Where the self-performance runs go.
    pub fn self_perf_root(&self) -> PathBuf {
        self.self_perf_root
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("eventfull-gallery-selfperf"))
    }

    /// The settings saved in `storage` under eframe's app key; the defaults when there are none or they do not read.
    pub fn restore(storage: Option<&dyn eframe::Storage>) -> Self {
        storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default()
    }
}

/// The margin around the chosen page, in points.
const PAGE_MARGIN_PX: f32 = 12.0;
/// The space before a group of the page list and between a page's parts, in points.
pub(crate) const GAP_PX: f32 = 6.0;
/// The space between a page's blocks, in points.
pub(crate) const GAP_WIDE_PX: f32 = 10.0;

/// The switches as a page sees them, and the host it reads the time from.
#[derive(Debug, Clone)]
pub struct Globals {
    /// The theme to paint with.
    pub theme: Theme,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The host clock's tick at the frame's start.
    pub now: Tick,
    /// The host, for times within the frame.
    pub host: Arc<dyn Host>,
}

/// One registered page and, once shown, its state.
struct Slot {
    entry: &'static PageEntry,
    page: Option<Box<dyn Page>>,
}

/// The gallery: switches on top, pages on the left, the chosen page in the middle.
pub struct Gallery {
    settings: Settings,
    slots: Vec<Slot>,
    /// The frame interval and CPU time readout.
    frames: FrameTimes,
    /// The self-performance recorder while [Settings::self_perf] is on.
    perf: SelfPerfState,
    /// Where time, memory and the store's read times are read.
    host: Arc<dyn Host>,
}

/// The self-performance recorder, and the size of its runs.
#[derive(Debug, Default)]
struct SelfPerfState {
    on: Option<SelfPerf>,
    /// The runs in the root besides the one recorded, as found when it started.
    others: Found,
    /// The run recorded, as found at its last flush, and that flush's count.
    run_found: (Found, u64),
    /// Why recording stopped, shown until the switch is turned on again.
    error: Option<String>,
}

impl SelfPerfState {
    /// Starts or stops recording to follow `wanted`, a run under `root` read from `host`.
    fn follow(&mut self, wanted: bool, root: &Path, host: &Arc<dyn Host>) {
        match (wanted, self.on.is_some()) {
            (true, false) if self.error.is_none() => match start_self_perf(root, host) {
                Ok(perf) => {
                    self.others = folder_bytes(root);
                    self.run_found = (Found::default(), 0);
                    self.on = Some(perf);
                }
                Err(e) => self.error = Some(e),
            },
            (false, true) => self.stop(),
            (false, false) => self.error = None,
            _ => {}
        }
    }

    /// Closes the run; its folder stays.
    fn stop(&mut self) {
        if let Some(mut perf) = self.on.take()
            && let Err(e) = perf.close()
        {
            self.error = Some(e.to_string());
        }
    }

    /// The run as a page reads it.
    fn run(&self) -> Option<PerfRun> {
        let perf = self.on.as_ref()?;
        let c = perf.counts();
        Some(PerfRun {
            chain: perf.run_dir()?.events(),
            flushes: c.flushes,
            cut_points: c.cut_points,
            refused_frames: c.refused_frames,
        })
    }

    /// Records one frame; a refusal stops recording. The run's size is found again after each flush.
    fn frame(&mut self, f: &eventfull_selfperf::Frame<'_>) {
        let Some(perf) = self.on.as_mut() else { return };
        if let Err(e) = perf.frame(f) {
            self.error = Some(e.to_string());
            self.stop();
            return;
        }
        let flushes = perf.counts().flushes;
        if flushes != self.run_found.1
            && let Some(dir) = perf.run_dir()
        {
            self.run_found = (folder_bytes(dir.path()), flushes);
        }
    }

    /// "run 1.2 MB · all runs 15.3 MB in /tmp/eventfull-gallery-selfperf", with what could not be read.
    fn size(&self, root: &Path) -> String {
        let mb = |b: u64| b as f64 / 1e6;
        let run = if self.on.is_some() {
            format!("run {:.1} MB · ", mb(self.run_found.0.bytes))
        } else {
            String::new()
        };
        let unread = self.others.unread + self.run_found.0.unread;
        let unread = if unread > 0 {
            format!(", {unread} entries unread")
        } else {
            String::new()
        };
        format!(
            "{run}all runs {:.1} MB{unread} in {}",
            mb(self.others.bytes + self.run_found.0.bytes),
            root.display()
        )
    }
}

/// What a walk of a folder found: bytes of its files, and entries it could not read.
#[derive(Debug, Clone, Copy, Default)]
struct Found {
    bytes: u64,
    unread: u64,
}

/// The files under `dir`, a few levels deep (a run root, its runs, their chains).
fn folder_bytes(dir: &Path) -> Found {
    /// A run root holds runs, which hold chain folders of pieces.
    const DEPTH_MAX: u32 = 3;
    fn walk(dir: &Path, depth: u32, found: &mut Found) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            found.unread += 1;
            return;
        };
        for e in entries {
            match e.and_then(|e| Ok((e.metadata()?, e.path()))) {
                Ok((m, path)) if m.is_dir() && depth < DEPTH_MAX => walk(&path, depth + 1, found),
                Ok((m, _)) if m.is_file() => found.bytes += m.len(),
                Ok(_) => {}
                Err(_) => found.unread += 1,
            }
        }
    }
    let mut found = Found::default();
    if dir.exists() {
        walk(dir, 0, &mut found);
    }
    found
}

/// A recorder at the default settings, on, in a new run under `root`.
fn start_self_perf(root: &Path, host: &Arc<dyn Host>) -> Result<SelfPerf, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let b = build_info!();
    let number = |n: &str| n.parse().expect("cargo's version numbers are numbers");
    let version = VersionOwned::new(
        number(env!("CARGO_PKG_VERSION_MAJOR")),
        number(env!("CARGO_PKG_VERSION_MINOR")),
        number(env!("CARGO_PKG_VERSION_PATCH")),
    );
    let producer = ProducerOwned {
        id: "eventfull-gallery".into(),
        version: FullVersionOwned::new(b.name.into(), version),
        git_sha: b.git_sha.into(),
    };
    let settings = eventfull_selfperf::Settings { enabled: true, ..eventfull_selfperf::Settings::default() };
    SelfPerf::create(root, producer, &settings, Arc::clone(host)).map_err(|e| e.to_string())
}

impl Gallery {
    /// A gallery showing `settings` on the system's clock.
    pub fn new(settings: Settings) -> Self {
        Self::with_host(settings, Arc::new(SystemHost::new()))
    }

    /// A gallery showing `settings`, reading the time from `host`.
    pub fn with_host(settings: Settings, host: Arc<dyn Host>) -> Self {
        let slots = entries().into_iter().map(|entry| Slot { entry, page: None }).collect();
        Self {
            settings,
            slots,
            frames: FrameTimes::default(),
            perf: SelfPerfState::default(),
            host,
        }
    }

    /// The switches and the chosen page.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The switches and the chosen page, to change them.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// The name of the page shown; none when no page is registered.
    pub fn shown(&self) -> Option<&'static str> {
        self.chosen().and_then(|i| self.slots.get(i)).map(|s| s.entry.name)
    }

    fn chosen(&self) -> Option<usize> {
        let named = self.slots.iter().position(|s| s.entry.name == self.settings.page);
        named.or(if self.slots.is_empty() { None } else { Some(0) })
    }

    /// Draws the gallery into the whole of `ui`. `cpu_s` is the host's time spent on the previous frame, if it
    /// measures one (eframe's `cpu_usage`).
    pub fn ui(&mut self, ui: &mut Ui, cpu_s: Option<f32>) {
        let start = self.host.now();
        let root = self.settings.self_perf_root();
        self.perf.follow(self.settings.self_perf, &root, &self.host);
        let report = self.pages(ui, cpu_s, start);
        let f = eventfull_selfperf::Frame {
            start,
            end: self.host.now(),
            continuous: self.settings.continuous || self.shown() == Some("Live"),
            layout_ns: report.layout_ns,
            caches_bytes: report.caches_bytes,
            group_sums_bytes: report.group_sums_bytes,
            ingested_items: report.ingested_items,
            slowest_lane: report.slowest_lane.map(|(name, ns)| LaneCost { name, ns }),
        };
        self.perf.frame(&f);
    }

    /// Whether the gallery records its own performance now.
    pub fn records_self_perf(&self) -> bool {
        self.perf.on.is_some()
    }

    /// The self-performance run's shared chain folder while it records.
    pub fn self_perf_chain(&self) -> Option<PathBuf> {
        self.perf.run().map(|r| r.chain)
    }

    /// What the switch shows of the runs' size and place.
    pub fn self_perf_size(&self) -> String {
        self.perf.size(&self.settings.self_perf_root())
    }

    /// Why recording stopped, until the switch goes on again.
    pub fn self_perf_error(&self) -> Option<&str> {
        self.perf.error.as_deref()
    }

    /// Seals the self-performance run's open chunks now, where a page reading it sees them at its next frame.
    pub fn flush_self_perf(&mut self) {
        if let Some(perf) = self.perf.on.as_mut()
            && let Err(e) = perf.flush()
        {
            self.perf.error = Some(e.to_string());
            self.perf.stop();
        }
    }

    /// Closes the self-performance run, when one is recorded; its folder stays.
    pub fn close(&mut self) {
        self.perf.stop();
    }

    /// The switches, the page list and the chosen page; what the chosen page reported.
    fn pages(&mut self, ui: &mut Ui, cpu_s: Option<f32>, now: Tick) -> FrameReport {
        let ctx = ui.ctx().clone();
        self.apply_scale(&ctx);
        let egui_theme = match self.settings.theme {
            ThemeChoice::Light => egui::Theme::Light,
            ThemeChoice::Dark => egui::Theme::Dark,
        };
        if ctx.theme() != egui_theme {
            ctx.set_theme(egui_theme);
        }
        let (now_s, interval_s) = ctx.input(|i| (i.time, i.unstable_dt));
        self.frames.push(now_s, interval_s, cpu_s);
        if self.settings.continuous {
            ctx.request_repaint();
        }
        let fonts_bound = theme::install_fonts(&ctx);
        let g = Globals {
            theme: Theme::of(self.settings.theme.mode()),
            orientation: self.settings.orientation,
            now,
            host: Arc::clone(&self.host),
        };

        Panel::top("gallery-switches").show(ui, |ui| self.switches(ui));
        Panel::left("gallery-pages").resizable(true).default_size(170.0).show(ui, |ui| self.list(ui));
        let chosen = self.chosen();
        let run = self.perf.run();
        let mut report = FrameReport::default();
        // spirit-level: allow(egui-panel-api) egui 0.36: `show` takes the Ui, `show_inside` is its deprecated name
        CentralPanel::default()
            .frame(Frame::new().fill(g.theme.colors.bg).inner_margin(PAGE_MARGIN_PX))
            .show(ui, |ui| {
                // text in the theme's fonts panics in egui until they are bound, from the second frame on
                if !fonts_bound {
                    return;
                }
                let Some(slot) = chosen.and_then(|i| self.slots.get_mut(i)) else {
                    ui.label("No page is registered.");
                    return;
                };
                let page = slot.page.get_or_insert_with(slot.entry.make);
                page.self_perf(run.as_ref());
                page.ui(ui, &g);
                report = page.report();
            });
        report
    }

    /// Keeps egui's zoom factor on the switch. It is relative to the native pixels per point, so a native scale
    /// that changes (a Wayland display reports its own after the first frames) needs nothing redone. A zoom that
    /// differs (the first frame, a zoom egui restored from its own memory, a click) applies from the next pass, so
    /// this pass is discarded: the frame painted already has the chosen zoom. Keyboard zoom is off, the switch is the
    /// only zoom.
    fn apply_scale(&self, ctx: &Context) {
        let zoom = self.settings.scale.zoom_factor();
        if ctx.options(|o| o.zoom_with_keyboard) {
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
        }
        if ctx.zoom_factor() != zoom {
            ctx.set_zoom_factor(zoom);
            ctx.request_discard("the gallery's zoom changed");
        }
    }

    fn switches(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            build_info_label(ui, &build_info!());
            ui.separator();
            let s = &mut self.settings;
            for t in ThemeChoice::ALL {
                ui.selectable_value(&mut s.theme, t, t.label());
            }
            ui.separator();
            for o in Orientation::ALL {
                ui.selectable_value(&mut s.orientation, o, o.label());
            }
            ui.separator();
            ui.label("Zoom");
            let native = ui.ctx().native_pixels_per_point().unwrap_or(1.0);
            for sc in Scale::ALL {
                let ppp = native * sc.zoom_factor();
                ui.selectable_value(&mut s.scale, sc, sc.label())
                    .on_hover_text(format!("{} of the display's native scale: {ppp:.2} pixels per point", sc.label()));
            }
            let ppp = ui.ctx().pixels_per_point();
            ui.label(RichText::new(format!("{ppp:.2} px/pt")).monospace())
                .on_hover_text(format!("Pixels per point now; the display's native scale is {native:.2}"));
            ui.separator();
            ui.checkbox(&mut s.continuous, "Repaint continuously")
                .on_hover_text("Repaint every frame, so the frame times show the full frame rate");
            ui.checkbox(&mut s.self_perf, "Self-performance").on_hover_text(
                "Record the gallery's frame times, store time, memory and ingest rate as tracks, a run each time it goes on; the Live page shows them under its stream. Nothing removes the runs.",
            );
            ui.label(RichText::new(self.perf.size(&s.self_perf_root())).monospace())
                .on_hover_text("The self-performance runs' size and folder (the setting self_perf_root)");
            if let Some(e) = &self.perf.error {
                ui.label(RichText::new(format!("self-performance stopped: {e}")).monospace());
            }
            ui.separator();
            frames::readout(ui, &self.frames);
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        let chosen = self.chosen();
        let mut group = None;
        for (i, slot) in self.slots.iter().enumerate() {
            if group != Some(slot.entry.group) {
                group = Some(slot.entry.group);
                ui.add_space(GAP_PX);
                ui.label(RichText::new(slot.entry.group).strong());
            }
            if ui.selectable_label(chosen == Some(i), slot.entry.name).clicked() {
                slot.entry.name.clone_into(&mut self.settings.page);
            }
        }
    }
}
