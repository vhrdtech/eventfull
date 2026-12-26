//! The store page (TL-92): the timeline widget over a store of sample runs, lanes from its track catalogue, laid out
//! in the widget's frame. A switch starts a run being written that grows every frame. Lane bodies are drawn by a
//! surface provider the gallery does not install yet, so lanes show their texts over their backgrounds.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui};
use eventfull_samples::store::{LiveSample, SampleStore};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::series::AutoRange;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::lane_menu::Entries;
use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Timeline over a store",
        group: "Assembly",
        element: "Store",
        order: 700,
        story: Story {
            problem: "An app opens a project file holding several runs, each with dozens of tracks, and one run is still \
                      being recorded. A lane has to show what the store holds in the very frame that draws it, and \
                      the window may not stall when a track grows.",
            setup: "The timeline widget over a store of sample runs: lanes come from the store's track catalogue and are \
                    laid out in the widget's frame. Lane bodies are not drawn here yet, so lanes show their \
                    texts over their backgrounds.",
            try_it: "Tick a run being written grows: a new run starts and grows every frame, and the catalogue version \
                     and track count update. Pan and zoom while it grows.",
            solution: "The widget subscribes to the store's changes, and each frame lays out its lanes from the store's \
                       reads and paints them: bins and summaries keep a frame's work bounded.",
        },
        make: || Box::new(StorePage::new(false)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lane sizes per orientation",
        group: "Assembly",
        element: "Store",
        order: 701,
        story: Story {
            problem: "A lane 48 points high suits time running across, but as a column with time running down it is too \
                      narrow to read; a column wide enough for packets is a lane far too tall when the window turns. \
                      One size for both makes a person resize every lane at each turn.",
            setup: "The timeline over the sample store, time down. The first track keeps a row height and a column \
                    width of its own; the other lanes are at their defaults, grown to fill the window across.",
            try_it: "Drag a column's right edge, then turn the window with the switch on the overview's row: the row \
                     keeps its own height. Drag a row's lower edge and turn back: the column kept its width. A \
                     double-click on an edge gives that way back its default.",
            solution: "A lane's layout keeps a size for each way time runs (LaneDef across_px and down_px, wire w1.4), \
                       and the widget reports which one a drag set. Lanes of default size share the room the window \
                       leaves across, up to four times their size (TL-147); a sized lane counts at its default size \
                       there, so its size moves no other lane.",
        },
        make: || Box::new(StorePage::new(true)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Series channels",
        group: "Assembly",
        element: "Store",
        order: 702,
        story: Story {
            problem: "A stereo recording shows its left and right channels over each other in one lane, and eight motor \
                      currents show a lane each. A person comparing the two sides wants them apart, one comparing \
                      eight phases wants them on top of each other.",
            setup: "The timeline over the sample store with two more series: mic0.stereo, two channels, and \
                    motor.currents, eight.",
            try_it: "Right-click mic0.stereo's lane and pick Channels: a lane each. Right-click motor.currents and pick \
                     overlaid. Auto puts both back. A lane of one channel has the choice disabled, saying why.",
            solution: "The lane's channels setting (LaneDef channels) is saved in the layout; the lane's menu and the \
                       lanes.channels command set it. Auto follows the producer's look of the track, else overlays up to \
                       two channels and gives three or more a lane each.",
        },
        make: || Box::new(StorePage::channels()),
    }
}

inventory::submit! {
    PageEntry {
        name: "Value range of the window",
        group: "Assembly",
        element: "Store",
        order: 703,
        story: Story {
            problem: "A current grows twentyfold over a recording. On the range of the whole track its start is a flat \
                      line, and a person who zooms in there wants to see its shape, in some lanes with zero kept in \
                      the middle and in others not.",
            setup: "The timeline over the sample store with load.current, a wave about 0.2 whose amplitude grows from \
                    0.05 to 1. Its lane starts on visible, round values; motor.phase stays fixed. mic1.capsules, three \
                    channels of sound with a row each, starts there too; its second channel sits at an offset.",
            try_it: "Zoom into load.current's start, then pan to its end: its axis follows. Right-click its lane, \
                     Value range: visible min and max, fixed, symmetric about zero. mic1.capsules fills each row, its \
                     scale the channel's true values.",
            solution: "The lane's value range (LaneDef auto_range and symmetric) is saved in the layout; the lane's \
                       menu and the lanes.auto_range and lanes.symmetric commands set it. The range comes from the \
                       samples the lane draws, in the same frame; rows of channels at different levels each take \
                       one around their own channel, all of the same span.",
        },
        make: || Box::new(StorePage::ranges()),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lane menu",
        group: "Assembly",
        element: "Store",
        order: 704,
        story: Story {
            problem: "A lane has two dozen settings and as many analyses. As a list of texts and submenus the menu is \
                      taller than the window, and a setting has to be read to be found.",
            setup: "The timeline over the sample store with a spectrogram still being computed. The page gives sample \
                    analyses and the spectrogram's settings; an analysis starts nothing here.",
            try_it: "Right-click a lane, or click the gear on its head: the spectrogram, motor.phase and a lane of \
                     events. Drag FFT size, pick a colour, end the digits at another one, hide a lane and show it \
                     again from Hidden. Rest on a name in the last grey line: why this lane has no such setting.",
            solution: "One panel: the lane's name, colour and state on top, then what computed it, what can be computed \
                       from it, how it looks and how it writes numbers. A host gives each entry a group, a picture and \
                       a control.",
        },
        make: || Box::new(StorePage::menu()),
    }
}

/// The row height of the Value range page's three channels: room for each row's scale.
const CHANNELS_PX: u16 = 160;
/// The row height and column width the Lane sizes page gives its first track.
const SIZES_PX: (u16, u16) = (80, 260);

/// The seed of the sample store.
const SEED: u64 = 7;
/// The closed run's length, the window shown first and the run a double-click fits.
const RUN: Ticks = Ticks(2_000_000_000);
/// Items the live run gains per frame while it grows.
const LIVE_PER_FRAME: usize = 20;

struct StorePage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    live: Option<LiveSample>,
    grow: bool,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    /// The page shows lane sizes per orientation: it starts with time down and its first track's sizes set.
    sizes: bool,
    /// Lane bodies drawn by the gallery's lanes on the GPU; the store's own pages show texts over backgrounds.
    bodies: bool,
    /// The page gives sample entries to the lanes' menus.
    entries: Option<Entries>,
    error: Option<String>,
}

impl StorePage {
    fn new(sizes: bool) -> Self {
        Self::of(SampleStore::new(SEED), sizes)
    }

    /// The Series channels page: the sample store with a stereo series and one of eight channels.
    fn channels() -> Self {
        Self { bodies: true, ..Self::of(SampleStore::with_stereo(SEED), false) }
    }

    /// The Value range page: the sample store with a wave that grows and three channels at two levels, their
    /// lanes' ranges following the window.
    fn ranges() -> Self {
        let mut page = Self {
            bodies: true,
            ..Self::of(SampleStore::with_offset_channel(SEED), false)
        };
        let tracks = page.sample.as_ref().map(|s| s.more.clone()).unwrap_or_default();
        for &track in &tracks {
            page.layout.lane_mut(track).auto_range = AutoRange::Round;
        }
        if let Some(track) = tracks.last() {
            page.layout.lane_mut(*track).across_px = Some(CHANNELS_PX);
        }
        page
    }

    /// The Lane menu page: the sample store with a spectrogram, its lanes' menus with a host's entries.
    fn menu() -> Self {
        let mut page = Self {
            bodies: true,
            ..Self::of(SampleStore::with_spectrogram(SEED), false)
        };
        page.entries = Some(Entries::new(page.sample.as_ref().ok().and_then(|s| s.more.first().copied())));
        page
    }

    fn of(sample: Result<SampleStore, eventfull_samples::SampleError>, sizes: bool) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = sample.map_err(|e| e.to_string());
        let mut layout = LayoutOwned { numbers: LaneNumbers::Graphs, ..LayoutOwned::new("store") };
        if let (true, Ok(s)) = (sizes, &sample) {
            let first = layout.lane_mut(s.tracks[0]);
            first.across_px = Some(SIZES_PX.0);
            first.down_px = Some(SIZES_PX.1);
        }
        Self {
            sample,
            timeline: None,
            view,
            layout,
            live: None,
            grow: false,
            global: None,
            sizes,
            bodies: false,
            entries: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("wheel: time · drag: select · Shift: extend · Ctrl+drag: scrub · middle-drag: pan · right-drag: zoom · double-click: fit · hover a mark: its items")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.grow, "a run being written grows");
            if let Some(t) = &self.timeline {
                ui.label(format!("catalogue version {}, {} tracks", t.tracks().version(), t.tracks().facts().len()));
            }
        });
        if let (true, Ok(s)) = (self.sizes, &self.sample) {
            let def = self.layout.lane(s.tracks[0]);
            let px = |v: Option<u16>| v.map_or_else(|| "default".to_owned(), |v| format!("{v} pt"));
            ui.label(
                RichText::new(format!(
                    "first track: row {} with time across, column {} with time down",
                    px(def.and_then(|d| d.across_px)),
                    px(def.and_then(|d| d.down_px))
                ))
                .font(theme.ui_font())
                .color(theme.colors.ink2),
            );
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
    }

    /// Pushes the live run's items for this frame, starting it on first use.
    fn grow(&mut self) -> Result<(), String> {
        let Ok(sample) = &self.sample else { return Ok(()) };
        if !self.grow {
            return Ok(());
        }
        let live = match &mut self.live {
            Some(l) => l,
            None => self.live.insert(sample.live("bus.live").map_err(|e| e.to_string())?),
        };
        live.push(LIVE_PER_FRAME).map_err(|e| e.to_string())
    }
}

/// Whether a page's widget kept its list in its last frame; true without one.
pub(super) fn settled(timeline: Option<&Timeline>) -> bool {
    timeline.is_none_or(Timeline::settled)
}

impl Page for StorePage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            // the sizes page starts with time down, then follows the gallery's switch
            self.layout.arrangement.orientation = if self.sizes && self.global.is_none() {
                eventfull_view::Orientation::Vertical
            } else {
                global
            };
            self.global = Some(global);
        }
        self.controls(ui, &g.theme);
        if let Err(e) = self.grow() {
            self.error = Some(e);
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view);
            if let Some(entries) = &self.entries {
                entries.attach(&mut t);
            }
            t
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "sample store",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().filter(|_| self.bodies).map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        self.error = match timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider) {
            Ok(out) => {
                if let (Some(entries), Some(chosen)) = (&self.entries, &out.lane_action) {
                    entries.choose(&chosen.id);
                }
                None
            }
            Err(e) => Some(e.to_string()),
        };
        if self.grow {
            ui.ctx().request_repaint();
        }
    }
}
