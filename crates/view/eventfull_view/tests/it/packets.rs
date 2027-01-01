//! The packet lane's layout (E14, frame v02): rows of decoded fields, the row rule's groups, errors on top, parts dropped
//! by width, equal ticks, long payloads and the inspector card, over CAN runs written to the real store.

use std::fmt::Write as _;
use std::sync::Arc;

use eventfull_datagen::can::{Fault, Frame};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{DATA_FROM, frame_of, message};
use eventfull_store::JoinedReads;
use eventfull_view::decode::{Decoder, Decoders, Direction, ItemType, Packet, Tooltip, TrackDecoder};
use eventfull_view::events::{BIN_PX, CountScale, LEVEL_MIN};
use eventfull_view::packets::{self, ELLIPSIS, PacketLane, PacketLaneInput, ROW_PX, RowRule};
use eventfull_view::{Texts, TimeAxis};

use exact_units::Magnitude;

use crate::events::{axis, can, frame2, run_of, width};

/// The CAN samples' frames as packets: id, message name and signals with units, bits and raw values, the data raw.
pub(crate) struct CanPackets;

impl Decoder for CanPackets {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        eventfull_samples::can::write_labels(payload, |a| out.list_fmt(a));
    }

    fn tooltip(&self, _payload: &[u8], _flags: u32, _digits: u8, _out: &mut Tooltip) {}

    fn packets(&self) -> bool {
        true
    }

    fn packet(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Packet) -> bool {
        let Some(f) = frame_of(payload) else { return false };
        out.set_id(format_args!("0x{:03X}", f.id));
        out.set_data(DATA_FROM..payload.len());
        match f.fault {
            Fault::Crc { stuff_bit } => out.set_note(format_args!("CRC error, stuff bit {stuff_bit}")),
            Fault::Form => out.set_note(format_args!("form error")),
            Fault::None | Fault::Warning => {}
        }
        let Some(m) = message(f.id) else { return true };
        out.set_name(format_args!("{}", m.name));
        out.set_direction(if m.tx { Direction::Tx } else { Direction::Rx });
        for s in m.signals.iter().filter(|s| s.raw(f.data).is_some()) {
            out.field(s.name, format_args!("{}", Value(s, f.data, false)), s.unit)
                .bits(s.bit_range())
                .raw(format_args!("{}", Value(s, f.data, true)));
        }
        true
    }
}

/// A signal's value in its data, or its raw value and scale, written without allocating.
struct Value<'a>(&'a eventfull_samples::can::Signal, &'a [u8], bool);

impl std::fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.2 {
            self.0.write_raw(self.1, f)
        } else {
            self.0.write_value(self.1, f)
        }
    }
}

pub(crate) fn decoder() -> TrackDecoder {
    let ty = ItemType::new("can", "Frame");
    let mut d = Decoders::default();
    d.register(ty.clone(), Arc::new(CanPackets));
    d.for_type(Some(&ty))
}

/// The packet lane of `run` over `a`, `across` wide.
pub(crate) fn lane(run: &EventsRun, a: &TimeAxis, across: f64, (rows, selected): (RowRule, Option<u64>)) -> PacketLane {
    let mut lane = PacketLane::default();
    let reads = run.reads().expect("reads");
    lay_out((run, &reads, &decoder()), a, across, (rows, selected), &mut lane);
    lane
}

/// Lays out the packet lane of `run` over `a` into `lane`, keeping its room.
pub(crate) fn lay_out(
    (run, reads, decoder): (&EventsRun, &JoinedReads<'_>, &TrackDecoder),
    a: &TimeAxis,
    across: f64,
    (rows, selected): (RowRule, Option<u64>),
    lane: &mut PacketLane,
) {
    static FLAGS: std::sync::OnceLock<eventfull_view::events::FlagTable> = std::sync::OnceLock::new();
    let input = PacketLaneInput {
        axis: a,
        clock: run.clock(),
        across_px: across,
        flags: FLAGS.get_or_init(can),
        scale: eventfull_view::events::CountScale::default(),
        rows,
        width: &width,
        selected,
    };
    packets::layout_into(reads, &input, decoder, None, lane).expect("a lane");
}

fn frame(t_us: i64, id: u16, data: &[u8], fault: Fault) -> Frame {
    Frame {
        start: t_us * 1000,
        end: t_us * 1000 + 260_000,
        id,
        data: data.to_vec(),
        fault,
    }
}

/// Seconds of the CRC error in frame 2's run.
fn crc_s() -> f64 {
    eventfull_samples::can::frame2_error(2).get()
}

/// At 100 ms around the CRC error, rows stand a line apart at least, groups take the rest, and the error has a row of
/// its own on top that no normal row's texts overlap.
#[test]
fn rows_stand_a_line_apart_and_errors_on_top() {
    let run = frame2();
    let te = crc_s();
    let a = axis(run.clock(), te - 0.05, 0.1, 470.0);
    let l = lane(run, &a, 384.0, (RowRule::Line, None));
    assert!(!l.rows.is_empty() && !l.groups.is_empty(), "rows {} groups {}", l.rows.len(), l.groups.len());
    let errors: Vec<f64> = l.rows.iter().filter(|r| r.error).map(|r| r.line).collect();
    assert_eq!(
        errors.len(),
        1,
        "the CRC error's row: {:?}",
        l.rows.iter().map(|r| (r.line, r.error)).collect::<Vec<_>>()
    );
    for r in l.rows.iter().filter(|r| !r.error && r.shown) {
        assert!(errors.iter().all(|e| (r.line - e).abs() >= ROW_PX), "row at {} under an error", r.line);
    }
    // starts of neighbouring normal marks a line apart: what merges is the row rule's
    let mut starts: Vec<f64> = l.rows.iter().filter(|r| !r.error).map(|r| r.at).collect();
    starts.extend(l.groups.iter().filter(|g| !g.error).map(|g| g.at0));
    starts.sort_by(f64::total_cmp);
    for g in l.groups.iter().filter(|g| !g.error) {
        assert!(g.count >= 2, "{g:?}");
        assert!(g.along1 - g.along0 >= ROW_PX - 2.0, "a band holds its line: {g:?}");
        assert!(l.text(g.count_text).starts_with('\u{d7}'), "{}", l.text(g.count_text));
    }
    let err = l.rows.iter().find(|r| r.error).expect("the error row");
    assert!(l.text(err.text).contains("CRC error"), "{}", l.text(err.text));
}

/// A character of the lane's tick font across, in points.
const TICK_CHAR_PX: f64 = 6.0;

/// The longest usual Δ to the item before, rounded and signed, fits the room the row keeps for it (TL-201).
#[test]
fn a_delta_fits_its_column() {
    for (delta_us, text) in [(434_666, "~+435 ms"), (1_054_321, "~+1.05 s"), (10_543, "~+10.5 ms")] {
        let run = eventfull_samples::can::run(&[frame(0, 0x0C4, &[0x10], Fault::None), frame(delta_us, 0x0C4, &[0x10], Fault::None)]);
        let run = run.expect("a run");
        let a = axis(run.clock(), delta_us as f64 * 1e-6 - 0.001, 0.002, 400.0);
        let l = lane(&run, &a, 300.0, (RowRule::Line, None));
        let r = l.rows.iter().find(|r| r.ordinal == 1).expect("the second row");
        assert_eq!(l.text(r.delta), text);
        assert!(text.chars().count() as f64 * TICK_CHAR_PX <= packets::DELTA_PX, "{text} is too wide");
    }
}

/// A row's parts drop as its column narrows: raw bytes below 520 points, fields below 240, Δ below 200, the length
/// below 160; the id and message name stay.
#[test]
fn parts_drop_by_width() {
    let run = eventfull_samples::can::run(&[
        frame(0, 0x123, &[0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02], Fault::None),
        frame(1000, 0x0C4, &[0x10, 0x27, 0x05, 0x00], Fault::None),
    ])
    .expect("a run");
    let a = axis(run.clock(), -0.0002, 0.0014, 400.0);
    let first = |across: f64| {
        let l = lane(&run, &a, across, (RowRule::Line, None));
        let r = l.rows.iter().find(|r| r.ordinal == 0).expect("the first row").clone();
        (
            l.text(r.delta).to_owned(),
            l.text(r.id).to_owned(),
            l.text(r.len).to_owned(),
            l.text(r.text).to_owned(),
            l.text(r.raw).to_owned(),
        )
    };
    let (delta, id, len, text, raw) = first(640.0);
    assert_eq!(
        (delta.as_str(), id.as_str(), len.as_str(), raw.as_str()),
        ("\u{2014}", "0x123", "[8]", "A3 6F 14 DE 7F 04 00 02")
    );
    assert!(text.starts_with("BMS_Status  soc=81.5 %  v=52.31 V"), "{text}");
    let (_, _, _, text, raw) = first(300.0);
    assert!(raw.is_empty() && text.starts_with("BMS_Status"), "{text} | {raw}");
    // the next frame is lines away: its fields wrap below its name
    let (delta, _, len, text, _) = first(230.0);
    assert_eq!((delta.is_empty(), len.as_str()), (false, "[8]"));
    assert!(text.starts_with("BMS_Status"), "{text}");
    let (delta, _, len, _, _) = first(180.0);
    assert_eq!((delta.is_empty(), len.as_str()), (true, "[8]"));
    let (_, id, len, _, _) = first(150.0);
    assert_eq!((id.as_str(), len.is_empty()), ("0x123", true));
    let l = lane(&run, &a, 640.0, (RowRule::Line, None));
    let second = l.rows.iter().find(|r| r.ordinal == 1).expect("the second row");
    assert_eq!(l.text(second.delta), "+1 ms");
}

/// With time down a row's decoded line wraps over the lines free before the next item, its fields shown, and is cut
/// only on its last line; a row the next item follows a line on keeps one line, its fields dropped where narrow
/// (TL-149).
#[test]
fn a_row_wraps_its_line_until_the_next_item() {
    let data = [0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02];
    let run = eventfull_samples::can::run(&[
        frame(0, 0x123, &data, Fault::None),
        frame(150, 0x123, &data, Fault::None),
        frame(700, 0x123, &data, Fault::None),
    ])
    .expect("a run");
    let a = axis(run.clock(), -0.0002, 0.0014, 400.0);
    let l = lane(&run, &a, 230.0, (RowRule::Line, None));
    let row = |o: u64| l.rows.iter().find(|r| r.ordinal == o).expect("a row");
    let lines = |r: &eventfull_view::packets::Row| {
        std::iter::once(l.text(r.text).to_owned())
            .chain(l.text_list(r.more).map(str::to_owned))
            .collect::<Vec<_>>()
    };
    // a line below it is free, the next row's is not
    let crowded = row(0);
    let two = lines(crowded);
    let [name, fields] = two.as_slice() else {
        panic!("two lines: {two:?}")
    };
    assert_eq!(name, "BMS_Status");
    assert!(fields.starts_with("soc=81.5") && fields.ends_with('\u{2026}'), "{fields}");
    // the last row has the lane's rest: every field shown, none cut
    let last = row(2);
    let all = lines(last);
    assert!(all.len() > 2 && all.iter().all(|t| !t.ends_with('\u{2026}')), "{all:?}");
    assert!(all.iter().any(|t| t.contains("soc=81.5 %")), "{all:?}");
    assert!(last.last_line() > last.line, "{last:?}");
    // its wrapped lines stay before the next row's, and point at it
    assert!(crowded.last_line() + ROW_PX <= row(1).line + 1e-6, "{:?} {:?}", crowded.last_line(), row(1).line);
    assert_eq!(l.at(last.last_line()), Some(2..3));
}

/// Two frames on one tick form a group "on one tick", never spread apart; a 64-byte payload keeps one line with 8
/// bytes and the rest counted, and its card wraps it 16 bytes a line.
#[test]
fn equal_ticks_group_and_long_payloads_are_cut() {
    let long: Vec<u8> = (0..64).collect();
    let run = eventfull_samples::can::run(&[
        frame(0, 0x301, &[1, 2], Fault::None),
        frame(400, 0x0C4, &[1, 2], Fault::None),
        frame(400, 0x2A0, &[1, 2], Fault::None),
        frame(900, 0x7DF, &long, Fault::None),
    ])
    .expect("a run");
    let a = axis(run.clock(), -0.0002, 0.0014, 400.0);
    let l = lane(&run, &a, 640.0, (RowRule::Line, Some(3)));
    let g = l.groups.iter().find(|g| g.ordinals == (1..3)).expect("the pair on one tick");
    assert_eq!(g.count, 2);
    assert!(l.text(g.ids).starts_with("on one tick"), "{}", l.text(g.ids));
    let r = l.rows.iter().find(|r| r.ordinal == 3).expect("the long frame's row");
    assert_eq!(l.text(r.raw), format!("00 01 02 03 04 05 06 07 {ELLIPSIS} +56 B"));
    assert_eq!(r.direction, Some(Direction::Tx));
    let card = l.card().expect("its card");
    assert_eq!(card.hex.len(), 4, "16 bytes a line");
    assert!(card.cells.is_empty(), "no bit diagram past 16 bytes");
}

/// A selected row grows a card under it: its header, a line per field with unit, bits and raw value, and the bit
/// diagram of its 8 data bytes, each bit coloured by its field; at the lane's foot the card goes over the row.
#[test]
fn a_selected_row_grows_its_card() {
    let data = [0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02];
    let run = eventfull_samples::can::run(&[frame(0, 0x123, &data, Fault::None), frame(1000, 0x123, &data, Fault::None)]).expect("a run");
    let a = axis(run.clock(), -0.0002, 0.0014, 600.0);
    let l = lane(&run, &a, 640.0, (RowRule::Line, Some(0)));
    let row = l.rows.iter().find(|r| r.ordinal == 0).expect("the row");
    assert!(row.selected);
    let card = l.card().expect("a card");
    assert!(card.along.0 > row.line, "under its row: {:?} {}", card.along, row.line);
    assert!(
        l.text(card.header.text).starts_with("0x123 BMS_Status \u{b7} 8 B \u{b7} rx \u{b7} "),
        "{}",
        l.text(card.header.text)
    );
    let fields: Vec<(String, String, String, String)> = card
        .fields
        .iter()
        .map(|f| (l.text(f.name).into(), l.text(f.value).into(), l.text(f.bits).into(), l.text(f.raw).into()))
        .collect();
    assert_eq!(fields.len(), 5);
    let soc = ("soc".to_owned(), "81.5".to_owned(), "0\u{2013}7".to_owned(), "0xA3 \u{d7} 0.5".to_owned());
    assert_eq!(fields.first(), Some(&soc));
    assert_eq!(fields.get(3).map(|f| f.3.as_str()), Some("0x47 \u{2212} 40"));
    assert_eq!(card.cells.len(), 64);
    assert_eq!(card.cells.iter().filter(|c| c.colour.is_none()).count(), 12, "bits 44 to 55 belong to no field");
    let bit = |k: usize| card.cells.get(k).expect("a cell").one;
    assert!(bit(0) && bit(1) && !bit(2), "0xA3: bits 0 and 1 set, bit 2 clear");
    // the second frame at the lane's foot: its card goes over it
    let a = axis(run.clock(), 0.0, 0.00101, 600.0);
    let l = lane(&run, &a, 640.0, (RowRule::Line, Some(1)));
    let row = l.rows.iter().find(|r| r.ordinal == 1).expect("the row");
    let card = l.card().expect("a card");
    assert!(card.along.1 < row.line, "over its row: {:?} {}", card.along, row.line);
}

/// Panning keeps what merges: a group whole in two windows has the same items, count and texts in both.
#[test]
fn panning_keeps_groups() {
    let run = frame2();
    let te = crc_s();
    let a = axis(run.clock(), te - 0.06, 0.1, 470.0);
    let b = axis(run.clock(), te - 0.04, 0.1, 470.0);
    let (la, lb) = (lane(run, &a, 384.0, (RowRule::Line, None)), lane(run, &b, 384.0, (RowRule::Line, None)));
    let whole = |l: &PacketLane, g: &packets::Group| g.at0 > 0.0 && g.at1 < 470.0 && !g.error && l.text(g.count_text).len() > 1;
    let mut checked = 0;
    for g in la.groups.iter().filter(|g| whole(&la, g)) {
        if let Some(h) = lb.groups.iter().find(|h| h.ordinals == g.ordinals) {
            assert_eq!((g.count, la.text(g.count_text), la.text(g.ids)), (h.count, lb.text(h.count_text), lb.text(h.ids)));
            checked += 1;
        }
    }
    assert!(checked > 0, "groups in both windows");
}

/// A group of rows spans pauses shorter than a row: its density bars leave one empty at every zoom, and beat nowhere
/// else (TL-30).
#[test]
fn a_pause_inside_a_group_stays_empty() {
    // an instant every 100 µs for 60 ms, but in [20, 22) ms
    let items: Vec<_> = (0..600).filter(|i| !(200..220).contains(i)).map(|i| (i * 100_000, i * 100_000, 0)).collect();
    let r = run_of(Magnitude::pow10(9), &items);
    for step in 0..64 {
        // a pause of 14 points, short of the row that parts groups, to one two widest bars fit in
        let px_per_ms = 6.6 * (-f64::from(step) / 90.0).exp2();
        let len = 600.0;
        let l = lane(&r, &axis(r.clock(), 0.0, len / px_per_ms / 1000.0, len), 500.0, (RowRule::default(), None));
        let g = l.groups.first().expect("a group");
        assert!(
            g.at1 > 45.0 * px_per_ms,
            "one group over the pause: {:?} {:?}",
            (g.at0, g.at1, g.count),
            l.groups.len()
        );
        let bars: Vec<(f64, f64)> = l.bars(g).iter().enumerate().map(|(i, b)| (g.bars_from + i as f64 * g.bar_px, *b)).collect();
        let empty = |from: f64, to: f64| {
            let inside = bars.iter().filter(move |(at, _)| *at >= from * px_per_ms && at + g.bar_px <= to * px_per_ms);
            inside.map(|(_, b)| *b == 0.0).collect::<Vec<_>>()
        };
        let pause = empty(19.9, 22.0);
        assert!(!pause.is_empty() && pause.iter().all(|e| *e), "{px_per_ms} points a ms: {pause:?}");
        assert!(!empty(0.0, 19.0).contains(&true) && !empty(23.0, 45.0).contains(&true), "steady round it");
    }
}

/// The bars of a group with a pause in it hold every item of it: what would lie in the pause stands beside it (TL-30).
#[test]
fn bars_beside_a_pause_keep_the_sum() {
    // an instant every 10 µs for 20 ms, but in [9, 11) ms
    let items: Vec<_> = (0..2000).filter(|i| !(900..1100).contains(i)).map(|i| (i * 10_000, i * 10_000, 0)).collect();
    let r = run_of(Magnitude::pow10(9), &items);
    let full = (CountScale::default().full_count() as f64).log10();
    for step in 0..64 {
        let px_per_ms = 6.6 * (-f64::from(step) / 90.0).exp2();
        let len = 600.0;
        let l = lane(&r, &axis(r.clock(), -0.01, len / px_per_ms / 1000.0, len), 500.0, (RowRule::default(), None));
        let [g] = l.groups.as_slice() else {
            panic!("one group, not {}", l.groups.len())
        };
        let items = |h: f64| 10f64.powf((h - LEVEL_MIN) / (1.0 - LEVEL_MIN) * full) * g.bar_px / BIN_PX;
        let sum: f64 = l.bars(g).iter().filter(|h| **h > 0.0).map(|h| items(*h)).sum();
        // a bar at either end holds part of an item and is drawn as one
        assert!((sum - 1800.0).abs() <= 4.0, "{px_per_ms} points a ms: {sum} items");
    }
}

/// Under the glyph rule rows stay apart down to 3 points; a row the next crowds within a line shows no texts.
#[test]
fn the_glyph_rule_keeps_rows_apart() {
    let run = eventfull_samples::can::run(&[
        frame(0, 0x123, &[1], Fault::None),
        frame(20, 0x0C4, &[1], Fault::None),
        frame(1000, 0x2A0, &[1], Fault::None),
    ])
    .expect("a run");
    // 2 µs a point: the first two 10 points apart
    let a = axis(run.clock(), -0.0002, 0.0014, 700.0);
    let line = lane(&run, &a, 384.0, (RowRule::Line, None));
    assert_eq!((line.rows.len(), line.groups.len()), (1, 1), "the first two merge under the line rule");
    let glyph = lane(&run, &a, 384.0, (RowRule::Glyph, None));
    let shown: Vec<(u64, bool)> = glyph.rows.iter().map(|r| (r.ordinal, r.shown)).collect();
    assert_eq!(shown, [(0, false), (1, true), (2, true)]);
}

/// Laid out again into the same lane, warm, a packet lane allocates nothing: rows, groups and the card.
#[test]
fn a_warm_packet_lane_allocates_nothing() {
    let run = frame2();
    let te = crc_s();
    let mut l = PacketLane::default();
    let (reads, d) = (run.reads().expect("reads"), decoder());
    let sel = reads.lower_bound((te * 1e9) as i64).expect("an ordinal");
    for (start, span) in [(te - 0.05, 0.1), (te - 0.0006, 0.0014), (0.0, 120.0)] {
        let a = axis(run.clock(), start, span, 470.0);
        lay_out((run, &reads, &d), &a, 640.0, (RowRule::Line, Some(sel)), &mut l);
        let before = crate::alloc::count();
        lay_out((run, &reads, &d), &a, 640.0, (RowRule::Line, Some(sel)), &mut l);
        let n = crate::alloc::count() - before;
        assert_eq!(n, 0, "{span} s: {n} allocations");
    }
}

/// The card's raw values and the field line come from the signals, written without a decoder allocating: checked
/// here against the samples' own reading of the same bytes.
#[test]
fn the_samples_read_signals_little_endian() {
    let data = [0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02];
    let m = message(0x123).expect("BMS_Status");
    let mut s = String::new();
    for sig in m.signals {
        sig.write_value(&data, &mut s).expect("a String");
        s.push(' ');
    }
    write!(s, "{:?}", m.signals.get(2).and_then(|i| i.raw(&data))).expect("a String");
    assert_eq!(s, "81.5 52.31 -3.4 31 2 Some(4062)");
}
