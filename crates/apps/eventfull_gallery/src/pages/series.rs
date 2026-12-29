//! The series lane pages (E4, frame 4), a page per panel, each a compact ruler over a series lane read from a real
//! store run: the phase currents zoomed out and zoomed in, the microphone's change of scale after a restart, and the
//! phase currents in lanes; then panels past frame 4: samples that are not finite numbers, a track that grew past its
//! range, an autoranging current meter that switches from milliamperes to microamperes while its device sleeps, and
//! a robot's heading that wraps at ±π, and a robot's state flags as bits.
//! The page's switches: how channels are drawn (S5), each panel as frame 4 draws it by default, and, on the growing
//! track's page, how its range follows its samples. The lane's head is its value axis' control: double-click fits it
//! to the window, right-click opens its menu, L toggles linear and log.

use std::sync::OnceLock;

use egui::{RichText, Ui, UiBuilder};
use eventfull_datagen::series::{FRAME4_SPAN, HEADING_SPAN};
use eventfull_samples::series::{
    FLAGS_NAMES, FLAGS_SPAN, SeriesRun, autorange_run, flags_run, frame4_mic_run, frame4_phase_run, growing_runs, heading_run,
    non_finite_run,
};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::series;
use eventfull_view::ruler::RulerStyle;
use eventfull_view::series::{Channels, Off, RangeRule, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState, ValueBounds, Wrap};
use eventfull_view::{ViewState, Window, WindowError};

use super::panel::{Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};
use eventfull_timeline::surface::Body;

/// The group and element every series lane page is listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Series lane";

inventory::submit! {
    PageEntry {
        name: "Samples up close",
        group: GROUP,
        element: ELEMENT,
        order: 300,
        story: Story {
            problem: "A motor's three phase currents are sampled at a high rate. Zoomed in on 3 ms you want each sample \
                      where it was taken and its exact value, not a smoothed curve.",
            setup: "A compact ruler over a series lane of frame 4's phase currents, read from a real store run, zoomed \
                    in on 3 ms: the three channels overlaid on one scale.",
            try_it: "Click in the lane: the cursor reads each channel's value at that instant in the status line. \
                     Double-click the lane's head to fit the value axis to the window.",
            solution: "Zoomed in, the lane reads the raw samples in the window and draws each one as a dot. The cursor \
                       value comes from the samples, not from pixels.",
        },
        make: || Box::new(SeriesPage::new("in")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Envelope from summaries",
        group: GROUP,
        element: ELEMENT,
        order: 301,
        story: Story {
            problem: "Zoomed out to the whole 20 s, the phase currents hold millions of samples. Reading and drawing \
                      them all every frame is too slow, and decimating them hides the peaks you are looking for.",
            setup: "The same phase currents zoomed out to the whole run.",
            try_it: "Read the status line: a summary level and its nodes read, no samples. Zoom in with Ctrl and the \
                     wheel until it switches to samples.",
            solution: "The store keeps summaries (minimum and maximum per block) at several levels. The lane picks a \
                       level fine enough for the zoom and draws the envelope, so peaks are never lost.",
        },
        make: || Box::new(SeriesPage::new("out")),
    }
}

inventory::submit! {
    PageEntry {
        name: "One lane per channel",
        group: GROUP,
        element: ELEMENT,
        order: 302,
        story: Story {
            problem: "Three phase currents overlaid on one scale tangle where they cross, and a small one is flattened \
                      by a large one.",
            setup: "The phase currents with one lane per channel, each with its own value axis.",
            try_it: "Switch Channels between auto, overlay and lanes and compare. In auto, three channels get lanes; \
                     more would be overlaid.",
            solution: "Channels is a per-lane choice (S5). The lane splits its band among channels, each scaled on its \
                       own, and reads every channel from the same summaries.",
        },
        make: || Box::new(SeriesPage::new("lanes")),
    }
}

inventory::submit! {
    PageEntry {
        name: "A change of scale",
        group: GROUP,
        element: ELEMENT,
        order: 303,
        story: Story {
            problem: "A microphone sends raw counts. The device restarts with another gain, so after the restart one count \
                      means a different level. Plotted as counts, the restart looks like a real change in loudness.",
            setup: "The microphone's level over 90 ms, across the restart.",
            try_it: "Find the gap marked no data, where the device restarted, and the rescaled mark after it naming the \
                     old and new scale. The wave keeps its level across them. Click on both sides to read the values.",
            solution: "Samples are stored as raw counts with a scale per stretch. The lane converts each stretch with its \
                       own scale and marks where it changes, so the line stays in one unit.",
        },
        make: || Box::new(SeriesPage::new("scale")),
    }
}

inventory::submit! {
    PageEntry {
        name: "NaN and infinities",
        group: GROUP,
        element: ELEMENT,
        order: 304,
        story: Story {
            problem: "A sensor driver writes NaN when a reading fails and infinity when it saturates. A plot that ignores \
                      them hides the failures; one that draws them breaks its scale.",
            setup: "A voltage track over 20 s with NaN and infinite samples among the finite ones.",
            try_it: "Find the marks at the lane's edge, and read their count in the status line (marked ... NaN, over). \
                     Zoom in on one with Ctrl and the wheel.",
            solution: "Summaries count samples that are not finite numbers instead of folding them into minimum and \
                       maximum. The lane marks them at its edge and keeps the scale for the real values.",
        },
        make: || Box::new(SeriesPage::new("nan")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Grown past its range",
        group: GROUP,
        element: ELEMENT,
        order: 305,
        story: Story {
            problem: "A track was opened while its values stayed under 5 V; then the run went on and some samples went \
                      far above. Either the scale follows them, or the lane keeps its scale and must say what it clipped.",
            setup: "A voltage track opened on its first half and refreshed on the whole run.",
            try_it: "Switch Range between widen and fixed. With widen, the range takes the new samples and marks where \
                     it widened; with fixed, samples past it are clipped and marked at the lane's edge.",
            solution: "A range rule decides how a growing track's value range follows its samples. Both rules leave a \
                       visible mark, so the reader knows the scale changed or values were cut.",
        },
        make: || Box::new(SeriesPage::new("grown")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Autoranging meter",
        group: GROUP,
        element: ELEMENT,
        order: 306,
        story: Story {
            problem: "A current meter on a battery device switches from milliamperes while awake to microamperes while it \
                      sleeps. On a linear axis the sleep current is a flat line at zero, and that is the number you care \
                      about.",
            setup: "An autoranging meter's supply current over 20 s, awake and asleep, on one value axis.",
            try_it: "Hover the lane's head and press L to switch between linear and log. Right-click the head for the \
                     value axis menu.",
            solution: "The value axis is the lane's control: linear or log, fitted to the window or to the track. A log \
                       axis shows mA and µA on one scale with their units.",
        },
        make: || Box::new(SeriesPage::new("autorange")),
    }
}

inventory::submit! {
    PageEntry {
        name: "A heading that wraps",
        group: GROUP,
        element: ELEMENT,
        order: 307,
        story: Story {
            problem: "A robot's heading is reported from -π to π. Each time it turns past π it comes back at -π, and a \
                      plot of the plain numbers draws a line across the whole lane there. Zoomed out, a column that \
                      holds such a wrap fills the lane, as if the robot had spun.",
            setup: "A heading over 40 s at 1 kHz: a slow turn, a wobble across π, a fast spin, then quarter-turn \
                    corners. The track's look says it wraps from -π to π.",
            try_it: "Zoom in on the wobble after 8 s with Ctrl and the wheel: the line goes to one edge and on from the \
                     other. Zoom out until summaries answer: only the spin fills whole columns.",
            solution: "The lane unwraps samples and summary nodes as it folds them into columns, and draws a column \
                       across the wrap as two pieces, one at each edge. A summary node wider than half a turn is read \
                       from below, so no column guesses which side of the wrap its samples lie on.",
        },
        make: || Box::new(SeriesPage::new("heading")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Bits as a digital lane",
        group: GROUP,
        element: ELEMENT,
        order: 308,
        story: Story {
            problem: "A robot records its state flags as a series of bits: slipping, touching a wall, in the goal. A \
                      line through ones and zeros reads poorly, and the lane refused bits outright.",
            setup: "Three flags at 1 kHz over 20 s: slipping in a long stretch and chattering every 20 ms from 10 s, a \
                    wall contact at 8 s, in the goal from 16 s.",
            try_it: "Find the chatter from 10 s: zoomed out it is a lighter row, as a point holds set and clear \
                     samples both. Zoom in with Ctrl and the wheel until each 20 ms burst stands alone. Click a row: the \
                     cursor reads each flag as true or false.",
            solution: "A series of bits draws as a digital lane: a thin row per channel, filled where set, empty where \
                       clear. Bits keep no summaries; zoomed out the lane folds raw samples into groups on a grid fixed \
                       by the zoom, so a pan never moves a group.",
        },
        make: || Box::new(SeriesPage::new("bits")),
    }
}

/// The seed of frame 4's phase currents.
const SEED: u64 = 4;
/// The lane's thickness: frame 4's 72 points across, a column of three lanes in vertical.
const LANE_H_PT: f32 = 72.0;
const LANE_V_PT: f32 = 150.0;

/// A run and its track, opened once.
type Track = (SeriesRun, SeriesTrack);

/// The page's runs, written once per process: every page of every test gallery reads the same immutable data.
struct Samples {
    phase: Track,
    mic: Track,
    non_finite: Track,
    autorange: Track,
    /// The growing track opened on its first half and refreshed on the whole run, by each rule.
    grown_widen: Track,
    grown_fixed: Track,
    grown_bounds: Track,
    heading: Track,
    flags: Track,
}

fn samples() -> &'static Result<Samples, String> {
    static SAMPLES: OnceLock<Result<Samples, String>> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let open = |run: SeriesRun| SeriesTrack::open(run.chain(), run.track()).map(|t| (run, t)).map_err(|e| e.to_string());
        let phase = frame4_phase_run(SEED).map_err(|e| format!("frame 4's phase run: {e}"))?;
        let mic = frame4_mic_run().map_err(|e| format!("frame 4's microphone run: {e}"))?;
        let non_finite = non_finite_run().map_err(|e| format!("the run with NaN: {e}"))?;
        let autorange = autorange_run(SEED).map_err(|e| format!("the autoranging meter's run: {e}"))?;
        let heading = heading_run().map_err(|e| format!("the heading's run: {e}"))?;
        let flags = flags_run().map_err(|e| format!("the flags' run: {e}"))?;
        let grown = |rule: RangeRule| -> Result<Track, String> {
            let [first, whole] = growing_runs().map_err(|e| format!("the growing runs: {e}"))?;
            let mut t = SeriesTrack::open_with(first.chain(), first.track(), rule).map_err(|e| e.to_string())?;
            t.refresh(whole.chain()).map_err(|e| e.to_string())?;
            Ok((whole, t))
        };
        Ok(Samples {
            phase: open(phase)?,
            mic: open(mic)?,
            non_finite: open(non_finite)?,
            autorange: open(autorange)?,
            grown_widen: grown(RangeRule::Widen)?,
            grown_fixed: grown(RangeRule::Fixed)?,
            grown_bounds: grown(RangeRule::Bounds(GROWN_BOUNDS))?,
            heading: open(heading)?,
            flags: open(flags)?,
        })
    })
}

/// Which run a panel reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Phase,
    Mic,
    NonFinite,
    Grown,
    Autorange,
    Heading,
    Flags,
}

impl Data {
    /// Its track, the growing one as `rule` follows it.
    fn track(self, s: &Samples, rule: RangeRule) -> &Track {
        match (self, rule) {
            (Self::Phase, _) => &s.phase,
            (Self::Mic, _) => &s.mic,
            (Self::NonFinite, _) => &s.non_finite,
            (Self::Autorange, _) => &s.autorange,
            (Self::Heading, _) => &s.heading,
            (Self::Flags, _) => &s.flags,
            (Self::Grown, RangeRule::Widen | RangeRule::Unknown(_)) => &s.grown_widen,
            (Self::Grown, RangeRule::Fixed) => &s.grown_fixed,
            (Self::Grown, RangeRule::Bounds(_)) => &s.grown_bounds,
        }
    }

    /// The lane's name and its values' unit.
    fn name_unit(self) -> (&'static str, &'static str) {
        match self {
            Self::Phase => ("phase.current", "A"),
            Self::Mic => ("mic.level", ""),
            Self::NonFinite | Self::Grown => ("v", "V"),
            Self::Autorange => ("supply.current", "A"),
            Self::Heading => ("pose.yaw", "rad"),
            Self::Flags => ("sensors.state", ""),
        }
    }

    /// Its channels' names.
    fn names(self) -> &'static [String] {
        static FLAGS: OnceLock<Vec<String>> = OnceLock::new();
        match self {
            Self::Flags => FLAGS.get_or_init(|| FLAGS_NAMES.iter().map(|&n| n.to_owned()).collect()),
            _ => &[],
        }
    }

    /// The range its values wrap in: the heading's, as its look would say.
    fn wrap(self) -> Option<Wrap> {
        match self {
            Self::Heading => Some(Wrap::PlusMinusPi),
            _ => None,
        }
    }
}

/// A panel of frame 4: its name, caption, run, window start and span in seconds, and channels as the frame draws them.
type PanelDef = (&'static str, &'static str, Data, (f64, f64), Channels);

/// Frame 4's panels, then five past it.
const PANELS: [PanelDef; 9] = [
    (
        "out",
        "Zoomed out: envelope from summaries",
        Data::Phase,
        (0.0, FRAME4_SPAN.get()),
        Channels::Overlay,
    ),
    ("in", "Zoomed in: samples", Data::Phase, (14.4512, 0.003), Channels::Overlay),
    ("scale", "Change of scale", Data::Mic, (0.0, 0.09), Channels::Auto),
    ("lanes", "N channels: one lane per channel", Data::Phase, (0.0, FRAME4_SPAN.get()), Channels::Auto),
    (
        "nan",
        "NaN and infinities: counted, marked at the lane's edge",
        Data::NonFinite,
        (0.0, 20.0),
        Channels::Overlay,
    ),
    ("grown", "Grown past its range: the range rule decides", Data::Grown, (0.0, 20.0), Channels::Overlay),
    (
        "autorange",
        "Autoranging meter: mA awake, µA asleep, one axis (L in the head: linear or log)",
        Data::Autorange,
        (0.0, 20.0),
        Channels::Overlay,
    ),
    (
        "heading",
        "A heading from \u{2212}\u{3c0} to \u{3c0}: no line across the lane where it wraps",
        Data::Heading,
        (0.0, HEADING_SPAN.get()),
        Channels::Overlay,
    ),
    (
        "bits",
        "A robot's state flags as bits: a row each, filled where set, lighter where a point holds both",
        Data::Flags,
        (0.0, FLAGS_SPAN.get()),
        Channels::Auto,
    ),
];

/// The bounds the growing track's range is held at: wider than its samples ever reach.
const GROWN_BOUNDS: ValueBounds = ValueBounds::new(-5.0, 5.0).expect("finite bounds in order");

/// The page's range switch: how the growing track's range follows samples past it.
const RANGES: [(RangeRule, &str, &str); 3] = [
    (RangeRule::Widen, "widen", "The range widens to take them, marked where it widened (the pick)"),
    (
        RangeRule::Fixed,
        "fixed",
        "The range stays; samples past it are clipped and marked at the lane's edge",
    ),
    (
        RangeRule::Bounds(GROWN_BOUNDS),
        "bounds",
        "The range is ±5 V as given, from before the first sample on",
    ),
];

fn range_name(r: RangeRule) -> &'static str {
    RANGES.iter().find(|x| x.0 == r).map_or("?", |x| x.1)
}

/// The page's channels switch: each panel as frame 4 draws it, or one choice for every lane.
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
    /// Its value axis, as set from the lane's head.
    value: ValueAxisState,
    /// The last frame's lane; none when it was not laid out.
    lane: Option<Result<SeriesLane, String>>,
}

impl Panel {
    /// "out · 0 s + 20 s · 1 lane · level 2 · 1 309 nodes · 0 samples read", with what stopped it.
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => {
                let w = v.window();
                let base = w.offset_of(v.clock(), Tick(0)).unwrap_or_default();
                format!("{} s + {} s", secs((w.start() - base).get()), secs(w.span().get()))
            }
            Err(e) => format!("no view: {e}"),
        };
        let lane = match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(r)) => {
                let lanes = match r.lanes.len() {
                    1 => "1 lane".to_owned(),
                    n => format!("{n} lanes"),
                };
                let level = r.level.map_or_else(|| "samples".to_owned(), |l| format!("level {l}"));
                let stop = r.truncated_at.map_or_else(String::new, |a| format!(" · stopped at {a:.0} pt"));
                let marks = marks(r);
                let cursor = r
                    .cursor
                    .as_ref()
                    .map_or_else(String::new, |c| format!(" · cursor {}", r.list(c.texts).collect::<Vec<_>>().join(" | ")));
                let fitted = if self.value.fitted.is_some() { ", fitted" } else { "" };
                let unit = self.data.name_unit().1;
                let axis = match self.data.wrap() {
                    Some(w) => format!("{} to {} {unit}, wraps", w.bound_texts().0, w.bound_texts().1),
                    None => format!("{}{fitted}", r.axis.map_or_else(String::new, |a| a.text(unit))),
                };
                format!(
                    "{lanes} · {axis} · {level} · {} nodes · {} samples read{marks}{cursor}{stop}",
                    r.nodes_read, r.samples_read
                )
            }
        };
        format!("{} · {window} · {lane}", self.name)
    }
}

/// The marks of `r` in words: " · marked 3 over, 1 NaN, 1 widened"; empty without marks.
fn marks(r: &SeriesLane) -> String {
    let mut parts = Vec::new();
    for (off, word) in [(Off::Above, "over"), (Off::Below, "under"), (Off::NotANumber, "NaN")] {
        let n = r.marks.iter().filter(|m| m.off == off).count();
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    if !r.widenings.is_empty() {
        parts.push(format!("{} widened", r.widenings.len()));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" · marked {}", parts.join(", "))
    }
}

struct SeriesPage {
    panels: Result<Vec<Panel>, String>,
    /// None: each panel as frame 4 draws it.
    channels: Option<Channels>,
    range: RangeRule,
    /// The rulers' style, set by the switch in any ruler's head.
    ruler_style: RulerStyle,
    /// The rulers' thickness across as last laid out, points.
    ruler_px: f32,
    /// The ruler heads' length along the axis, grown to their texts.
    head: HeadFit<(RulerStyle, Orientation)>,
    /// The last pan or zoom the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

impl SeriesPage {
    /// The page of the panel of [PANELS] named `name`.
    fn new(name: &str) -> Self {
        let panels = samples().as_ref().map_err(Clone::clone).map(|s| {
            PANELS
                .into_iter()
                .filter(|p| p.0 == name)
                .map(|(name, caption, data, (start_s, span_s), channels)| {
                    let clock = data.track(s, RangeRule::default()).0.clock();
                    let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))
                        .and_then(|w| ViewState::new(clock.clone(), w));
                    Panel {
                        name,
                        caption,
                        data,
                        channels,
                        view,
                        value: ValueAxisState::default(),
                        lane: None,
                    }
                })
                .collect()
        });
        Self {
            panels,
            channels: None,
            range: RangeRule::default(),
            ruler_style: RulerStyle::Compact,
            ruler_px: 0.0,
            head: HeadFit::new(),
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · Ctrl+wheel: zoom about the pointer · click: the cursor and its value")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Channels").on_hover_text("How a lane draws its channels (S5)");
            for (c, name, text) in CHANNELS {
                ui.selectable_value(&mut self.channels, c, name).on_hover_text(text);
            }
        });
        let grown = self.panels.as_ref().is_ok_and(|p| p.iter().any(|x| x.data == Data::Grown));
        if grown {
            ui.horizontal_wrapped(|ui| {
                ui.label("Range").on_hover_text("How the growing track's range follows samples past it");
                for (r, name, text) in RANGES {
                    ui.selectable_value(&mut self.range, r, name).on_hover_text(text);
                }
            });
        }
        ui.label(RichText::new(self.readout()).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// The page's state in one line: "series lane · channels as drawn · range widen · laid out 3 of 6 · 2 600 nodes ·
    /// 144 samples read".
    fn readout(&self) -> String {
        let (laid, nodes, read, total) = match &self.panels {
            Ok(p) => {
                let lanes: Vec<&SeriesLane> = p.iter().filter_map(|x| x.lane.as_ref().and_then(|r| r.as_ref().ok())).collect();
                let nodes = lanes.iter().map(|r| r.nodes_read).sum::<usize>();
                (lanes.len(), nodes, lanes.iter().map(|r| r.samples_read).sum::<usize>(), p.len())
            }
            Err(_) => (0, 0, 0, 0),
        };
        format!(
            "series lane · channels {} · range {} · laid out {laid} of {total} · {nodes} nodes · {read} samples read · ruler {} {:.0} pt",
            channels_name(self.channels),
            range_name(self.range),
            self.ruler_style.letter(),
            self.ruler_px,
        )
    }

    /// The panels in a scroll area; only panels in view are laid out.
    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let lane_pt = match g.orientation {
            Orientation::Horizontal => LANE_H_PT,
            Orientation::Vertical => LANE_V_PT,
        };
        let look = (self.ruler_style, g.orientation);
        let head = self.head.len(look, head_limits(g.orientation));
        let bands = Bands::new(ui.available_size(), &g.theme, g.orientation, (lane_pt, head), self.ruler_style);
        let (channels, range) = (self.channels, self.range);
        let mut style = self.ruler_style;
        self.ruler_px = bands.thick;
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(samples) = samples().as_ref() else { return };
        let mut error = None;
        let n = panels.len();
        scroll(ui, g.orientation, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("series-panel", k)).max_rect(ui.max_rect()));
            let channels = channels.unwrap_or(panel.channels);
            if let Err(e) = show_panel(&child, g, slot.origin, (&bands, &mut style), panel, samples, (channels, range)) {
                error = Some(e);
            }
            caption_ui(ui, slot.caption, &g.theme, panel.caption, &panel.status(), g.orientation);
        });
        self.head.settle(ui, look, bands.need.get(), head_limits(g.orientation));
        self.ruler_style = style;
        if error.is_some() {
            self.error = error;
        }
    }
}

/// Lays out and paints `panel` from `origin`: its ruler, then its lane with `channels`, the growing track by `range`;
/// pans and zooms it by the pointer.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    (bands, style): (&Bands, &mut RulerStyle),
    panel: &mut Panel,
    samples: &Samples,
    (channels, range): (Channels, RangeRule),
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let (name, unit) = panel.data.name_unit();
    let Some(band) = ruler_band(ui, g, origin, bands, view, (name, style))? else {
        return Ok(());
    };
    let (o, theme, painter) = (view_orientation(g.orientation), &g.theme, ui.painter());
    let (run, track) = panel.data.track(samples, range);
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &band.axis,
        clock: &band.clock,
        map: None,
        orientation: o,
        across_px: f64::from(bands.lane_px),
        channels,
        unit: unit.into(),
        names: panel.data.names(),
        value: &panel.value,
        cursor: view.cursor(),
        hover: None,
        wrap: panel.data.wrap(),
    };
    let lane = eventfull_view::series::layout(run.chain(), track, &input).map_err(|e| e.to_string());
    if let Ok(r) = &lane {
        series::paint_value_axis(painter, band.head, o, theme, r);
        g.paint_lane(painter, band.body, o, Body::Series(r));
        let id = ui.scope_id().with(("value-axis", panel.name));
        if series::value_axis_control(ui, (band.head, id, name), &mut panel.value, r).0.is_some() {
            ui.ctx().request_repaint();
        }
    }
    panel.lane = Some(lane);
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
