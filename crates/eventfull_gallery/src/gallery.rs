//! The gallery's frame: the switches, the page list, and the chosen page.

use egui::{CentralPanel, Context, Frame, Panel, RichText, Ui};
use eventfull_timeline::theme::{self, Mode, Theme};
use serde::{Deserialize, Serialize};

use crate::frames::{FRAMES_MAX, Ring, Stats};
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

/// The UI scale: egui's pixels per point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Scale {
    /// What the display asks for.
    #[default]
    Native,
    /// 1 pixel per point.
    P100,
    /// 1.25 pixels per point.
    P125,
    /// 1.5 pixels per point.
    P150,
    /// 2 pixels per point.
    P200,
}

impl Scale {
    /// Every value, in the switch's order.
    pub const ALL: [Scale; 5] = [Scale::Native, Scale::P100, Scale::P125, Scale::P150, Scale::P200];

    /// Pixels per point; none for the display's own.
    pub fn pixels_per_point(self) -> Option<f32> {
        match self {
            Scale::Native => None,
            Scale::P100 => Some(1.0),
            Scale::P125 => Some(1.25),
            Scale::P150 => Some(1.5),
            Scale::P200 => Some(2.0),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Scale::Native => "native",
            Scale::P100 => "1",
            Scale::P125 => "1.25",
            Scale::P150 => "1.5",
            Scale::P200 => "2",
        }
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
    /// The UI scale.
    pub scale: Scale,
    /// Repaint every frame, so the frame-time readout shows the full frame rate.
    pub continuous: bool,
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
    /// The scale last applied to the context; none before the first frame.
    applied_scale: Option<Scale>,
    /// Time between frames.
    frame_s: Ring,
    /// The host's time spent on a frame, when it tells.
    cpu_s: Ring,
}

impl Gallery {
    /// A gallery showing `settings`.
    pub fn new(settings: Settings) -> Gallery {
        let slots = entries().into_iter().map(|entry| Slot { entry, page: None }).collect();
        Gallery {
            settings,
            slots,
            applied_scale: None,
            frame_s: Ring::default(),
            cpu_s: Ring::default(),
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
        let ctx = ui.ctx().clone();
        self.apply_scale(&ctx);
        let egui_theme = match self.settings.theme {
            ThemeChoice::Light => egui::Theme::Light,
            ThemeChoice::Dark => egui::Theme::Dark,
        };
        if ctx.theme() != egui_theme {
            ctx.set_theme(egui_theme);
        }
        self.frame_s.push(ctx.input(|i| i.unstable_dt));
        if let Some(c) = cpu_s {
            self.cpu_s.push(c);
        }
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

    fn apply_scale(&mut self, ctx: &Context) {
        if self.applied_scale == Some(self.settings.scale) {
            return;
        }
        match self.settings.scale.pixels_per_point() {
            Some(ppp) => ctx.set_pixels_per_point(ppp),
            None => ctx.set_zoom_factor(1.0),
        }
        self.applied_scale = Some(self.settings.scale);
    }

    fn switches(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let s = &mut self.settings;
            for t in ThemeChoice::ALL {
                ui.selectable_value(&mut s.theme, t, t.label());
            }
            ui.separator();
            for o in Orientation::ALL {
                ui.selectable_value(&mut s.orientation, o, o.label());
            }
            ui.separator();
            ui.label("Scale");
            for sc in Scale::ALL {
                ui.selectable_value(&mut s.scale, sc, sc.label())
                    .on_hover_text(format!("pixels per point: {}", sc.label()));
            }
            ui.separator();
            ui.checkbox(&mut s.continuous, "Repaint continuously")
                .on_hover_text("Repaint every frame, so the frame times show the full frame rate");
            ui.separator();
            let ppp = ui.ctx().pixels_per_point();
            ui.label(RichText::new(format!("{ppp:.2} px/pt")).monospace());
            ui.separator();
            ui.label(RichText::new(self.readout()).monospace()).on_hover_text(format!(
                "last · median · worst of the last {FRAMES_MAX} frames. Frame: time between frames (idle time counts \
                 unless repainting continuously). CPU: the app and tessellation, as eframe measures it."
            ));
        });
    }

    fn readout(&self) -> String {
        let ms = |s: Option<Stats>| match s {
            Some(s) => format!("{:.1} · {:.1} · {:.1} ms", s.last * 1e3, s.median * 1e3, s.worst * 1e3),
            None => "-".to_owned(),
        };
        format!(
            "frame {}  cpu {}  ({} frames)",
            ms(self.frame_s.stats()),
            ms(self.cpu_s.stats()),
            self.frame_s.len()
        )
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
