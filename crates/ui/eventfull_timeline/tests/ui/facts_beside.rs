//! A head's facts beside a host's widgets (TL-215, TL-312): they keep their wrapping, on the line after the widgets where
//! the room beside them is too small.

use std::cell::Cell;

use egui::{Painter, Rect, Shape, Ui, pos2, vec2};
use eventfull_timeline::head::{self, ExtrasAt, HeadGrid, HeadIcon, HeadState, LaneHead, PaintedHead};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::Orientation;
use eventfull_view::heatmap::ColourMap;

use crate::cpu_harness;

/// The header column of a narrow window.
const NARROW_PX: f32 = 128.0;
/// A header column with room for a heat map's colours.
const LEGEND_WIDE_PX: f32 = 200.0;
/// A head with room for the widgets and every row of the facts.
const HIGH_PX: f32 = 160.0;
/// How wide a mute and a solo button are together, and a spectrogram's channel switch.
const MUTE_SOLO_PX: f32 = 23.0;
const SWITCH_PX: f32 = 30.0;
/// From one line of a head to the next.
const LINE_STEP_PX: f32 = 19.0;
const SOUND: &str = "8 kHz · 16-bit · 1 channel";
const BOTH: [Orientation; 2] = [Orientation::Horizontal, Orientation::Vertical];

/// Runs `check` in a frame that has the timeline's fonts.
fn in_a_frame(check: impl Fn(&Ui, &Theme)) {
    let ran = Cell::new(false);
    let mut h = cpu_harness().with_size(vec2(300.0, 300.0)).build_ui(|ui| {
        if eventfull_timeline::theme::install_fonts(ui.ctx()) {
            check(ui, &Theme::of(Mode::Light));
            ran.set(true);
        }
    });
    h.run_steps(4);
    drop(h);
    assert!(ran.get(), "a frame with the fonts");
}

/// The rows and the place of the text painted last that holds `part`.
fn text_with(painter: &Painter, part: &str) -> Option<(Vec<String>, Rect)> {
    let mut found = None;
    painter.for_each_shape(|clipped| {
        if let Shape::Text(text) = &clipped.shape
            && text.galley.text().contains(part)
        {
            let rows = text.galley.rows.iter().map(|row| row.text().replace('\u{a0}', " ")).collect();
            found = Some((rows, text.visual_bounding_rect()));
        }
    });
    found
}

/// A head of a size, with a host's widgets at the end of the line under its name.
#[derive(Clone, Copy)]
struct Case {
    size: (f32, f32),
    o: Orientation,
    widgets: f32,
}

impl Case {
    fn narrow(o: Orientation, widgets: f32) -> Self {
        Self { size: (NARROW_PX, HIGH_PX), o, widgets }
    }

    fn rect(self) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(self.size.0, self.size.1))
    }

    fn line(self, k: u8) -> Rect {
        HeadGrid::new(self.rect(), self.o, 0, false).line(k).expect("a line under the name")
    }

    /// The widgets' room.
    fn row(self) -> Rect {
        let line = self.line(0);
        line.with_min_x(line.right() - self.widgets)
    }

    /// `head` painted without the widgets and beside them.
    fn paint(self, ui: &Ui, theme: &Theme, head: &LaneHead<'_>) -> [(PaintedHead, Vec<String>); 2] {
        [None, Some(ExtrasAt::Under(self.row().left()))].map(|extras| {
            let head = LaneHead { extras, ..*head };
            let painted = head::paint(ui.painter(), theme, &head, (self.rect(), self.o));
            let last = head.facts.split(' ').next_back().expect("a last word");
            let rows = text_with(ui.painter(), last).map(|(rows, _)| rows).unwrap_or_default();
            (painted, rows)
        })
    }
}

/// A sound's lane in `state` that says `facts`.
fn sound<'a>(facts: &'a str, state: Option<HeadState>) -> LaneHead<'a> {
    LaneHead { facts, state, ..LaneHead::new(HeadIcon::Series, "Sound") }
}

/// At the width of a narrow window's header the facts wrap beside a host's widgets as they do without them, on the line
/// after: no word breaks and nothing lies over the widgets. The state's words stay before them.
#[test]
fn the_facts_of_a_narrow_head_wrap_as_without_a_hosts_widgets() {
    in_a_frame(|ui, theme| {
        for (widgets, facts) in [(MUTE_SOLO_PX, SOUND), (SWITCH_PX, "FFT 4096 · Hann · channel 1 of 2")] {
            for state in [None, Some(HeadState::Stale), Some(HeadState::Waiting)] {
                let case = Case::narrow(Orientation::Horizontal, widgets);
                let [(bare, rows), (beside, rows_beside)] = case.paint(ui, theme, &sound(facts, state));
                let at = format!("{facts} {state:?}");
                assert_eq!(rows_beside, rows, "{at}: the same rows");
                let words: Vec<&str> = facts.split_whitespace().collect();
                let whole = |row: &String| {
                    row.split_whitespace()
                        .all(|w| words.contains(&w) || w == "stale" || w == "waiting" || w.ends_with('-') || w == "bit")
                };
                assert!(rows_beside.iter().all(whole), "{at}: whole words in {rows_beside:?}");
                let (from, to) = (bare.facts.expect("the facts"), beside.facts.expect("the facts"));
                assert_eq!(to, from.translate(vec2(0.0, LINE_STEP_PX)), "{at}: a line lower");
                assert!(!to.intersects(case.row()), "{at}: {to:?} clear of the widgets {:?}", case.row());
                assert!(beside.cuts.is_empty(), "{at}: nothing cut");
                let first = rows_beside.first().expect("a row");
                let words = state.and_then(HeadState::words).unwrap_or_default();
                assert!(first.starts_with(&words), "{at}: the state first: {first}");
            }
        }
    });
}

/// A head with one line under its name has no other for the facts: they stay beside the widgets, cut.
#[test]
fn the_facts_stay_beside_the_widgets_on_the_only_line() {
    in_a_frame(|ui, theme| {
        for o in BOTH {
            let case = Case { size: (NARROW_PX, 40.0), ..Case::narrow(o, MUTE_SOLO_PX) };
            let [_, (beside, _)] = case.paint(ui, theme, &sound(SOUND, None));
            let facts = beside.facts.expect("the facts");
            assert!(facts.top() < case.line(0).bottom(), "{o:?}: {facts:?} on the first line");
            assert!(facts.right() <= case.row().left(), "{o:?}: {facts:?} before the widgets {:?}", case.row());
            let [cut] = &beside.cuts[..] else {
                panic!("{o:?}: one text cut: {:?}", beside.cuts)
            };
            assert_eq!((cut.rect, cut.full.as_str()), (facts, SOUND), "{o:?}: whole on hover");
        }
    });
}

/// Facts with room beside the widgets are where they are without them, to the pixel.
#[test]
fn facts_with_room_beside_the_widgets_do_not_move() {
    in_a_frame(|ui, theme| {
        for o in BOTH {
            let case = Case { size: (232.0, HIGH_PX), ..Case::narrow(o, MUTE_SOLO_PX) };
            let [(bare, _), (beside, _)] = case.paint(ui, theme, &sound("8 kHz", None));
            assert_eq!(beside, bare, "{o:?}");
        }
    });
}

/// Two rows that are whole beside the widgets stay there where the one line left would cut them.
#[test]
fn the_facts_do_not_move_where_that_would_cut_them() {
    in_a_frame(|ui, theme| {
        let case = Case {
            size: (LEGEND_WIDE_PX, 58.0),
            ..Case::narrow(Orientation::Horizontal, 16.0)
        };
        let [_, (beside, rows)] = case.paint(ui, theme, &sound(SOUND, None));
        let facts = beside.facts.expect("the facts");
        assert!(beside.cuts.is_empty() && rows.len() == 2, "whole in two rows: {rows:?}");
        assert!(facts.top() < case.line(1).top(), "{facts:?} from the widgets' line on");
        assert!(facts.right() <= case.row().left(), "{facts:?} before the widgets {:?}", case.row());
    });
}

/// A word longer than the whole line still breaks, as without the widgets.
#[test]
fn a_word_longer_than_the_line_still_breaks() {
    in_a_frame(|ui, theme| {
        let case = Case::narrow(Orientation::Horizontal, MUTE_SOLO_PX);
        let [(_, rows), (beside, rows_beside)] = case.paint(ui, theme, &sound("abcdefghijklmnopqrstuvwxyz", None));
        assert!(rows.len() > 1, "longer than the line: {rows:?}");
        assert_eq!(rows_beside, rows);
        assert!(case.rect().contains_rect(beside.facts.expect("the facts")), "inside the head");
    });
}

/// A heat map's colours stand under the facts, also where these left a line to the widgets.
#[test]
fn the_colours_stay_under_facts_that_moved() {
    in_a_frame(|ui, theme| {
        for high in [90.0, 110.0, HIGH_PX, 220.0] {
            let case = Case {
                size: (LEGEND_WIDE_PX, high),
                ..Case::narrow(Orientation::Horizontal, 60.0)
            };
            let head = LaneHead {
                legend: Some(("-90", "0", ColourMap::default())),
                ..sound(SOUND, None)
            };
            let [_, (beside, _)] = case.paint(ui, theme, &head);
            let facts = beside.facts.expect("the facts");
            let (_, legend) = text_with(ui.painter(), "-90").expect("the colours' lowest level");
            assert!(facts.top() >= case.line(1).top(), "{high}: {facts:?} after the widgets' line");
            assert!(legend.top() >= facts.bottom(), "{high}: {legend:?} under {facts:?}");
            assert!(case.rect().contains_rect(legend), "{high}: {legend:?} inside the head");
        }
    });
}
