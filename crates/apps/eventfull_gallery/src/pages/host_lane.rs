//! The host-items lane page (TL-213, TL-214): a view lane of items the host holds in memory, laid out by the event
//! layout a track's lane uses. Zoomed out, its pieces merge into groups with their counts; zoomed in, each is a chip
//! with its name; each piece stays in its kind's row at every zoom. The head's card says what the rows are.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::lane_view::{LaneView, ViewAt, ViewCx, ViewHit, ViewPlace};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::events::{CountScale, EventLane, FlagTable, Focus, GroupGlyph, HostEvents, HostItem, HostLaneInput, HostRows};
use eventfull_view::{LayoutOwned, Orientation, Texts, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Host items lane",
        group: "Assembly",
        element: "View lane",
        order: 975,
        story: Story {
            problem: "A host holds items of its own, such as labels a person edits, and draws them on a lane. Drawing \
                      them itself, it stops at some zoom (\"zoom in\") or draws a mess, and rows it fills in the order \
                      the window meets the items jump when the window moves.",
            setup: "Six hundred pieces of a screen over two seconds, in bursts of thirty, each of one kind: chat, game, camera, overlay. \
                    The host holds them and hands them to the event layout with a row for each kind.",
            try_it: "Zoom out: the pieces merge into groups with their counts, none left out. Zoom in: each piece is a \
                     chip with its name. Watch a piece while zooming and panning: it keeps its kind's row. Rest on a \
                     chip: the host's card of it. Rest on the lane's head: what its rows are.",
            solution: "HostEvents writes the host's items into an events track of a store in memory, once per revision, \
                       and lays them out as a track's lane: bins, groups, labels, rows given by the host. The view hands \
                       the lane to the widget through LaneView::events, which draws it through the surface provider; \
                       pointing answers the host's ids. LaneView::head_tip adds to the head's card.",
        },
        make: || Box::new(HostLanePage::new()),
    }
}

/// The seed of the sample store the timeline opens.
const SEED: u64 = 29;
/// The run, ns.
const RUN: Ticks = Ticks(2_000_000_000);
/// The pieces the host holds.
const PIECES: u64 = 600;
/// Pieces in a burst, one every [PIECE].
const BURST: u64 = 30;
/// A piece's step in a burst, ns.
const PIECE: Ticks = Ticks(1_000_000);
/// The kinds, one row each, in this order across.
const KINDS: [&str; 4] = ["chat", "game", "camera", "overlay"];
/// The id the layout keeps the view under.
const PIECES_VIEW: &str = "gallery.host_pieces";

/// The kind of piece `id`: a fixed scramble, so the window meets the kinds in no order.
fn kind_of(id: u64) -> u16 {
    u16::try_from(id.wrapping_mul(2_654_435_761) >> 7 & 3).unwrap_or(0)
}

/// The host's pieces, each in its kind's row.
struct Pieces {
    host: HostEvents,
    focus: Option<Focus>,
}

impl Pieces {
    fn new() -> Result<Self, String> {
        let clock = eventfull_samples::ns_clock().map_err(|e| e.to_string())?;
        let mut host = HostEvents::new(clock);
        let bursts = i64::try_from(PIECES / BURST).unwrap_or(1);
        let items = (0..PIECES).map(|id| {
            let (burst, k) = (i64::try_from(id / BURST).unwrap_or(0), i64::try_from(id % BURST).unwrap_or(0));
            let start = Tick(burst * (RUN.0 / bursts) + k * PIECE.0);
            HostItem {
                start,
                end: Tick(start.0 + PIECE.0 / 2),
                flags: 0,
                id,
                row: kind_of(id),
            }
        });
        host.set(1, HostRows::Given(KINDS.map(str::to_owned).to_vec()), items).map_err(|e| e.to_string())?;
        Ok(Self { host, focus: None })
    }
}

impl LaneView for Pieces {
    fn name(&self) -> &'static str {
        "Pieces by kind"
    }

    fn place(&self) -> ViewPlace {
        ViewPlace { pinned: true, ..ViewPlace::default() }
    }

    fn across_px(&self, _theme: &Theme, _o: Orientation) -> f32 {
        88.0
    }

    fn rows(&self) -> u16 {
        self.host.rows()
    }

    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, _view: &mut ViewState) {
        let flags = FlagTable::default();
        let width = eventfull_timeline::events::label_width(ui.painter(), cx.theme);
        let look = |id: u64, _: u32, out: &mut Texts| {
            let kind = KINDS.get(usize::from(kind_of(id))).copied().unwrap_or_default();
            out.list_str(&format!("{kind} {id}"));
            out.list_str(&id.to_string());
        };
        let across = match cx.orientation {
            Orientation::Horizontal => cx.rect.height(),
            Orientation::Vertical => cx.rect.width(),
        };
        let input = HostLaneInput {
            axis: cx.axis,
            orientation: cx.orientation,
            across_px: f64::from(across),
            flags: &flags,
            glyph: GroupGlyph::default(),
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: eventfull_timeline::events::line_px(cx.theme),
            look: &look,
            rows_max: cx.rows.max(1),
            rows_open: true,
        };
        if self.host.layout(&input).is_err() {
            return;
        }
        self.focus = cx.pointer.and_then(|p| self.host.pointed((f64::from(p.along), f64::from(p.across)), 1.0));
    }

    fn events(&self) -> Option<(&EventLane, Option<Focus>)> {
        Some((self.host.lane(), self.focus))
    }

    fn hit(&self, _cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let ids = self.host.ids_at((f64::from(at.along), f64::from(at.across)), 1.0);
        let first = *ids.first()?;
        let kind = KINDS.get(usize::from(kind_of(first))).copied().unwrap_or_default();
        let title = if ids.len() == 1 {
            format!("{kind} {first}")
        } else {
            format!("{} pieces", ids.len())
        };
        Some(ViewHit {
            span: None,
            span_moment: None,
            items: Vec::new(),
            title,
            lines: vec![format!("host ids from {first}")],
        })
    }

    fn head_tip(&self, ui: &mut Ui, theme: &Theme) {
        ui.label(RichText::new("One row per kind, in this order: chat, game, camera, overlay").color(theme.colors.ink2));
    }
}

struct HostLanePage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    global: Option<Orientation>,
    error: Option<String>,
}

impl HostLanePage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::new(SEED).map_err(|e| e.to_string());
        Self {
            sample,
            timeline: None,
            view,
            layout: LayoutOwned::new("host items lane"),
            global: None,
            error: None,
        }
    }
}

impl Page for HostLanePage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        ui.label(
            RichText::new("zoom out: groups with counts · zoom in: each piece named · every piece keeps its kind's row")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        if self.timeline.is_none() {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view);
            match Pieces::new() {
                Ok(p) => t.set_view(PIECES_VIEW, Some(Box::new(p))),
                Err(e) => self.error = Some(e),
            }
            self.timeline = Some(t);
        }
        let Some(timeline) = self.timeline.as_mut() else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "host items lane",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        if let Err(e) = timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider) {
            self.error = Some(e.to_string());
        }
    }
}
