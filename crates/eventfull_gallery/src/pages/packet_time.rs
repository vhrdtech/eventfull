//! The packet track page (TL-142): a video stream's packets with B-frames and its keys, on one clock. A packet is
//! drawn at its presentation tick, so each IDR picture sits on its key; a switch, or the lane's menu, draws the
//! packets in decode order instead.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::events::ItemTime;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Packets on one clock",
        group: "Assembly",
        element: "Packet track",
        order: 950,
        story: Story {
            problem: "A video stream with B-frames decodes its pictures out of order: an IDR picture decodes two frames \
                      before it shows. Drawn at their decode times, the packets sit off the keys lane, whose keys are \
                      at the pictures' presentation times, and the IDR's key lands under a later packet.",
            setup: "Ten seconds of H.264 at 30 frames a second, an IDR picture every 30 frames, two B-frames between \
                    references: the packet track `src.video` in decode order and its keys track `src.video.keys`.",
            try_it: "Compare the IDR packet with the key under it. Tick decode order, or right-click the lane's name, to \
                     draw the packets at their decode times. Hover a packet: its tooltip gives both times.",
            solution: "The packet decoder says where each packet shows, its frame's presentation tick, and the lane \
                       draws an item alone there; groups stay where their items start. The lane's choice is saved in \
                       the layout.",
        },
        make: || Box::new(PacketTimePage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 11;
/// The window shown first, its start and span in seconds: around the second group's IDR picture, shown at 1.033 s.
const WINDOW_S: (f64, f64) = (0.8, 0.45);
/// The run a double-click fits, ns: the stream's ten seconds.
const RUN_NS: i64 = 10_000_000_000;

struct PacketTimePage {
    sample: Result<SampleStore, String>,
    timeline: Option<Result<Timeline, String>>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl PacketTimePage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW_S.0, WINDOW_S.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::with_video(SEED).map_err(|e| e.to_string());
        let mut layout = LayoutOwned::new("packet time");
        if let Ok(s) = &sample {
            // the stream's two lanes alone
            for t in s.tracks {
                layout.lane_mut(t).hidden = true;
            }
        }
        Self { sample, timeline: None, view, layout, global: None, error: None }
    }

    /// The video's packet track, its keys track after it in [SampleStore::more].
    fn video(&self) -> Option<eventfull_core::TrackId> {
        self.sample.as_ref().ok().and_then(|s| s.more.first().copied())
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        ui.label(
            RichText::new("wheel: time · drag: pan · right-click a lane's name: its menu · hover a packet: both its times")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(video) = self.video() {
            let lane = self.layout.lane_mut(video);
            let mut decode = lane.time == ItemTime::Start;
            if ui.checkbox(&mut decode, "decode order").changed() {
                lane.time = if decode { ItemTime::Start } else { ItemTime::Shown };
            }
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

impl Page for PacketTimePage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, g);
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self
            .timeline
            .get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string()));
        let Ok(timeline) = timeline else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "video packets",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        self.error = timeline
            .show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider)
            .err()
            .map(|e| e.to_string());
    }
}
