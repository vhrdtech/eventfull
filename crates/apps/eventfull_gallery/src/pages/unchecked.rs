//! The unchecked groups page (CORE-151): bursts of large items in two runs of their own store each, one just
//! opened, the other after a read of every item's times as a zoom in takes them; each lane's widest group's card
//! beside. A group counted from chunks no read has checked is drawn as any group; its card says so.

use egui::{RichText, Ui, UiBuilder};
use eventfull_samples::{Item, StoredEvents, ns_clock};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, Ticks};
use eventfull_timeline::card::{self, ItemsCard};
use eventfull_timeline::cut;
use eventfull_timeline::events;
use eventfull_timeline::surface::Body;
use eventfull_view::card::GroupCard;
use eventfull_view::decode::{Decoders, Group, LaneDecoder, Tooltip};
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, Glyph, GroupGlyph, Mark};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{ViewState, Window};

use super::events::can;
use super::panel::{Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Groups over unchecked chunks",
        group: "Elements",
        element: "Event lane",
        order: 206,
        story: Story {
            problem: "A run opened from its file holds chunks no read has checked yet: a group's count comes from the \
                      stored item tree. Every such group was hatched and labelled \"unchecked\", a read state nobody can \
                      act on, and a zoom in and back never cleared it on large items, whose times are read apart.",
            setup: "Two runs of the same 16 bursts of 4 096 items, a chunk of 256 KiB each, each run in a store of its \
                    own: one just opened, the other after every item's times were read, as a zoom in reads them.",
            try_it: "Compare the two lanes: both draw their groups alike, counts alone. The cards below say how far each \
                     lane's widest group was read: counted from chunks no read has checked, or nothing once its times \
                     were read.",
            solution: "A read of times alone checks each chunk's head and time columns against their CRCs and records \
                       that as the chunk's verdict, so a count from them is checked. The lane draws such a group as any; \
                       only flags left unread that would change the glyph stay hatched. The card keeps the read state.",
        },
        make: || Box::new(UncheckedPage::new()),
    }
}

/// Bursts in each run.
const BURSTS: u64 = 16;
/// Items in a burst, a chunk's worth: under a point, so the store counts a burst from its item tree, no chunk read.
const BURST_ITEMS: u64 = 4096;
/// From one burst to the next, in nanoseconds.
const BURST_EVERY: Ticks = Ticks(400_000_000);
/// From one item of a burst to the next, in nanoseconds.
const ITEM_EVERY: Ticks = Ticks(1_000);
/// Bytes of an item's payload, which no codec makes smaller: a chunk holds 256 KiB, read for its times apart from
/// its payloads.
const PAYLOAD_BYTES: usize = 64;
/// Items a card lists.
const CARD_ITEMS: u64 = 4;
/// The window: the whole run, in seconds.
const SPAN: FloatSecs = FloatSecs::of(6.5);
/// The lane's thickness across, horizontal and vertical.
const LANE_PX: (f32, f32) = (40.0, 110.0);

/// Item `i` of a run: in burst `i / BURST_ITEMS`, its payload xorshift bytes seeded by `i`.
fn item(i: u64) -> Item {
    let (burst, at) = (i / BURST_ITEMS, i % BURST_ITEMS);
    let start = Tick(burst.cast_signed() * BURST_EVERY.0 + at.cast_signed() * ITEM_EVERY.0);
    let mut x = i.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let payload = (0..PAYLOAD_BYTES)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect();
    Item { start, end: start, flags: 0, payload }
}

/// One panel: its run, view and caption, and what it laid out last.
struct Panel {
    caption: &'static str,
    run: StoredEvents,
    view: ViewState,
    lane: Option<Result<EventLane, String>>,
}

impl Panel {
    /// A run of the bursts in a store of its own; with `times_read`, every item's times read once.
    fn new(caption: &'static str, times_read: bool) -> Result<Self, String> {
        let clock = ns_clock().map_err(|e| e.to_string())?;
        let run = StoredEvents::new(clock.clone(), "frames", (0..BURSTS * BURST_ITEMS).map(item)).map_err(|e| e.to_string())?;
        if times_read {
            let reads = run.reads().map_err(|e| e.to_string())?;
            for t in reads.own().iter_times(0..reads.len()) {
                t.map_err(|e| e.to_string())?;
            }
        }
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-0.1), SPAN).map_err(|e| e.to_string())?;
        let view = ViewState::new(clock, window).map_err(|e| e.to_string())?;
        Ok(Self { caption, run, view, lane: None })
    }

    /// The widest group laid out.
    fn widest(&self) -> Option<&Mark> {
        let lane = self.lane.as_ref()?.as_ref().ok()?;
        let groups = lane.marks.iter().filter(|m| matches!(m.glyph, Glyph::Group(_)));
        groups.max_by(|a, b| (a.along1 - a.along0).total_cmp(&(b.along1 - b.along0)))
    }

    /// "40 groups · 12 counted from chunks no read has checked · 0 hatched".
    fn status(&self) -> String {
        match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(r)) => {
                let groups = r.marks.iter().filter(|m| matches!(m.glyph, Glyph::Group(_)));
                let unchecked = groups.clone().filter(|m| m.unread > 0).count();
                let hatched = groups.clone().filter(|m| m.unknown).count();
                format!(
                    "{} groups · {unchecked} counted from chunks no read has checked · {hatched} hatched",
                    groups.count()
                )
            }
        }
    }
}

struct UncheckedPage {
    panels: Result<Vec<Panel>, String>,
    ruler_style: RulerStyle,
    head: HeadFit<(RulerStyle, Orientation)>,
}

impl UncheckedPage {
    fn new() -> Self {
        let panels = ["Just opened: no chunk read", "After zooming in and back: every item's times read"]
            .into_iter()
            .zip([false, true])
            .map(|(caption, read)| Panel::new(caption, read))
            .collect();
        Self { panels, ruler_style: RulerStyle::Compact, head: HeadFit::new() }
    }

    /// Each panel's widest group's card, side by side: its count, its rate and gaps, how far it was read. The items are
    /// read from the run whose times were read already, the same bursts, so no card read checks a chunk of the other.
    fn cards(&self, ui: &mut Ui, g: &Globals) {
        let Ok(panels) = &self.panels else { return };
        let theme = &g.theme;
        let tooltip = Tooltip::default();
        let bytes = Decoders::default().for_type(None);
        let Some(read) = panels.last().and_then(|p| p.run.reads().ok()) else {
            return;
        };
        ui.horizontal_top(|ui| {
            for p in panels {
                let Some(m) = p.widest() else { continue };
                let listed = m.ordinals.start..m.ordinals.end.min(m.ordinals.start + CARD_ITEMS);
                let items: Vec<_> = read.own().iter_times(listed).filter_map(Result::ok).collect();
                let mut held = Group::default();
                LaneDecoder::new(&bytes, &read).group(&m.ordinals, &mut held);
                let group = GroupCard::of(&held, p.view.clock());
                ui.vertical(|ui| {
                    ui.label(RichText::new(p.caption).font(theme.ui_font()).color(theme.colors.ink3));
                    let input = ItemsCard {
                        clock: p.view.clock(),
                        cursor: None,
                        point: None,
                        count: m.count,
                        group: Some(&group),
                        near: m.ordinals.start,
                        items: &items,
                        shown: &[],
                        tooltip: &tooltip,
                        checked: m.checked(),
                        unread: m.unread,
                    };
                    card::frame(theme).show(ui, |ui| card::items(ui, theme, &input));
                });
            }
        });
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let o = g.orientation;
        let look = (self.ruler_style, o);
        let head = self.head.len(look, head_limits(o));
        let lane_px = match o {
            Orientation::Horizontal => LANE_PX.0,
            Orientation::Vertical => LANE_PX.1,
        };
        let bands = Bands::new(ui.available_size(), &g.theme, o, (lane_px, head), self.ruler_style);
        let mut style = self.ruler_style;
        let Ok(panels) = self.panels.as_mut() else { return };
        let n = panels.len();
        scroll(ui, o, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("unchecked-panel", k)).max_rect(ui.max_rect()));
            if let Ok(Some(band)) = ruler_band(&child, g, slot.origin, &bands, &mut panel.view, ("frames", &mut style)) {
                let vo = view_orientation(o);
                let painter = child.painter();
                panel.lane = Some(lane(painter, &g.theme, (&band.axis, &band.clock), band.body, &panel.run, vo));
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

/// The event lane of `run` over `body`, with count labels.
fn lane(
    painter: &egui::Painter,
    theme: &eventfull_timeline::theme::Theme,
    (axis, clock): (&eventfull_view::TimeAxis, &eventfull_time::Clock),
    body: egui::Rect,
    run: &StoredEvents,
    vo: eventfull_view::Orientation,
) -> Result<EventLane, String> {
    let reads = run.reads().map_err(|e| e.to_string())?;
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let input = EventLaneInput {
        axis,
        clock,
        map: None,
        orientation: vo,
        across_px,
        flags: can(),
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    eventfull_view::events::layout(&reads, &input).map_err(|e| e.to_string())
}

impl Page for UncheckedPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        if let Err(e) = &self.panels {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.cards(ui, g);
        self.panels(ui, g);
    }
}
