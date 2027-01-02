//! The painter of a card at a glance (TL-55): its lines in one order, its numbers aligned on their decimal mark, its
//! width bounded, a value never cut, the same places in both themes.

use egui::{Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::RunId;
use eventfull_store::{Hole, HoleWhy, ItemTimes};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_timeline::card::{self, ItemsCard, QUICK_WIDTH_PX_MAX};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::card::{CardClock, Foot, GroupCard, Judged, KeyValue, KindRow, LastOfKind, Mark, PairCard, QuickCard, Row, Tone};
use eventfull_view::colour::LaneColour;
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::holes::HoleMark;
use eventfull_view::no_data::NoDataCard;

use crate::cpu_harness;

const MODES: [Mode; 2] = [Mode::Light, Mode::Dark];
/// Ticks of the samples' clock in a millisecond.
const MS: i64 = 1_000_000;

/// A harness that draws `add` in `mode` within a card's frame, and the frame's rectangle.
fn drawn(mode: Mode, add: impl Fn(&mut egui::Ui, &Theme, CardClock<'_>) + 'static) -> (Harness<'static, Rect>, Rect) {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let mut h = cpu_harness().with_size(vec2(600.0, 300.0)).build_ui_state(
        move |ui, frame: &mut Rect| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let theme = Theme::of(mode);
            let on = CardClock { clock: &clock, point: Some(FloatSecs::of(1e-3)) };
            *frame = card::frame(&theme).show(ui, |ui| add(ui, &theme, on)).response.rect;
        },
        Rect::NOTHING,
    );
    h.run_steps(4);
    let frame = *h.state();
    (h, frame)
}

/// The rectangle of the one label that reads `text`.
fn at(h: &Harness<'_, Rect>, text: &str) -> Rect {
    h.get_by_label(text).rect()
}

fn row(name: &'static str, value: &'static str, unit: &'static str) -> Row<'static> {
    Row { heading: None, name, value, unit, mark: Mark::None }
}

/// A card with every line.
fn full() -> QuickCard<'static> {
    QuickCard {
        mark: Mark::Category(1),
        title: "0x123",
        key: Some(KeyValue { value: "8", unit: "B", tone: Tone::Plain }),
        time: TickSpan::new(Tick(10 * MS), Tick(12 * MS)),
        cursor: Some(eventfull_time::Moment::at(Tick(9 * MS))),
        last: Some(LastOfKind { kind: "0x123", at: Tick(5 * MS) }),
        text: None,
        fields: [
            Some(row("speed", "412.50", "rpm")),
            Some(row("torque", "3.2", "N·m")),
            Some(row("state", "running", "")),
        ],
        foot: Some(Foot { key: Some("P"), shows: "also flags" }),
    }
}

/// TL-55: the lines come in the one order in both themes, the key value and the duration at the card's right edge.
#[test]
fn a_card_has_its_lines_in_one_order_and_its_key_value_at_the_right() {
    for mode in MODES {
        let (h, frame) = drawn(mode, |ui, theme, on| card::quick(ui, theme, &full(), on));
        let lines = ["0x123", "2 ms", "+1 ms", "speed", "torque", "state", "also flags"].map(|t| at(&h, t).center().y);
        assert!(lines.is_sorted_by(|a, b| a < b), "{mode:?}: {lines:?}");
        assert_eq!(at(&h, "8 B").center().y.round(), at(&h, "0x123").center().y.round(), "on the title's line");
        let (key, lasts) = (at(&h, "8 B").right(), at(&h, "2 ms").right());
        assert!((key - lasts).abs() < 0.5, "both end at the edge: {key} {lasts}");
        assert!(key <= frame.right() && key > at(&h, "0x123").right(), "inside the frame, after the title");
        assert!(at(&h, "last 0x123").left() > at(&h, "+5 ms").left(), "a distance, then what it is from");
    }
}

/// Q264: numbers align on their decimal mark, their units in one column; a text starts where the values do.
#[test]
fn numbers_align_on_their_decimal_mark() {
    for mode in MODES {
        let (h, _) = drawn(mode, |ui, theme, on| card::quick(ui, theme, &full(), on));
        // in mono every character is as wide: three characters before the mark, and one
        let (long, short) = (at(&h, "412.50"), at(&h, "3.2"));
        let char_px = long.width() / 6.0;
        let (a, b) = (long.left() + 3.0 * char_px, short.left() + char_px);
        assert!((a - b).abs() < 1.0, "{mode:?}: the marks at {a} and {b}");
        assert!((at(&h, "rpm").left() - at(&h, "N·m").left()).abs() < 1.0, "the units in one column");
        assert!((at(&h, "running").left() - long.left()).abs() < 1.0, "a text at the values' left edge");
    }
}

/// TL-55: a long title, text or path leaves the card within its width: a text wraps to four lines, a path keeps both
/// its ends, and the key value stays whole.
#[test]
fn a_long_text_never_widens_the_card_or_cuts_a_value() {
    const PATH: &str = "/var/lib/recorder/2026-12-04/bench-3/axis-two/position.tape";
    const LONG: &str = "a title of far too many words to fit on one line of a card at a glance";
    let said = "held until the winding is cold again. ".repeat(20);
    for mode in MODES {
        let pathed = QuickCard {
            title: LONG,
            fields: [Some(row("file", PATH, "")), None, None],
            ..full()
        };
        let (h, frame) = drawn(mode, move |ui, theme, on| card::quick(ui, theme, &pathed, on));
        assert!(frame.width() <= QUICK_WIDTH_PX_MAX, "{mode:?}: {}", frame.width());
        assert!(h.query_by_label("8 B").is_some(), "the key value whole");
        let label = h.get_by_label_contains("/var").accesskit_node().value().expect("its text");
        assert!(label.contains('\u{2026}') && label.ends_with("position.tape"), "its ends kept: {label}");
        let said = said.clone();
        let (h, frame) = drawn(mode, move |ui, theme, on| {
            card::quick(ui, theme, &QuickCard { text: Some(&said), ..full() }, on);
        });
        assert!(frame.width() <= QUICK_WIDTH_PX_MAX, "{mode:?}: {}", frame.width());
        let text = h.get_by_label_contains("held until").rect().height();
        let line = at(&h, "also flags").height();
        assert!(text > 3.0 * line && text < 5.5 * line, "wrapped to four lines: {text} of {line}");
        assert!(h.query_by_label("speed").is_none(), "in the fields' place");
    }
}

/// A kind's row, its bar `fill` thousandths of the longest.
fn kind(name: &str, tone: Tone, count: &str, fill: u16) -> KindRow {
    KindRow {
        name: name.to_owned(),
        mark: Mark::Category(1),
        tone,
        count: count.to_owned(),
        fill_permille: fill,
    }
}

/// Q265: a group's card has its count, its span, a row for each kind with the counts ending on one edge, then the item
/// nearest the pointer.
#[test]
fn a_group_s_card_counts_its_kinds_then_names_the_nearest_item() {
    let group = GroupCard {
        title: "38 items".to_owned(),
        key: "2 kinds".to_owned(),
        time: TickSpan::new(Tick(10 * MS), Tick(19 * MS)),
        kinds: vec![kind("0x0A0", Tone::Plain, "24", 1000), kind("0x123, error", Tone::Error, "2", 83)],
        ..GroupCard::default()
    };
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let mut tooltip = Tooltip::default();
    tooltip.item(7);
    tooltip.title(format_args!("0x0A0 near"), Mark::Category(1));
    let near = ItemTimes { ordinal: 7, start: 12 * MS, end: 12 * MS, flags: 0 };
    for mode in MODES {
        let (group, clock, tooltip) = (group.clone(), clock.clone(), tooltip.clone());
        let (h, frame) = drawn(mode, move |ui, theme, on| {
            let card = ItemsCard {
                clock: &clock,
                cursor: None,
                point: on.point,
                count: 38,
                group: Some(&group),
                near: 7,
                items: &[near],
                shown: &[],
                tooltip: &tooltip,
                checked: Checked::Read,
                unread: 0,
            };
            card::items(ui, theme, &card);
        });
        let lines = ["38 items", "9 ms", "0x0A0", "0x123, error", "nearest"].map(|t| at(&h, t).center().y);
        assert!(lines.is_sorted_by(|a, b| a < b), "{mode:?}: {lines:?}");
        assert!((at(&h, "24").right() - at(&h, "2").right()).abs() < 1.0, "the counts end on one edge");
        assert!(at(&h, "2 kinds").right() <= frame.right(), "the key value inside the frame");
        assert!(h.query_by_label("0x0A0 near").is_some(), "the nearest item's title");
        assert!(frame.width() <= QUICK_WIDTH_PX_MAX, "{mode:?}: {}", frame.width());
    }
}

/// T25: a value held against the expected one has its outcome at the right of the title, then the time, then both behind
/// their lanes' swatches and what lies between, every number on one decimal mark.
#[test]
fn a_card_holds_a_value_against_the_expected_one() {
    let pair = PairCard::judged(&Judged {
        title: "v.out",
        at: Tick(12 * MS),
        measured: (4.71, LaneColour::palette(0)),
        expected: (5.0, LaneColour::palette(1)),
        limit: Some(0.2),
        unit: "V".into(),
        digits: 3,
    });
    for mode in MODES {
        let pair = pair.clone();
        let (h, frame) = drawn(mode, move |ui, theme, on| card::pair(ui, theme, &pair, on));
        let lines = ["v.out", "measured", "expected", "difference", "limit"].map(|t| at(&h, t).center().y);
        assert!(lines.is_sorted_by(|a, b| a < b), "{mode:?}: {lines:?}");
        let key = at(&h, "outside");
        assert_eq!(key.center().y.round(), at(&h, "v.out").center().y.round(), "the outcome on the title's line");
        assert!(
            key.left() > at(&h, "v.out").right() && key.right() <= frame.right(),
            "{mode:?}: at the right, inside"
        );
        assert!(at(&h, "measured").left() > at(&h, "difference").left() + 4.0, "after its lane's swatch");
        // two decimals each, in mono: the marks align where the right ends do
        let ends = ["4.71", "5.00", "\u{2212}0.29", "\u{b1}0.20"].map(|t| at(&h, t).right());
        assert!(ends.iter().all(|x| (x - ends[0]).abs() < 1.0), "{mode:?}: {ends:?}");
    }
}

/// TL-325: a stretch without data has the same order: its state, the stretch and how long, why.
#[test]
fn a_card_without_data_says_its_state_the_stretch_and_why() {
    let run = RunId { record: [1; 16], nonce: 0 };
    let span = TickSpan::new(Tick(3_100 * MS), Tick(3_700 * MS)).expect("ordered");
    let hole = Hole { layer: run, run, span, why: HoleWhy::Pruned };
    let mark = HoleMark { along: (0.0, 1.0), span, hole, joined: 2, has_overview: false };
    for mode in MODES {
        let (h, frame) = drawn(mode, move |ui, theme, on| {
            card::no_data(ui, theme, &NoDataCard::hole(&mark, false), (on, theme.colors.ink));
        });
        let lines = ["Pruned", "600 ms", "Its items were removed; their summaries remain.", "holes"].map(|t| at(&h, t).center().y);
        assert!(lines.is_sorted_by(|a, b| a < b), "{mode:?}: {lines:?}");
        assert!(at(&h, "Pruned").left() > frame.left() + 9.0 + 8.0, "after its light");
        assert!(h.query_by_label("3, drawn as one").is_some());
    }
}
