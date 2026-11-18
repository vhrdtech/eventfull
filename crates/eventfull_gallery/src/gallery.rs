//! The gallery's frame: the switches, the page list, and the chosen page.

use egui::{CentralPanel, Context, Frame, Panel, RichText, Ui};
use eventfull_timeline::theme::{self, Mode, Theme};
use serde::{Deserialize, Serialize};
use ve_basics::{build_info, build_info_label};

use crate::frames::{FRAMES_MAX, FrameTimes, READOUT_PERIOD_S};
use crate::registry::{Page, PageEntry, entries};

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
    pub const ALL: [ThemeChoice; 2] = [ThemeChoice::Light, ThemeChoice::Dark];

    fn mode(self) -> Mode {
        match self {
            ThemeChoice::Light => Mode::Light,
            ThemeChoice::Dark => Mode::Dark,
        }
    }

    fn label(self) -> &'static str {
        match self {
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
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
    pub const ALL: [Orientation; 2] = [Orientation::Horizontal, Orientation::Vertical];

    fn label(self) -> &'static str {
        match self {
            Orientation::Horizontal => "Horizontal",
            Orientation::Vertical => "Vertical",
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
    pub const ALL: [Scale; 4] = [Scale::Z100, Scale::Z125, Scale::Z150, Scale::Z200];

    /// The zoom in percent of native.
    pub fn percent(self) -> u16 {
        match self {
            Scale::Z100 => 100,
            Scale::Z125 => 125,
            Scale::Z150 => 150,
            Scale::Z200 => 200,
        }
    }

    /// egui's zoom factor: pixels per point over the display's native pixels per point.
    pub fn zoom_factor(self) -> f32 {
        f32::from(self.percent()) / 100.0
    }

    /// The value of `percent`; none when the switch does not offer it.
    pub fn from_percent(percent: u16) -> Option<Scale> {
        Scale::ALL.into_iter().find(|s| s.percent() == percent)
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
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Scale, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Percent(u16),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Percent(p) => Scale::from_percent(p).unwrap_or_default(),
            Saved::Other(_) => Scale::default(),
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
}

impl Settings {
    /// The settings saved in `storage` under eframe's app key; the defaults when there are none or they do not read.
    pub fn restore(storage: Option<&dyn eframe::Storage>) -> Settings {
        storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default()
    }
}

/// The switches as a page sees them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Globals {
    /// The theme to paint with.
    pub theme: Theme,
    /// Which way time runs.
    pub orientation: Orientation,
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
}

impl Gallery {
    /// A gallery showing `settings`.
    pub fn new(settings: Settings) -> Gallery {
        let slots = entries().into_iter().map(|entry| Slot { entry, page: None }).collect();
        Gallery { settings, slots, frames: FrameTimes::default() }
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
        };

        Panel::top("gallery-switches").show(ui, |ui| self.switches(ui));
        Panel::left("gallery-pages").resizable(true).default_size(170.0).show(ui, |ui| self.list(ui));
        let chosen = self.chosen();
        CentralPanel::default()
            .frame(Frame::new().fill(g.theme.colors.bg).inner_margin(12.0))
            .show(ui, |ui| {
                // text in the theme's fonts panics in egui until they are bound, from the second frame on
                if !fonts_bound {
                    return;
                }
                let Some(slot) = chosen.and_then(|i| self.slots.get_mut(i)) else {
                    ui.label("No page is registered.");
                    return;
                };
                slot.page.get_or_insert_with(slot.entry.make).ui(ui, &g);
            });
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
            ui.separator();
            ui.label(RichText::new(self.frames.text()).monospace()).on_hover_text(format!(
                "Of the last {} frames (up to {FRAMES_MAX}): last is the most recent frame, median the middle one (half \
                 were faster), worst the slowest. Interval: time from one frame to the next; waiting for input counts \
                 unless repainting continuously. CPU: time the gallery and egui spent on a frame, as eframe measures \
                 it. The numbers refresh every {READOUT_PERIOD_S} s.",
                self.frames.frames()
            ));
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        let chosen = self.chosen();
        let mut group = None;
        for (i, slot) in self.slots.iter().enumerate() {
            if group != Some(slot.entry.group) {
                group = Some(slot.entry.group);
                ui.add_space(6.0);
                ui.label(RichText::new(slot.entry.group).strong());
            }
            if ui.selectable_label(chosen == Some(i), slot.entry.name).clicked() {
                slot.entry.name.clone_into(&mut self.settings.page);
            }
        }
    }
}
