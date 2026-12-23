//! A packet track's lane (TL-124): the default decoders label packets by frame type and size, colour them by frame
//! type, and give their timestamps, group and setup in a tooltip; a keys track's items name their keyframe.

use eventfull_core::{
    FrameType, Key, PACKET_PATH, PacketOwned, Ratio32, RunId, StreamKind, StreamMediaOwned, StreamParamsOwned, StreamSetupOwned, Tick,
    VideoParamsOwned,
};
use eventfull_samples::{Item, events_run, ns_clock};
use eventfull_view::card::{Mark, Row};
use eventfull_view::decode::{DecoderKind, Decoders, LaneDecoder, Tooltip, key_type, packet_type};
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph, LabelKind};
use eventfull_view::{Orientation, Texts};
use shrink_wrap::prelude::*;

use crate::events::{LANE_PX, LINE_PX, PANEL_PX, axis, width};

/// A frame every 1/30 s, in ns.
const FRAME_NS: i64 = 33_333_333;

/// Frames from one IDR picture to the next.
const GOP: u64 = 10;

/// The stream's parameters, on its first packet.
fn setup() -> StreamSetupOwned {
    StreamSetupOwned {
        origin_ns: 0,
        params: StreamParamsOwned {
            index: 0,
            kind: StreamKind::Video,
            codec: "h264".into(),
            codec_tag: 0,
            time_base: Ratio32 { num: 1, den: 90_000 },
            extradata: vec![1, 2, 3],
            bit_rate: 0,
            bits_per_coded_sample: 0,
            bits_per_raw_sample: 8,
            profile: 100,
            level: 40,
            side_data: Vec::new(),
            media: StreamMediaOwned::Video(VideoParamsOwned {
                width: 1920,
                height: 1080,
                format: Some("yuv420p".into()),
                sample_aspect: Ratio32 { num: 1, den: 1 },
                frame_rate: Some(Ratio32 { num: 30, den: 1 }),
                field_order: 1,
                color_range: 1,
                color_primaries: 1,
                color_trc: 1,
                color_space: 1,
                chroma_location: 1,
                video_delay: 0,
            }),
        },
    }
}

/// Packet `i`: an IDR picture every [GOP] packets of 12 345 bytes, P pictures of 2 000 to 2 999 bytes between.
fn packet(i: u64) -> PacketOwned {
    let idr = i.is_multiple_of(GOP);
    let len = if idr {
        12_345
    } else {
        2_000 + usize::try_from(i * 37 % 1_000).expect("small")
    };
    let mut padded = vec![0x5a; len];
    padded.resize(len + eventfull_core::PACKET_PADDING, 0);
    let tick = i.cast_signed() * FRAME_NS;
    PacketOwned {
        pts: Some(i.cast_signed() * 3_000),
        dts: Some(i.cast_signed() * 3_000),
        duration: 3_000,
        frame: Some(Tick(tick)),
        frame_type: if idr { FrameType::Idr } else { FrameType::P },
        keyframe: idr,
        group: Some(i / GOP * GOP),
        setup_item: 0,
        setup: (i == 0).then(setup),
        side_data: Vec::new(),
        padded,
    }
}

fn items() -> Vec<Item> {
    (0..60u64)
        .map(|i| {
            let start = Tick(i.cast_signed() * FRAME_NS);
            let payload = packet(i).to_ww_bytes_owned().expect("a packet's bytes");
            Item { start, end: Tick(start.0 + FRAME_NS), flags: 0, payload }
        })
        .collect()
}

#[test]
fn a_packet_track_reads_as_frame_types_and_sizes() {
    let decoders = Decoders::default();
    let ty = eventfull_core::type_ref_owned(PACKET_PATH);
    let track = decoders.for_track(&eventfull_core::ItemsOwned::ShrinkWrap(ty));
    assert_eq!(track.kind(), DecoderKind::Registered, "eventfull's own packet type has a decoder by default");
    let run = events_run(ns_clock().expect("a clock"), "src.video", items()).expect("a run");
    let reads = run.reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    // 0.4 s across the panel: 12 packets, room for the long labels
    let a = axis(run.clock(), 0.0, 0.4, PANEL_PX);
    let flags = FlagTable::default();
    let look = |ordinal: u64, flags: u32, texts: &mut Texts| lane.look(ordinal, flags, texts);
    let input = EventLaneInput {
        axis: &a,
        clock: run.clock(),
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
    let mut out = EventLane::default();
    events::layout_into(&reads, &input, None, &mut out).expect("a lane");
    let labels: Vec<&str> = out.labels.iter().filter(|l| l.kind == LabelKind::Item).map(|l| out.text(l)).collect();
    assert!(labels.len() >= 10, "packets alone are labelled: {labels:?}");
    assert_eq!(labels.first(), Some(&"IDR 12.3 kB"), "{labels:?}");
    assert!(labels.iter().skip(1).take(9).all(|l| l.starts_with("P 2.") && l.ends_with(" kB")), "{labels:?}");
    assert_eq!(lane.category(0).expect("a read"), Some(0), "an IDR picture's colour");
    assert_eq!(lane.category(1).expect("a read"), Some(2), "a P picture's colour");

    packet_tooltips(&lane);
}

/// The tooltip of the first packet, an IDR picture, and of packet 13: titled, grouped, sized in kB to the readout's
/// four digits with a bar.
fn packet_tooltips(lane: &LaneDecoder<'_, '_>) {
    let mut tip = Tooltip::default();
    lane.tooltip(0..1, 0, &mut tip).expect("reads");
    let item = tip.items().next().expect("the packet");
    assert_eq!(item.title(), Some(("IDR frame", Mark::Category(0))), "titled by its frame type, in its colour");
    let lines: Vec<(&str, &str)> = item.lines().collect();
    for want in [
        ("type", "IDR"),
        ("size", "~12.34"),
        ("pts", "0"),
        ("keyframe", "yes"),
        ("group", "from item 0"),
        ("setup", "here: h264 1920x1080"),
        ("time base", "1/90000"),
    ] {
        assert!(lines.contains(&want), "{want:?} in {lines:?}");
    }
    let card = item.quick();
    assert_eq!(card.key.map(|k| (k.value, k.unit)), Some(("~12.34", "kB")), "its size at the title's right");
    let fields: Vec<&str> = card.fields.iter().flatten().map(|r| r.name).collect();
    assert_eq!(fields, ["pts", "duration", "keyframe"], "the main fields first, none the title says");
    assert_eq!(card.last, None, "the first of its kind");
    let rows: Vec<Row<'_>> = item.rows().collect();
    let headings: Vec<&str> = rows.iter().filter_map(|r| r.heading).collect();
    assert_eq!(headings, ["Frame", "Stamps", "Stream"]);
    let size = rows.iter().find(|r| r.name == "size").expect("its size");
    assert_eq!(size.unit, "kB");
    assert!(matches!(size.mark, Mark::Bar { fill_permille: 500..=700 }), "a 12 kB bar: {size:?}");
    assert_eq!(rows.iter().find(|r| r.name == "type").map(|r| r.mark), Some(Mark::Category(0)));
    let last = |ordinal: u64, tip: &mut Tooltip| {
        lane.tooltip(ordinal..ordinal + 1, ordinal, tip).expect("reads");
        let last = tip.items().next().and_then(|i| i.last());
        last.map(|l| (l.kind.to_owned(), l.at))
    };
    let shown = |i: i64| Tick(i * FRAME_NS);
    assert_eq!(last(20, &mut tip), Some(("IDR frame".to_owned(), shown(10))), "a group of pictures back");
    assert_eq!(last(11, &mut tip), Some(("P frame".to_owned(), shown(9))), "over the IDR picture between");
    lane.tooltip(13..14, 13, &mut tip).expect("reads");
    let lines: Vec<(&str, &str)> = tip.items().next().expect("the packet").lines().collect();
    assert!(lines.contains(&("group", "from item 10")) && lines.contains(&("setup", "item 0")), "{lines:?}");
}

#[test]
fn a_key_names_its_keyframe() {
    let decoders = Decoders::default();
    let track = decoders.for_type(Some(&key_type()));
    assert_eq!(track.kind(), DecoderKind::Registered);
    let key = Key {
        run: RunId { record: [7; 16], nonce: 0 },
        item: 120,
        frame_type: FrameType::Idr,
        ordinal: Some(3600),
    };
    let mut buf = [0u8; 64];
    let bytes = key.to_ww_bytes(&mut buf).expect("a key's bytes");
    let mut texts = Texts::default();
    track.labels(bytes, 0, &mut texts);
    let labels: Vec<&str> = texts.list(texts.list_since(0)).collect();
    assert_eq!(labels, ["IDR item 120", "IDR"]);
    assert_eq!(track.category(bytes, 0), Some(0));
    assert_eq!(decoders.for_type(Some(&packet_type())).kind(), DecoderKind::Registered);
}

#[test]
fn a_payload_that_is_no_packet_gets_no_label_and_says_so() {
    let decoders = Decoders::default();
    let track = decoders.for_type(Some(&packet_type()));
    let mut texts = Texts::default();
    track.labels(&[0xFF; 3], 0, &mut texts);
    assert_eq!(texts.list(texts.list_since(0)).count(), 0);
    let mut tip = Tooltip::default();
    track.tooltip(&[0xFF; 3], 0, &mut tip);
    let lines: Vec<(&str, &str)> = tip.items().next().expect("a line").lines().collect();
    assert!(lines.first().is_some_and(|(n, v)| *n == "packet" && v.starts_with("does not decode")), "{lines:?}");
}

/// Presentation numbers in decode order with two B-frames between references: 0 3 1 2 6 4 5 ..., [GOP] frames a group.
fn shown_order(n: u64) -> Vec<u64> {
    let mut order = Vec::new();
    for group in (0..n).step_by(usize::try_from(GOP).expect("small")) {
        order.push(group);
        let mut prev = group;
        while prev + 1 < group + GOP {
            let reference = (prev + 3).min(group + GOP - 1);
            order.push(reference);
            order.extend(prev + 1..reference);
            prev = reference;
        }
    }
    order
}

/// Packets with B-frames: packet `i` in decode order starts at its decode tick, a frame after the stream's first, and
/// shows at the tick of its presentation number.
fn reordered_items() -> Vec<Item> {
    shown_order(30)
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let mut p = packet(n);
            p.frame = Some(Tick((n.cast_signed() + 1) * FRAME_NS));
            p.frame_type = match n % GOP {
                0 => FrameType::Idr,
                k if k % 3 == 0 || k == GOP - 1 => FrameType::P,
                _ => FrameType::B,
            };
            let start = Tick(i64::try_from(i).expect("small") * FRAME_NS);
            let payload = p.to_ww_bytes_owned().expect("a packet's bytes");
            Item { start, end: Tick(start.0 + FRAME_NS), flags: 0, payload }
        })
        .collect()
}

/// TL-55: among pictures stored out of their order, the last of a kind is the last one stored before that also shows
/// before, at its presentation tick.
#[test]
fn the_last_picture_of_a_kind_shows_before() {
    let track = Decoders::default().for_type(Some(&packet_type()));
    let run = events_run(ns_clock().expect("a clock"), "src.video", reordered_items()).expect("a run");
    let reads = run.reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    let mut tip = Tooltip::default();
    let mut last = |ordinal: u64| {
        lane.tooltip(ordinal..ordinal + 1, ordinal, &mut tip).expect("reads");
        tip.items().next().and_then(|i| i.last()).map(|l| (l.kind.to_owned(), l.at))
    };
    let shown = |number: i64| Tick((number + 1) * FRAME_NS);
    // stored 0 3 1 2 6 4 5 9 7 8 10 ..., shown by number
    assert_eq!(last(2), None, "picture 1, the first B");
    assert_eq!(last(5), Some(("B frame".to_owned(), shown(2))), "picture 4, over the P picture stored between");
    assert_eq!(last(4), Some(("P frame".to_owned(), shown(3))), "picture 6");
    assert_eq!(last(10), Some(("IDR frame".to_owned(), shown(0))), "picture 10");
}

/// A packet lane draws each packet alone at its presentation tick, so a keyframe's key, at that tick too, sits on its
/// packet; in decode order each sits at its start (TL-142).
#[test]
fn packets_draw_at_their_presentation_ticks() {
    let decoders = Decoders::default();
    let track = decoders.for_type(Some(&packet_type()));
    let run = events_run(ns_clock().expect("a clock"), "src.video", reordered_items()).expect("a run");
    let reads = run.reads().expect("reads");
    let lane = LaneDecoder::new(&track, &reads);
    assert!(lane.moves(), "a packet may show elsewhere than its start");
    let a = axis(run.clock(), 0.0, 0.5, PANEL_PX);
    let flags = FlagTable::default();
    let look = |ordinal: u64, flags: u32, texts: &mut Texts| lane.look(ordinal, flags, texts);
    let shown_at = |ordinal: u64| lane.shown_at(ordinal);
    let lay_out = |shown_at: Option<&dyn Fn(u64) -> Option<Tick>>| {
        let input = EventLaneInput {
            axis: &a,
            clock: run.clock(),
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
            shown_at,
            explain: false,
            rows: None,
        };
        let mut out = EventLane::default();
        events::layout_into(&reads, &input, None, &mut out).expect("a lane");
        out
    };
    let shown = lay_out(Some(&shown_at));
    let order = shown_order(30);
    let alone: Vec<_> = shown.marks.iter().filter(|m| m.count == 1).collect();
    assert!(alone.len() >= 12, "0.5 s across: packets alone");
    for m in &alone {
        let n = *order.get(usize::try_from(m.ordinals.start).expect("small")).expect("a packet of the stream");
        assert_eq!(
            m.start,
            Tick((n.cast_signed() + 1) * FRAME_NS),
            "packet {} at its presentation tick",
            m.ordinals.start
        );
    }
    assert!(shown.marks.is_sorted_by(|a, b| a.along0 <= b.along0), "glyphs in order along");
    let idr = alone.iter().find(|m| m.ordinals.start == 10).expect("the second IDR alone");
    assert_eq!(idr.start, Tick(11 * FRAME_NS), "the IDR shows where its key is, a frame after it decodes");
    let labels: Vec<&str> = shown.labels.iter().filter(|l| l.kind == LabelKind::Item).map(|l| shown.text(l)).collect();
    assert!(labels.iter().any(|l| l.starts_with("B ")), "the moved packets keep their labels: {labels:?}");
    assert!(shown.labels.is_sorted_by(|a, b| a.along0 <= b.along0), "labels in order along");

    let decoded = lay_out(None);
    let idr = decoded.marks.iter().find(|m| m.ordinals.start == 10).expect("the IDR");
    assert_eq!(idr.start, Tick(10 * FRAME_NS), "in decode order, at its start");
}
