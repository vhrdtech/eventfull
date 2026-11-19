//! The series row page (E4, frame 4): the phase currents zoomed out and zoomed in, the microphone's change of scale
//! after a restart, and the phase currents in lanes, each a compact ruler over a series row read from a real store
//! run. The page's switch: how channels are drawn (S5), each panel as frame 4 draws it by default. Each panel pans
//! and zooms alone; only the panels in view are laid out.

use std::sync::OnceLock;

use egui::{RichText, Ui, UiBuilder};
use eventfull_datagen::series::FRAME4_SPAN_S;
use eventfull_samples::series::{SeriesRun, frame4_mic_run, frame4_phase_run};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::series;
use eventfull_view::series::{Channels, SeriesRow, SeriesRowInput, SeriesTrack};
use eventfull_view::{ViewState, Window, WindowError};

use super::panel::{Bands, caption_ui, ruler_band, scroll, secs};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry};

inventory::submit! { PageEntry { name: "Series row", group: "Elements", make: || Box::new(SeriesPage::new()) } }

/// The seed of frame 4's phase currents.
const SEED: u64 = 4;
/// The row's thickness: frame 4's 72 points across, a column of three lanes in vertical.
const ROW_H_PT: f32 = 72.0;
const ROW_V_PT: f32 = 150.0;

/// A run and its track, opened once.
type Track = (SeriesRun, SeriesTrack);

/// Frame 4's two runs, written once per process: every page of every test gallery reads the same immutable data.
struct Samples {
    phase: Track,
    mic: Track,
}

fn samples() -> &'static Result<Samples, String> {
    static SAMPLES: OnceLock<Result<Samples, String>> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let open = |run: SeriesRun| SeriesTrack::open(run.chain(), run.track()).map(|t| (run, t)).map_err(|e| e.to_string());
        let phase = frame4_phase_run(SEED).map_err(|e| format!("frame 4's phase run: {e}"))?;
        let mic = frame4_mic_run().map_err(|e| format!("frame 4's microphone run: {e}"))?;
        Ok(Samples { phase: open(phase)?, mic: open(mic)? })
    })
}

/// Which run a panel reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Phase,
    Mic,
}

impl Data {
    fn track(self, s: &Samples) -> &Track {
        match self {
            Data::Phase => &s.phase,
            Data::Mic => &s.mic,
        }
    }

    /// The row's name and its values' unit.
    fn name_unit(self) -> (&'static str, &'static str) {
        match self {
            Data::Phase => ("phase.current", "A"),
            Data::Mic => ("mic.level", ""),
        }
    }
}

/// A panel of frame 4: its name, caption, run, window start and span in seconds, and channels as the frame draws them.
type PanelDef = (&'static str, &'static str, Data, (f64, f64), Channels);

/// Frame 4's panels.
const PANELS: [PanelDef; 4] = [
    ("out", "Zoomed out: envelope from summaries", Data::Phase, (0.0, FRAME4_SPAN_S), Channels::Overlay),
    ("in", "Zoomed in: samples", Data::Phase, (14.4512, 0.003), Channels::Overlay),
    ("scale", "Change of scale", Data::Mic, (0.0, 0.09), Channels::Auto),
    ("lanes", "N channels: one lane per channel", Data::Phase, (0.0, FRAME4_SPAN_S), Channels::Auto),
];

/// The page's channels switch: each panel as frame 4 draws it, or one choice for every row.
const CHANNELS: [(Option<Channels>, &str, &str); 4] = [
    (None, "as drawn", "Each panel as frame 4 draws it"),
    (Some(Channels::Auto), "auto", "Lanes from 3 channels, overlaid below (the design's pick)"),
    (Some(Channels::Overlay), "overlay", "All channels in one lane on one scale"),
    (Some(Channels::Lanes), "lanes", "One lane per channel"),
];

fn channels_name(c: Option<Channels>) -> &'static str {
    CHANNELS.iter().find(|x| x.0 == c).map_or("?", |x| x.1)
}

/// One panel: a caption, its view, and what it read last.
struct Panel {
    /// The status line's name.
    name: &'static str,
    caption: &'static str,
    data: Data,
    channels: Channels,
    view: Result<ViewState, WindowError>,
    /// The last frame's row; none when it was not laid out.
    row: Option<Result<SeriesRow, String>>,
}

impl Panel {
    /// "out · 0 s + 20 s · 1 lane · level 2 · 1 309 nodes · 0 samples read", with what stopped it.
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => {
                let w = v.window();
                let base = w.seconds_of(v.clock(), Tick(0)).unwrap_or_default();
                format!("{} s + {} s", secs(w.start_s() - base), secs(w.span_s()))
            }
            Err(e) => format!("no view: {e}"),
        };
        let row = match &self.row {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(r)) => {
                let lanes = match r.lanes.len() {
                    1 => "1 lane".to_owned(),
                    n => format!("{n} lanes"),
                };
                let level = r.level.map_or_else(|| "samples".to_owned(), |l| format!("level {l}"));
                let stop = r.truncated_at.map_or_else(String::new, |a| format!(" · stopped at {a:.0} pt"));
                format!("{lanes} · {level} · {} nodes · {} samples read{stop}", r.nodes_read, r.samples_read)
            }
        };
        format!("{} · {window} · {row}", self.name)
    }
}

struct SeriesPage {
    panels: Result<Vec<Panel>, String>,
    /// None: each panel as frame 4 draws it.
    channels: Option<Channels>,
    /// The last pan or zoom the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

impl SeriesPage {
    fn new() -> SeriesPage {
        let panels = samples().as_ref().map_err(Clone::clone).map(|s| {
            PANELS
                .into_iter()
                .map(|(name, caption, data, (start_s, span_s), channels)| {
                    let clock = data.track(s).0.clock();
                    let view =
                        Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s).and_then(|w| ViewState::new(clock.clone(), w));
                    Panel { name, caption, data, channels, view, row: None }
                })
                .collect()
        });
        SeriesPage { panels, channels: None, error: None }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · Ctrl+wheel: zoom about the pointer · wheel: scroll the panels · each panel moves alone")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Channels").on_hover_text("How a row draws its channels (S5)");
            for (c, name, text) in CHANNELS {
                ui.selectable_value(&mut self.channels, c, name).on_hover_text(text);
            }
        });
        ui.label(RichText::new(self.readout()).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// The page's state in one line: "series row · channels as drawn · laid out 3 of 4 · 2 600 nodes · 144 samples
    /// read".
    fn readout(&self) -> String {
        let (laid, nodes, read, total) = match &self.panels {
            Ok(p) => {
                let rows: Vec<&SeriesRow> = p.iter().filter_map(|x| x.row.as_ref().and_then(|r| r.as_ref().ok())).collect();
                let nodes = rows.iter().map(|r| r.nodes_read).sum::<usize>();
                (rows.len(), nodes, rows.iter().map(|r| r.samples_read).sum::<usize>(), p.len())
            }
            Err(_) => (0, 0, 0, 0),
        };
        format!(
            "series row · channels {} · laid out {laid} of {total} · {nodes} nodes · {read} samples read",
            channels_name(self.channels)
        )
    }

    /// The panels in a scroll area; only panels in view are laid out.
    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let row_pt = match g.orientation {
            Orientation::Horizontal => ROW_H_PT,
            Orientation::Vertical => ROW_V_PT,
        };
        let bands = Bands::new(ui.available_size(), &g.theme, g.orientation, row_pt);
        let channels = self.channels;
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(samples) = samples().as_ref() else { return };
        let mut error = None;
        let n = panels.len();
        scroll(ui, g.orientation, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.row = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("series-panel", k)).max_rect(ui.max_rect()));
            let channels = channels.unwrap_or(panel.channels);
            if let Err(e) = show_panel(&child, g, slot.origin, &bands, panel, samples, channels) {
                error = Some(e);
            }
            caption_ui(ui, slot.caption, &g.theme, panel.caption, &panel.status(), g.orientation);
        });
        if error.is_some() {
            self.error = error;
        }
    }
}

/// Lays out and paints `panel` from `origin`: its ruler, then its row with `channels`; pans and zooms it by the
/// pointer.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    bands: &Bands,
    panel: &mut Panel,
    samples: &Samples,
    channels: Channels,
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let (name, unit) = panel.data.name_unit();
    let Some(band) = ruler_band(ui, g, origin, bands, view, name)? else {
        return Ok(());
    };
    let (o, theme, painter) = (view_orientation(g.orientation), &g.theme, ui.painter());
    let (run, track) = panel.data.track(samples);
    let input = SeriesRowInput {
        axis: &band.axis,
        clock: &band.clock,
        orientation: o,
        across_px: f64::from(bands.row_px),
        channels,
        unit,
    };
    let row = eventfull_view::series::layout(run.chain(), track, &input).map_err(|e| e.to_string());
    if let Ok(r) = &row {
        series::paint_value_axis(painter, band.head, o, theme, r);
        series::paint(painter, band.body, o, theme, r);
    }
    panel.row = Some(row);
    Ok(())
}

impl Page for SeriesPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        if let Err(e) = &self.panels {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.panels(ui, g);
    }
}
