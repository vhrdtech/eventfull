//! Lane heads on one grid (TL-312): whatever a lane shows, its icon, name, buttons and light stand where every other
//! lane's do, and nothing a lane has or lacks moves them.

use egui::{Color32, Pos2, Rect, pos2, vec2};
use eventfull_samples::store::SampleStore;
use eventfull_timeline::head::{self, Buttons, ExtrasAt, HeadBadge, HeadChip, HeadGrid, HeadIcon, HeadState, LaneHead, PaintedHead, Rail};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::TimelineOptions;
use eventfull_view::Orientation;
use eventfull_view::heatmap::ColourMap;
use eventfull_view::sources::{Badge, Tone};

use crate::cpu_harness;
use crate::widget::{harness_sized, settle, state_of};

/// The header column's widths heads are checked at: its default, a narrow window's and its least.
const WIDTHS_PX: [f32; 3] = [232.0, 170.0, 128.0];
/// A head's height, with room for lines under the name.
const HIGH_PX: f32 = 76.0;

/// How far a group moves its lanes' icons and names with time across.
const GROUP_INDENT_PX: f32 = 10.0;

/// Every state a light shows, and none.
const STATES: [Option<HeadState>; 11] = [
    None,
    Some(HeadState::Failed),
    Some(HeadState::Computing(Some(0.4))),
    Some(HeadState::Computing(None)),
    Some(HeadState::Missing),
    Some(HeadState::Waiting),
    Some(HeadState::Live),
    Some(HeadState::Stale),
    Some(HeadState::Unsaved),
    Some(HeadState::NoData),
    Some(HeadState::LateLeft),
];

/// Where a head's fixed parts went, from its corner.
type Places = (Rect, Pos2, Rect, Rect, Rect);

/// The places of `p`'s parts in the head at `rect`.
fn places(p: &PaintedHead, rect: Rect) -> Places {
    let by = -rect.min.to_vec2();
    let g = &p.grid;
    let name = pos2(p.name.left(), p.name.center().y) + by;
    (g.icon.translate(by), name, g.gear.translate(by), g.info.translate(by), g.light.translate(by))
}

/// Paints a head of each kind in each state, bare and with all a head can say, `width` wide with time along `o`; checks
/// that their parts are in the same places.
fn check(ui: &egui::Ui, theme: &Theme, (width, o): (f32, Orientation)) {
    let chips = [HeadChip {
        name: "current",
        value: "6.2",
        keeps_room: true,
        colour: Color32::RED,
        active: true,
        drawn: true,
    }; 2];
    let badge = Badge { tone: Tone::Referenced, forms: vec!["2 sources".into()] };
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, HIGH_PX));
    let mut first: Option<Places> = None;
    for icon in HeadIcon::KINDS {
        for state in STATES {
            for full in [false, true] {
                let bare = LaneHead {
                    state,
                    buttons: Buttons::Shown { info: false },
                    ..LaneHead::new(icon, "lane")
                };
                let head = if full {
                    LaneHead {
                        scaled: bare.scaled,
                        rail: Rail::Project(Color32::RED),
                        chips: &chips,
                        badge: Some(HeadBadge { badge: &badge, project: None }),
                        facts: "10 kS/s · 2 ch · i16",
                        legend: Some(("-90", "0", ColourMap::default())),
                        ..bare
                    }
                } else {
                    bare
                };
                let painted = head::paint(ui.painter(), theme, &head, (rect, o));
                let found = places(&painted, rect);
                assert_eq!(*first.get_or_insert(found), found, "{icon:?} {state:?} full {full} at {width} {o:?}");
                let next = painted.grid.buttons().map_or(painted.grid.light.left(), |(gear, _)| gear.left());
                assert!(
                    painted.name.right() <= next,
                    "the name ends before what follows it: {:?} {:?}, {icon:?} at {width}",
                    painted.name,
                    painted.grid
                );
                let light = painted.grid.light;
                assert!(painted.grid.info.right() <= light.left() && light.right() <= painted.grid.end + 0.01, "at {width}");
            }
        }
    }
}

#[test]
fn every_kind_in_every_state_has_its_parts_in_the_same_places() {
    let mut h = cpu_harness().with_size(vec2(300.0, 100.0)).build_ui(|ui| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        for mode in [Mode::Light, Mode::Dark] {
            for o in [Orientation::Horizontal, Orientation::Vertical] {
                for width in WIDTHS_PX {
                    check(ui, &Theme::of(mode), (width, o));
                }
            }
        }
    });
    h.run_steps(4);
}

/// On a head of one line, with time across and down, a badge of hidden layers shows its icon before the host's mark and
/// cuts the name; one of missing layers where the light does not say so. Where both leave the name no room the mark
/// stays and the badge goes (TL-204).
#[test]
fn a_head_of_one_line_keeps_the_icon_of_a_pressing_badge() {
    const LOW_PX: f32 = 22.0;
    const MARK_PX: f32 = 12.0;
    let mut h = cpu_harness().with_size(vec2(300.0, 100.0)).build_ui(|ui| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let theme = Theme::of(Mode::Light);
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            let paint = |width: f32, tone: Tone, state: Option<HeadState>| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, LOW_PX));
                let (gear, _) = HeadGrid::new(rect, o, 0, false).buttons().expect("room for buttons");
                let mark = gear.left() - 4.0 - MARK_PX;
                let badge = Badge { tone, forms: vec!["1 layer".into()] };
                let head = LaneHead {
                    state,
                    buttons: Buttons::Shown { info: false },
                    extras: Some(ExtrasAt::First(mark)),
                    badge: Some(HeadBadge { badge: &badge, project: None }),
                    ..LaneHead::new(HeadIcon::Events, "a name far too long for the head of its lane")
                };
                (head::paint(ui.painter(), &theme, &head, (rect, o)), mark)
            };
            let (p, mark) = paint(232.0, Tone::Hidden, None);
            let (badge, text) = p.badge.expect("the hidden layers' badge");
            assert_eq!(text, "", "{o:?}: its icon alone");
            assert!(p.name.width() > 0.0 && p.cut.is_some(), "{o:?}: the name is cut");
            assert!(p.name.right() <= badge.left() && badge.right() <= mark, "{o:?}: {:?}, {badge:?}, {mark}", p.name);
            assert!(p.grid.head.contains_rect(badge), "{o:?}: {badge:?} inside the head");
            for (tone, state, shows) in [
                (Tone::Missing, Some(HeadState::Failed), true),
                (Tone::Missing, Some(HeadState::Missing), false),
                (Tone::Referenced, None, false),
                (Tone::Runs, None, false),
            ] {
                assert_eq!(paint(232.0, tone, state).0.badge.is_some(), shows, "{o:?} {tone:?} {state:?}");
            }
            // the narrowest head with room for the mark and the name, not for the badge
            let narrow = (60_u16..232).map(f32::from).find(|w| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(*w, LOW_PX));
                let grid = HeadGrid::new(rect, o, 0, false);
                grid.buttons().is_some_and(|(gear, _)| grid.name_room(gear.left() - 4.0 - MARK_PX) >= 20.0)
            });
            let (p, _) = paint(narrow.expect("such a head"), Tone::Hidden, None);
            assert!(p.badge.is_none() && p.name.width() > 0.0, "{o:?}: the badge goes, {:?} stays", p.name);
        }
    });
    h.run_steps(4);
}

/// In the timeline the lanes of a store agree too: events, states, spans, series, a heat map, a camera's, and tracks on
/// clocks of their own. A group indents its lanes' names alone.
#[test]
fn the_lanes_of_a_store_have_their_parts_in_the_same_places() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut state = state_of(SampleStore::with_every_kind(17).expect("sample store"));
        state.layout.arrangement.orientation = o;
        let mut h = harness_sized(state, TimelineOptions::default(), [4000.0, 1600.0]);
        settle(&mut h, 20);
        let t = h.state().timeline.as_ref().expect("timeline");
        let mut first = None;
        let mut lanes = 0;
        for f in t.tracks().facts() {
            let (Some(head), Some(name), Some(gear), Some(info)) =
                (t.head_rect(f.id), t.name_rect(f.id), t.gear(f.id), t.info_button(f.id))
            else {
                continue;
            };
            lanes += 1;
            let grouped = f.label.contains('.');
            let indent = if grouped && o == Orientation::Horizontal {
                GROUP_INDENT_PX
            } else {
                0.0
            };
            let left = name.left() - head.left() - indent;
            let line = name.center().y - head.top();
            let (gear, info) = (gear.min - head.right_top(), info.min - head.right_top());
            let found = (left, line, gear, info);
            assert_eq!(*first.get_or_insert(found), found, "{} {o:?}", f.label);
        }
        assert!(lanes >= 8, "every kind on screen: {lanes}");
    }
}
