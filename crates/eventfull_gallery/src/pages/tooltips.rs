//! The tooltips page (TL-144): an item's tooltip as a card, beside the plain lines it replaced. Packets of the sample
//! video, a CAN frame and a group of packets, each decoded by the decoders a timeline uses.

use egui::{Frame, RichText, ScrollArea, Ui};
use eventfull_core::FrameType;
use eventfull_datagen::can::{Fault, Frame as CanFrame};
use eventfull_samples::media::{VideoPacket, video_packets};
use eventfull_store::ItemTimes;
use eventfull_time::{Clock, Tick};
use eventfull_timeline::card::{self, ItemsCard};
use eventfull_timeline::theme::Theme;
use eventfull_view::decode::{Decoders, Tooltip, TrackDecoder, packet_type};
use eventfull_view::events::Checked;

use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Item tooltips",
        group: "Assembly",
        element: "Tooltips",
        order: 970,
        story: Story {
            problem: "A tooltip was a column of small plain lines: an item's number and time, then every decoded name \
                      and value in the same grey. A frame's type, its size and its stamps read alike, and a group of \
                      items was a long list of numbers.",
            setup: "Packets of the sample video, an IDR and a B picture, a CAN frame and a group of 40 packets, each \
                    decoded by the decoders a timeline uses. Left of each: the plain lines; right: the card.",
            try_it: "Compare a pair: the card's title names the item in its colour, groups gather its rows, the size \
                     reads in kB with a bar, units and names step back. Rest the pointer on an item of a timeline to see \
                     the same card.",
            solution: "A decoder gives a title, headings, units and marks (a colour category, a size bar) beside its \
                       rows, into the same kept buffer as before: a warm hover allocates nothing more. One card painter \
                       draws every tooltip and the info window.",
        },
        make: || Box::new(TooltipsPage::new()),
    }
}

/// Between two examples, in points.
const PAIR_GAP_PX: f32 = 16.0;
/// Items in the group shown.
const GROUP_ITEMS: u64 = 40;
/// Frames of video decoded for the page: one group of pictures and some.
const VIDEO_FRAMES: u64 = 45;

/// One example: what it is, and the item card's inputs.
struct Example {
    name: &'static str,
    count: u64,
    items: Vec<ItemTimes>,
    shown: Vec<Option<Tick>>,
    tooltip: Tooltip,
}

struct TooltipsPage {
    clock: Option<Clock>,
    examples: Result<Vec<Example>, String>,
}

impl TooltipsPage {
    fn new() -> Self {
        Self { clock: eventfull_samples::ns_clock().ok(), examples: examples() }
    }
}

/// The page's examples: an IDR and a B packet, a CAN frame, a group of packets.
fn examples() -> Result<Vec<Example>, String> {
    let packets = video_packets(VIDEO_FRAMES).map_err(|e| e.to_string())?;
    let video = Decoders::default().for_type(Some(&packet_type()));
    let first_of = |t: FrameType| packets.iter().position(|p| p.frame_type == t).ok_or("no such frame");
    let idr = first_of(FrameType::Idr)?;
    let b = first_of(FrameType::B)?;
    let mut out = vec![packet_example("An IDR packet", &video, &packets, idr..idr + 1)];
    let frame = CanFrame {
        start: 1_250_000,
        end: 1_480_000,
        id: 0x123,
        data: vec![0x10, 0x27, 0x64, 0x00],
        fault: Fault::None,
    };
    let item = eventfull_samples::can::item(&frame);
    let mut tooltip = Tooltip::default();
    tooltip.item(0);
    eventfull_sample_decoders::can().tooltip(&item.payload, item.flags, &mut tooltip);
    out.push(Example {
        name: "A CAN frame",
        count: 1,
        items: vec![ItemTimes {
            ordinal: 0,
            start: item.start.0,
            end: item.end.0,
            flags: item.flags,
        }],
        shown: Vec::new(),
        tooltip,
    });
    out.push(packet_example("A B packet", &video, &packets, b..b + 1));
    let group = 0..eventfull_view::decode::TOOLTIP_ITEMS_MAX;
    let mut g = packet_example("A group of packets", &video, &packets, group);
    g.count = GROUP_ITEMS;
    out.push(g);
    Ok(out)
}

/// Packets `range` of `packets`, decoded by `decoder`.
fn packet_example(name: &'static str, decoder: &TrackDecoder, packets: &[VideoPacket], range: std::ops::Range<usize>) -> Example {
    let mut tooltip = Tooltip::default();
    let mut items = Vec::new();
    let mut shown = Vec::new();
    for (i, p) in packets.iter().enumerate().skip(range.start).take(range.len()) {
        let ordinal = i as u64;
        tooltip.item(ordinal);
        decoder.tooltip(&p.payload, 0, &mut tooltip);
        let end = p.start.0 + eventfull_samples::media::VIDEO_FRAME_NS;
        items.push(ItemTimes { ordinal, start: p.start.0, end, flags: 0 });
        shown.push(Some(p.shown));
    }
    Example { name, count: range.len() as u64, items, shown, tooltip }
}

/// The plain lines a tooltip was before TL-144: the count, each item's number and time, then each row as name and
/// value in one grey.
fn plain(ui: &mut Ui, theme: &Theme, clock: &Clock, e: &Example) {
    let line = |ui: &mut Ui, text: String, ink| {
        ui.label(RichText::new(text).font(theme.tick_font()).color(ink));
    };
    let at = |t: i64| {
        clock
            .display(Tick(t), eventfull_time::Rounding::NearestEven)
            .map_or_else(|| t.to_string(), |s| s.to_string())
    };
    if e.count > 1 {
        ui.label(RichText::new(format!("{} items", e.count)).font(theme.label_font()).strong());
    }
    for (i, it) in e.items.iter().enumerate() {
        let from = e.shown.get(i).copied().flatten().map_or(it.start, |s| s.0);
        line(ui, format!("#{}  {} .. {}", it.ordinal, at(from), at(from + it.end - it.start)), theme.colors.ink);
        for d in e.tooltip.items().filter(|d| d.ordinal() == it.ordinal) {
            for r in d.rows() {
                let unit = if r.unit.is_empty() { String::new() } else { format!(" {}", r.unit) };
                line(ui, format!("    {}  {}{unit}", r.name, r.value), theme.colors.ink2);
            }
        }
    }
    if e.count > e.items.len() as u64 {
        // spirit-level: allow(ui-more-count) expires=2027-06-30 the old tooltip's last line, shown as it was for comparison
        line(ui, format!("and {} more", e.count - e.items.len() as u64), theme.colors.ink3);
    }
}

/// `e` before, as plain lines, and after, as a card.
fn example(ui: &mut Ui, theme: &Theme, clock: &Clock, e: &Example) {
    ui.vertical(|ui| {
        ui.label(RichText::new("before: plain lines").font(theme.ui_font()).color(theme.colors.ink3));
        Frame::popup(ui.style()).show(ui, |ui| plain(ui, theme, clock, e));
    });
    ui.vertical(|ui| {
        ui.label(RichText::new("after: a card").font(theme.ui_font()).color(theme.colors.ink3));
        let input = ItemsCard {
            clock,
            count: e.count,
            items: &e.items,
            shown: &e.shown,
            tooltip: &e.tooltip,
            checked: Checked::Read,
            unread: 0,
        };
        Frame::popup(ui.style()).show(ui, |ui| card::items(ui, theme, &input));
    });
}

impl Page for TooltipsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let theme = &g.theme;
        let (Some(clock), Ok(examples)) = (&self.clock, &self.examples) else {
            let why = self.examples.as_ref().err().map_or("no clock", String::as_str);
            ui.label(RichText::new(format!("No examples: {why}")).color(theme.colors.error));
            return;
        };
        ScrollArea::both().show(ui, |ui| {
            for pair in examples.chunks(2) {
                ui.horizontal_top(|ui| {
                    for e in pair {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(e.name).font(theme.caption_font()).color(theme.colors.ink));
                            ui.horizontal_top(|ui| example(ui, theme, clock, e));
                        });
                        ui.add_space(PAIR_GAP_PX);
                    }
                });
                ui.add_space(PAIR_GAP_PX);
            }
        });
    }
}
