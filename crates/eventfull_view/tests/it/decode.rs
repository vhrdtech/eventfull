//! Decoders by item type (TL-90) over a CAN run: a registered decoder gives an event lane its labels through `look`,
//! colour categories and tooltips, a group's up to 16 items; warm, it allocates nothing. With looks kept, each item's
//! payload is decoded once over the lane's layouts.

use core::ops::Range;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, frame2_zooms, name, write_labels};
use eventfull_view::decode::{Decoder, DecoderKind, Decoders, ItemLooks, ItemType, LaneDecoder, TOOLTIP_ITEMS_MAX, Tooltip};
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, Glyph, GroupGlyph, LabelKind};
use eventfull_view::{Orientation, Texts};

use crate::events::{LANE_PX, LINE_PX, PANEL_PX, axis, can, frame2, width};

/// CAN frames as `eventfull_samples` writes them, named as its decoder names them.
struct CanFrames;

impl Decoder for CanFrames {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        write_labels(payload, |a| out.list_fmt(a));
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        Some(write_labels(payload, |_| {}))
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Tooltip) {
        let mut first = true;
        write_labels(payload, |a| {
            if first {
                out.line("frame", a);
                first = false;
            }
        });
        out.line("bytes", format_args!("{}", payload.len()));
    }
}

/// The type the CAN frames are registered under: the samples name no type of their own.
fn can_type() -> ItemType {
    ItemType::new("samples", "can::Frame")
}

fn decoders() -> Decoders {
    let mut d = Decoders::default();
    d.register(can_type(), Arc::new(CanFrames));
    d
}

/// Frame 2's lane at zoom `z` (0 to 4), labelled through `lane`.
fn layout(z: usize, lane: &LaneDecoder<'_, '_>, reads: &eventfull_store::EventReads<'_>, out: &mut EventLane) {
    let zoom = *frame2_zooms(2).get(z).expect("zooms 0 to 4");
    let a = axis(frame2().clock(), zoom.start.get(), zoom.span.get(), PANEL_PX);
    let flags = can();
    let look = |ordinal: u64, flags: u32, texts: &mut Texts| lane.look(ordinal, flags, texts);
    let input = EventLaneInput {
        axis: &a,
        clock: frame2().clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout_into(reads, &input, None, out).expect("a lane");
}

#[test]
fn registered_decoder_labels_the_lane() {
    let decoders = decoders();
    let track = decoders.for_type(Some(&can_type()));
    assert_eq!(track.kind(), DecoderKind::Registered);
    let reads = frame2().reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mut out = EventLane::default();
    layout(4, &lane, &reads, &mut out);
    let items: Vec<_> = out.labels.iter().filter(|l| l.kind == LabelKind::Item).collect();
    assert!(!items.is_empty(), "frames alone at 1.4 ms are labelled");
    for l in items {
        let m = out.marks.iter().find(|m| m.along0 <= l.reach.1 && l.reach.0 <= m.along1).expect("the label's mark");
        let named = name(&reads.payload(m.ordinals.start).expect("a read").expect("a payload"));
        assert!(named.labels.iter().any(|t| t == out.text(l)), "{:?} is one of {:?}", out.text(l), named.labels);
    }
}

#[test]
fn category_comes_from_the_payload() {
    let decoders = decoders();
    let track = decoders.for_type(Some(&can_type()));
    let reads = frame2().reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mask = (1u32 << CATEGORY_WIDTH) - 1;
    for ordinal in 0..64 {
        let flags = reads.times(ordinal).expect("a read").expect("an item").flags;
        let written = ((flags >> CATEGORY_SHIFT) & mask) as u8;
        assert_eq!(lane.category(ordinal).expect("a read"), Some(written), "item {ordinal}");
    }
    assert_eq!(lane.category(reads.end_ordinal()).expect("a read"), None, "past the end");
}

#[test]
fn group_tooltip_lists_the_items_near_one() {
    let decoders = decoders();
    let track = decoders.for_type(Some(&can_type()));
    let reads = frame2().reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mut out = EventLane::default();
    layout(0, &lane, &reads, &mut out);
    let group = out
        .marks
        .iter()
        .find(|m| matches!(m.glyph, Glyph::Group(_)) && m.count > TOOLTIP_ITEMS_MAX as u64)
        .expect("a big group in the whole run");
    let mut tip = Tooltip::default();
    let Range { start, end } = group.ordinals;
    let max = TOOLTIP_ITEMS_MAX as u64;
    let middle = start.midpoint(end);
    for (near, first) in [
        (start, start),
        (middle, (middle - max / 2).min(end - max)),
        (end - 1, end - max),
        (end + 5, end - max),
    ] {
        lane.tooltip(start..end, near, &mut tip).expect("reads");
        assert_eq!(tip.items().len(), TOOLTIP_ITEMS_MAX, "near {near} of {start}..{end}");
        assert_eq!(tip.more(), end - start - max);
        for (k, item) in tip.items().enumerate() {
            assert_eq!(item.ordinal(), first + k as u64, "near {near} of {start}..{end}");
            let named = name(&reads.payload(item.ordinal()).expect("a read").expect("a payload"));
            let lines: Vec<_> = item.lines().collect();
            assert_eq!(lines.first().map(|l| l.1), named.labels.first().map(String::as_str), "{lines:?}");
        }
    }
    lane.tooltip(start..start + 1, start, &mut tip).expect("reads");
    assert_eq!((tip.items().len(), tip.more()), (1, 0), "a lone item's tooltip");
}

#[test]
fn unregistered_type_falls_back_to_hex() {
    let decoders = decoders();
    let track = decoders.for_type(Some(&ItemType::new("samples", "can::Other")));
    assert_eq!(track.kind(), DecoderKind::Bytes);
    let reads = frame2().reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mut texts = Texts::default();
    lane.look(0, 0, &mut texts);
    let payload = reads.payload(0).expect("a read").expect("a payload");
    let want = format!("{} B", payload.len());
    assert_eq!(texts.list(texts.list_since(0)).last(), Some(want.as_str()));
}

#[test]
fn warm_labels_and_tooltips_allocate_nothing() {
    let decoders = decoders();
    let track = decoders.for_type(Some(&can_type()));
    let reads = frame2().reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mut texts = Texts::default();
    let mut tip = Tooltip::default();
    let ordinals = 0..40;
    let run = |texts: &mut Texts, tip: &mut Tooltip| {
        texts.clear();
        for o in ordinals.clone() {
            lane.look(o, 0, texts);
        }
        lane.tooltip(ordinals.clone(), ordinals.start, tip).expect("reads");
    };
    run(&mut texts, &mut tip);
    let before = crate::alloc::count();
    run(&mut texts, &mut tip);
    let labels = crate::alloc::count() - before;
    assert_eq!(texts.list(texts.list_since(0)).len(), 40 * 3, "three labels a frame");
    assert_eq!(tip.items().len(), TOOLTIP_ITEMS_MAX);
    assert_eq!(labels, 0, "warm labels and tooltip");
}

/// [CanFrames], counting the payloads it decodes for labels and categories.
#[derive(Default)]
struct Counted(AtomicUsize);

impl Decoder for Counted {
    fn labels(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Texts) {
        self.0.fetch_add(1, Ordering::Relaxed);
        CanFrames.labels(payload, flags, digits, out);
    }

    fn category(&self, payload: &[u8], flags: u32) -> Option<u8> {
        self.0.fetch_add(1, Ordering::Relaxed);
        CanFrames.category(payload, flags)
    }

    fn tooltip(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Tooltip) {
        CanFrames.tooltip(payload, flags, digits, out);
    }
}

/// The lane laid out again, as each frame of a drag does, labels and colours its items from the looks kept: each
/// item decoded once, its labels and category the ones decoded without looks. Warm, its labels allocate nothing.
#[test]
fn kept_looks_decode_each_item_once() {
    let counted = Arc::new(Counted::default());
    let mut d = Decoders::default();
    d.register(can_type(), Arc::clone(&counted) as Arc<dyn Decoder>);
    let track = d.for_type(Some(&can_type()));
    let reads = frame2().reads().expect("reads");
    let looks = RefCell::new(ItemLooks::default());
    let kept = LaneDecoder::new(&track, &reads).with_looks(&looks);
    let plain = LaneDecoder::new(&track, &reads);

    let mut first = EventLane::default();
    layout(4, &kept, &reads, &mut first);
    let lone: Vec<u64> = first.marks.iter().filter(|m| m.count == 1).map(|m| m.ordinals.start).collect();
    assert!(!lone.is_empty(), "frames alone at 1.4 ms");
    let categories: Vec<_> = lone.iter().map(|o| kept.category(*o).expect("a read")).collect();
    let decoded = counted.0.swap(0, Ordering::Relaxed);
    assert_eq!(decoded, 2 * looks.borrow().len(), "labels and category of each item, from one read of its payload");

    let mut again = EventLane::default();
    layout(4, &kept, &reads, &mut again);
    let mut texts = Texts::default();
    let label = |texts: &mut Texts| {
        texts.clear();
        for o in &lone {
            kept.look(*o, 0, texts);
        }
    };
    label(&mut texts);
    let before = crate::alloc::count();
    label(&mut texts);
    let warm = crate::alloc::count() - before;
    assert_eq!(lone.iter().map(|o| kept.category(*o).expect("a read")).collect::<Vec<_>>(), categories);
    assert_eq!(counted.0.swap(0, Ordering::Relaxed), 0, "no item decoded again");
    assert_eq!(warm, 0, "warm labels from kept looks");

    let mut fresh = EventLane::default();
    layout(4, &plain, &reads, &mut fresh);
    let texts = |l: &EventLane| l.labels.iter().map(|x| l.text(x).to_owned()).collect::<Vec<_>>();
    assert_eq!(texts(&again), texts(&fresh), "the labels kept are the ones decoded");
    assert_eq!(lone.iter().map(|o| plain.category(*o).expect("a read")).collect::<Vec<_>>(), categories);
}
