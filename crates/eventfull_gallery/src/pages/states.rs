//! The state bands page (TL-46): a robot's drive mode as a state track, each mode a band from its start to the next
//! mode's, coloured by its value, the whole run and up close where the mode chatters.

use egui::{Ui, UiBuilder};
use eventfull_samples::{Item, StoredEvents, ns_clock};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, Ticks};
use eventfull_timeline::cut;
use eventfull_timeline::events;
use eventfull_timeline::surface::Body;
use eventfull_view::events::{EventLane, EventLayers, Glyph, StateLaneInput};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{Texts, ViewState, Window};

use super::panel::{Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "States as bands",
        group: "Elements",
        element: "Event lane",
        order: 207,
        story: Story {
            problem: "A robot records its drive mode as a state track: each item is the mode from its time on. Drawn as \
                      event ticks, the lane shows when the mode changed but not which mode was in force between \
                      the ticks.",
            setup: "A drive mode over 8 s: idle, explore (written twice), return, a burst of ten changes within 4 ms, \
                    run, done; the run ends at 8 s. The whole run, then up close on the burst.",
            try_it: "Read each band's mode inside it. Find the burst at 5 s: zoomed out it is one dark mark, as ten \
                     modes start within a point. Compare the panel up close, where each mode has its band.",
            solution: "The lane draws the mode in force at its start, then each next one, as a band to the next mode's \
                       start; equal neighbours merge and the last runs to the run's end. A colour comes from the \
                       decoder or the value's bytes. Modes starting within one point become one mark, so a frame reads \
                       a few items a point, never the whole track.",
        },
        make: || Box::new(StatesPage::new()),
    }
}

/// Where the run ends, in nanoseconds.
const END: Tick = Tick(8_000_000_000);
/// The burst's first change, in nanoseconds, and the time between its changes.
const BURST: Ticks = Ticks(5_000_000_000);
const BURST_EVERY: Ticks = Ticks(400_000);
/// The lane's thickness across, horizontal and vertical.
const LANE_PX: (f32, f32) = (28.0, 110.0);

/// The drive mode's items: (start in nanoseconds, mode).
fn modes() -> Vec<(i64, &'static str)> {
    let mut v = vec![
        (0, "idle"),
        (1_000_000_000, "explore"),
        (2_500_000_000, "explore"),
        (4_000_000_000, "return"),
    ];
    v.extend((0..10).map(|k| (BURST.0 + k * BURST_EVERY.0, if k % 2 == 0 { "explore" } else { "return" })));
    v.extend([(BURST.0 + 10 * BURST_EVERY.0, "run"), (7_000_000_000, "done")]);
    v
}

/// One panel: its caption and view, and what it laid out last.
struct Panel {
    caption: &'static str,
    view: ViewState,
    lane: Option<Result<EventLane, String>>,
}

impl Panel {
    /// "6 bands · 1 mixed · 5 labels".
    fn status(&self) -> String {
        match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(r)) => {
                let mixed = r.marks.iter().filter(|m| matches!(m.glyph, Glyph::State { mixed: true })).count();
                format!("{} bands · {mixed} mixed · {} labels", r.marks.len() - mixed, r.labels.len())
            }
        }
    }
}

struct StatesPage {
    run: Result<StoredEvents, String>,
    panels: Vec<Panel>,
    ruler_style: RulerStyle,
    head: HeadFit<(RulerStyle, Orientation)>,
}

impl StatesPage {
    fn new() -> Self {
        let run = ns_clock().map_err(|e| e.to_string()).and_then(|clock| {
            let items = modes().into_iter().map(|(t, m)| Item {
                start: Tick(t),
                end: Tick(t),
                flags: 0,
                payload: m.as_bytes().to_vec(),
            });
            StoredEvents::new(clock, "drive.mode", items).map_err(|e| e.to_string())
        });
        let panels = match &run {
            Ok(r) => [
                ("The whole run: a burst of modes within a point is one mark", -0.2, 8.6),
                ("Up close on the burst", 4.9985, 0.007),
            ]
            .into_iter()
            .filter_map(|(caption, start_s, span_s)| {
                let w = Window::new(AxisAnchor::new(r.clock().key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).ok()?;
                let view = ViewState::new(r.clock().clone(), w).ok()?;
                Some(Panel { caption, view, lane: None })
            })
            .collect(),
            Err(_) => Vec::new(),
        };
        Self {
            run,
            panels,
            ruler_style: RulerStyle::Compact,
            head: HeadFit::new(),
        }
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let Ok(run) = &self.run else { return };
        let o = g.orientation;
        let look = (self.ruler_style, o);
        let head = self.head.len(look, head_limits(o));
        let lane_px = match o {
            Orientation::Horizontal => LANE_PX.0,
            Orientation::Vertical => LANE_PX.1,
        };
        let bands = Bands::new(ui.available_size(), &g.theme, o, (lane_px, head), self.ruler_style);
        let mut style = self.ruler_style;
        let panels = &mut self.panels;
        let n = panels.len();
        scroll(ui, o, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("states-panel", k)).max_rect(ui.max_rect()));
            if let Ok(Some(band)) = ruler_band(&child, g, slot.origin, &bands, &mut panel.view, ("drive.mode", &mut style)) {
                let vo = view_orientation(o);
                let painter = child.painter();
                panel.lane = Some(lane(painter, &g.theme, (&band.axis, &band.clock), band.body, run, vo));
                if let Some(Ok(r)) = &panel.lane {
                    cut::show(&child, &g.paint_lane(painter, band.body, vo, Body::Events(r)));
                }
            }
            caption_ui(ui, slot.caption, &g.theme, panel.caption, &panel.status(), o);
        });
        self.head.settle(ui, look, bands.need.get(), head_limits(o));
        self.ruler_style = style;
    }
}

/// The state lane of `run` over `body`, each mode named by its text.
fn lane(
    painter: &egui::Painter,
    theme: &eventfull_timeline::theme::Theme,
    (axis, clock): (&eventfull_view::TimeAxis, &eventfull_time::Clock),
    body: egui::Rect,
    run: &StoredEvents,
    vo: eventfull_view::Orientation,
) -> Result<EventLane, String> {
    let reads = run.reads().map_err(|e| e.to_string())?;
    let look = |o: u64, _: u32, out: &mut Texts| {
        // a mode that does not read gets no label
        reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).ok();
    };
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let input = StateLaneInput {
        axis,
        clock,
        map: None,
        across_px,
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        category: &|_| None,
        end: Some(END),
        unknown: &[],
    };
    let mut lane = EventLane::default();
    eventfull_view::events::layout_states_into(EventLayers::One(&reads), &input, &mut lane).map_err(|e| e.to_string())?;
    Ok(lane)
}

impl Page for StatesPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        if let Err(e) = &self.run {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.panels(ui, g);
    }
}
