//! The gear on a lane's head (TL-187), a host's widgets on it (TL-215) and the hover line (TL-188).

use egui::{Event, PointerButton, pos2};
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::TrackShape;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::widget::{ExpectedLane, Timeline, TimelineOptions, selection_menu_labels};
use eventfull_view::Selection;
use eventfull_view::lanes::TrackInfo;
use eventfull_view::{LayerRef, Orientation, OverlayDefOwned};

use crate::widget::{COUNT_OVER, State, drag, harness, harness_of, harness_sized, settle, state_of};

/// The end of a selection that covers every lane's window, in nanoseconds.
const SELECTED_NS: i64 = 1_000_000_000_000;

/// The width and height of one orientation's heads in the board of heads.
const HEADS: (u32, u32) = (480, 260);

/// A click on a lane's gear opens the lane's menu, as the secondary click on its head does.
#[test]
fn a_click_on_the_gear_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let gear = h.state().timeline.as_ref().and_then(|t| t.gear(phase)).expect("the gear on the lane's head");
    assert!(h.query_by_label(COUNT_OVER).is_none(), "the menu is closed");
    drag(&mut h, gear.center(), egui::Vec2::ZERO, PointerButton::Primary);
    h.run_steps(2);
    assert!(h.query_by_label(COUNT_OVER).is_some(), "the menu is open");
}

/// The right click on the head opens the same menu.
#[test]
fn the_right_click_still_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    crate::widget::open_menu(&mut h, phase);
    assert!(h.query_by_label(COUNT_OVER).is_some(), "the menu is open");
}

/// A right click on a lane's body opens the lane's menu, as one on its head does (TL-257); one over the selection
/// opens the selection's menu instead.
#[test]
fn a_right_click_on_the_lane_body_opens_the_lane_menu_and_over_the_selection_the_selection_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("lane on screen");
    drag(&mut h, body.center(), egui::Vec2::ZERO, PointerButton::Secondary);
    h.run_steps(2);
    assert!(h.query_by_label(COUNT_OVER).is_some(), "the lane's menu is open");
    assert!(h.query_by_label(selection_menu_labels::ZOOM).is_none(), "no selection, no selection menu");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.query_by_label(COUNT_OVER).is_none(), "closed");
    let all = TickSpan::new(Tick(0), Tick(SELECTED_NS)).expect("a span");
    h.state_mut().view.select(Selection::new([], Some(all)));
    h.run_steps(2);
    drag(&mut h, body.center(), egui::Vec2::ZERO, PointerButton::Secondary);
    h.run_steps(2);
    assert!(h.query_by_label(selection_menu_labels::ZOOM).is_some(), "the selection's menu is open");
    assert!(h.query_by_label(COUNT_OVER).is_none(), "the lane's menu stays closed over the selection");
}

/// Every lane's menu lists the hidden lanes and a click shows one again (TRK-25); with none hidden the entry is off.
#[test]
fn a_lanes_menu_shows_a_hidden_lane_again() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, _, phase] = h.state().sample.tracks;
    let head = |h: &Harness<'_, State>, lane| h.state().timeline.as_ref().and_then(|t| t.head_rect(lane));
    crate::widget::open_menu(&mut h, phase);
    assert!(h.get_by_label("Hidden: 0").accesskit_node().is_disabled(), "none is hidden");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);

    crate::widget::open_menu(&mut h, frames);
    crate::widget::menu_click(&mut h, "Hide lane");
    settle(&mut h, 8);
    assert!(head(&h, frames).is_none(), "left out of the lanes");

    crate::widget::open_menu(&mut h, phase);
    crate::widget::menu_click(&mut h, "Hidden: 1");
    h.run_steps(4);
    h.get_by_label("can0.frames").click();
    settle(&mut h, 8);
    assert!(head(&h, frames).is_some(), "among the lanes again");
}

/// The hover line follows the pointer over the lanes and goes with it; the cursor stays where it was.
#[test]
fn the_hover_line_follows_the_pointer_and_moves_no_cursor() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("lane on screen");
    let cursor = h.state().view.cursor();
    let selection = h.state().view.selection().range();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "no pointer, no line");
    for share in [0.25, 0.6] {
        let at = pos2(body.min.x + body.width() * share, body.center().y);
        h.event(Event::PointerMoved(at));
        h.step();
        let line = h.state().timeline.as_ref().and_then(|t| t.hover_line()).expect("the line under the pointer");
        assert!((line - (at.x - body.min.x)).abs() <= 1.0, "at the pointer: {line} for {at:?}");
    }
    assert_eq!(h.state().view.cursor(), cursor, "the cursor stayed");
    assert_eq!(h.state().view.selection().range(), selection, "the selection stayed");
    h.event(Event::PointerGone);
    h.step();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "gone with the pointer");
}

/// No chip of a lane with layers covers its gear or its i button, and the two stay apart inside the head: with time
/// across and down, from the lowest lane up (TL-187).
#[test]
fn nothing_in_a_head_covers_its_buttons() {
    let mut board = image::RgbaImage::new(2 * HEADS.0, HEADS.1);
    for (column, orientation) in (0u32..).zip([Orientation::Horizontal, Orientation::Vertical]) {
        for px in [24_u16, 40, 64, 120, 240] {
            let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
            let [frames, errors, phase] = st.sample.tracks;
            let over = [(frames, vec![errors]), (phase, st.sample.more.clone())];
            st.layout.arrangement.orientation = orientation;
            for (host, layers) in &over {
                st.layout.lane_mut(*host).set_size_px(orientation, Some(px));
                st.layout.overlays.push(OverlayDefOwned {
                    host: *host,
                    host_project: None,
                    layers: layers.iter().copied().map(LayerRef::current).collect(),
                });
            }
            let mut h = harness_of(st);
            settle(&mut h, 8);
            if px == 64 {
                let cut = heads_of(&mut h, [frames, phase]);
                image::imageops::replace(&mut board, &cut, i64::from(column * HEADS.0), 0);
            }
            let t = h.state().timeline.as_ref().expect("timeline");
            for (host, layers) in &over {
                let (Some(head), Some(info)) = (t.head_rect(*host), t.info_button(*host)) else {
                    continue;
                };
                let gear = t.gear(*host);
                let at = format!("{orientation:?} {px} {host:?}");
                if let Some(g) = gear {
                    assert!(!g.intersects(info), "{at}: the gear {g:?} over the i button {info:?}");
                    assert!(head.x_range().contains(g.left()), "{at}: the gear {g:?} outside the head {head:?}");
                }
                for chip in core::iter::once(*host).chain(layers.iter().copied()) {
                    let Some(c) = t.chip_rect(*host, chip) else { continue };
                    for button in gear.into_iter().chain([info]) {
                        assert!(!c.intersects(button), "{at}: the chip {c:?} over the button {button:?}");
                    }
                }
            }
        }
    }
    egui_kittest::image_snapshot_options(&board, "lane_heads", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
}

/// The part of the frame the heads of an event lane and a series lane take, at most [HEADS].
fn heads_of(h: &mut Harness<'_, State>, tracks: [TrackId; 2]) -> image::RgbaImage {
    let t = h.state().timeline.as_ref().expect("timeline");
    let [a, b] = tracks.map(|k| t.head_rect(k).expect("the head on screen"));
    let r = a.union(b);
    let frame = h.render().expect("render");
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
    let (x, y, w, tall) = (r.min.x as u32, r.min.y as u32, r.width() as u32, r.height() as u32);
    image::imageops::crop_imm(&frame, x, y, w.min(HEADS.0), tall.min(HEADS.1)).to_image()
}

/// A host's mark on a track's head, as a pass's light or a "no pass writes it" dash: a 12-point box that shows a
/// tooltip.
pub(crate) fn mark(track: TrackId, ui: &mut egui::Ui) {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    let ink = ui.visuals().text_color();
    ui.painter().line_segment([r.left_center(), r.right_center()], egui::Stroke::new(2.0, ink));
    let label = format!("mark of {}", track.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &label));
    resp.on_hover_text("no pass writes it");
}

/// Whether the host drew a mark on `track`'s head, which then lies before its buttons, after its name and inside the
/// head; `at` names the case.
fn clear_of_the_mark(t: &Timeline, track: TrackId, at: &str) -> bool {
    let (Some(head), Some(info), Some(name), Some(mark)) =
        (t.head_rect(track), t.info_button(track), t.name_rect(track), t.head_extras_rect(track))
    else {
        return false;
    };
    for (what, r) in [("the i button", Some(info)), ("the gear", t.gear(track))] {
        let Some(r) = r else { continue };
        assert!(!mark.intersects(r), "{at} {track:?}: the mark {mark:?} over {what} {r:?}");
        assert!(
            mark.right() <= r.left() || mark.top() >= r.bottom(),
            "{at} {track:?}: the mark {mark:?} before or under {what} {r:?}"
        );
    }
    assert!(
        name.width() == 0.0 || name.right() <= mark.left() || name.bottom() <= mark.top(),
        "{at} {track:?}: the name {name:?} runs under the mark {mark:?}"
    );
    assert!(head.contains_rect(mark), "{at} {track:?}: the mark {mark:?} inside the head {head:?}");
    true
}

/// A host's widgets on a lane's head lie before its gear, never over the gear, the i button or the name: at every window
/// width down to the narrowest header, at every lane size, with time across and down (TL-215).
#[test]
fn a_hosts_widgets_on_a_head_stay_clear_of_its_buttons_and_name() {
    let mut drawn = 0;
    for orientation in [Orientation::Horizontal, Orientation::Vertical] {
        for width in [480.0, 640.0, 900.0, 1200.0] {
            for px in [24_u16, 40, 64] {
                let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
                st.layout.arrangement.orientation = orientation;
                let tracks = st.sample.tracks;
                for t in tracks {
                    st.layout.lane_mut(t).set_size_px(orientation, Some(px));
                }
                let mut h = harness_sized(st, TimelineOptions::default(), [width, 500.0]);
                settle(&mut h, 8);
                h.state_mut().head_extras = Some(mark);
                h.run_steps(2);
                assert!(
                    h.state().head_extras_drawn > 0,
                    "{orientation:?} {width} {px}: the host's widgets passed each frame"
                );
                let t = h.state().timeline.as_ref().expect("timeline");
                drawn += tracks
                    .iter()
                    .filter(|&&track| clear_of_the_mark(t, track, &format!("{orientation:?} {width} {px}")))
                    .count();
                if (orientation, width, px) == (Orientation::Horizontal, 640.0, 40) {
                    let r = h.state().timeline.as_ref().and_then(|t| t.head_rect(tracks[2])).expect("a head");
                    let mark = h.get_by_label(&format!("mark of {}", tracks[2].0)).rect().center();
                    h.hover_at(mark);
                    // past the tooltip's delay in the harness's own time
                    h.run_steps(40);
                    assert!(h.query_by_label("no pass writes it").is_some(), "the mark's own tooltip");
                    assert!(r.contains(mark));
                }
            }
        }
    }
    assert!(drawn > 20, "marks drawn on {drawn} heads");
}

/// A host's control too wide to stand beside a name.
fn wide(track: TrackId, ui: &mut egui::Ui) {
    let (_, resp) = ui.allocate_exact_size(egui::vec2(60.0, 12.0), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, format!("control of {}", track.0)));
}

/// The lane's name keeps its place and its room beside a host's control: the control goes to the line under the name,
/// or shows nowhere on a head of one line (TL-215).
#[test]
fn a_hosts_control_moves_under_the_name_or_goes_before_the_name_gives_way() {
    for (px, under) in [(24_u16, false), (40, true), (76, true)] {
        let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
        let track = st.sample.tracks[2];
        st.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(px));
        let mut h = harness_sized(st, TimelineOptions::default(), [640.0, 500.0]);
        settle(&mut h, 8);
        let name = |h: &Harness<'_, State>| h.state().timeline.as_ref().and_then(|t| t.name_rect(track)).expect("a name");
        let alone = name(&h);
        h.state_mut().head_extras = Some(wide);
        h.run_steps(3);
        assert_eq!(name(&h), alone, "{px}: the name as without the control");
        let t = h.state().timeline.as_ref().expect("timeline");
        let control = t.head_extras_rect(track);
        assert_eq!(control.is_some(), under, "{px}: {control:?}");
        if let Some(control) = control {
            assert!(
                control.top() >= alone.center().y && control.width() > 59.0,
                "{px}: whole, under the name: {control:?}"
            );
            assert!(t.head_rect(track).expect("a head").contains_rect(control), "{px}: inside the head");
        }
    }
}

/// With time down a head too narrow for its buttons keeps a host's mark, on the line under its name (TL-215).
#[test]
fn a_hosts_mark_stays_under_the_name_of_a_head_without_buttons() {
    let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
    let tracks = st.sample.tracks;
    st.layout.arrangement.orientation = Orientation::Vertical;
    for track in tracks {
        st.layout.lane_mut(track).set_size_px(Orientation::Vertical, Some(60));
    }
    let mut h = harness_of(st);
    settle(&mut h, 8);
    h.state_mut().head_extras = Some(mark);
    h.run_steps(3);
    let t = h.state().timeline.as_ref().expect("timeline");
    for track in tracks {
        let head = t.head_rect(track).expect("a head");
        assert!(head.width() <= 60.0 && t.gear(track).is_none(), "{track:?}: no room for buttons on {head:?}");
        let at = t.head_extras_rect(track).expect("the mark on the head");
        let name = t.name_rect(track).expect("a name");
        assert!(
            head.contains_rect(at) && at.top() >= name.center().y,
            "{track:?}: {at:?} under {name:?} on {head:?}"
        );
    }
}

/// On a head of one line a host's mark stays before the gear and a long name is cut; a wider control goes, and the name
/// has its room back (TL-215).
#[test]
fn a_hosts_mark_stays_on_a_head_of_one_line_and_cuts_a_long_name() {
    const LONG: &str = "a name far too long for the head of its lane";
    let track = TrackId(0x0001_0215);
    let mut st = state_of(SampleStore::new(215).expect("sample store"));
    st.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(22));
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let info = TrackInfo::new(track, vec!["asr".to_owned(), LONG.to_owned()], clock);
    let lane = ExpectedLane::new(info, TrackShape::Events { spans: true, flags: false });
    h.state_mut().timeline.as_mut().expect("timeline").set_expected_lanes(vec![lane]);
    settle(&mut h, 8);
    let name = |h: &Harness<'_, State>| h.state().timeline.as_ref().and_then(|t| t.name_rect(track)).expect("a name");
    let alone = name(&h);
    h.state_mut().head_extras = Some(mark);
    h.run_steps(3);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.head_rect(track).expect("a head").height() <= 22.0, "one line");
    let head = t.head_rect(track).expect("a head");
    let at = t.head_extras_rect(track).expect("the mark on the head");
    let cut = name(&h);
    assert!(head.contains_rect(at) && cut.right() <= at.left(), "{at:?} after {cut:?} on {head:?}");
    assert!(cut.width() > 0.0 && cut.width() < alone.width(), "the name gave way: {cut:?}, alone {alone:?}");
    h.state_mut().head_extras = Some(wide);
    h.run_steps(3);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.head_extras_rect(track), None, "no place for a control");
    assert_eq!(name(&h), alone, "the name as without it");
}

/// On a head of one line the badge of a hidden layer keeps its icon, beside a host's mark and before the gear, and the
/// long name is cut; its tooltip says the whole text and a click lists the layers (TL-204).
#[test]
fn a_hidden_layers_badge_stays_on_a_head_of_one_line_beside_a_hosts_mark() {
    let sample = SampleStore::new(9).expect("sample store");
    let (track, _) = sample
        .placed_events("file.a name far too long for the head of its lane", true)
        .expect("a hidden layer");
    let mut st = state_of(sample);
    st.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(22));
    let mut h = harness_of(st);
    settle(&mut h, 8);
    h.state_mut().head_extras = Some(mark);
    h.run_steps(3);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.head_rect(track).expect("a head").height() <= 22.0, "one line");
    assert!(clear_of_the_mark(t, track, "one line"), "the mark on the head");
    let mark = t.head_extras_rect(track).expect("the mark");
    let (badge, text) = t.source_badge(track).expect("the badge");
    let name = t.name_rect(track).expect("a name");
    assert_eq!(text, "", "its icon alone");
    assert!(
        name.width() > 0.0 && name.right() <= badge.left() && badge.right() <= mark.left(),
        "{name:?}, {badge:?}, {mark:?}"
    );
    h.hover_at(badge.center());
    // past the tooltip's delay in the harness's own time
    h.run_steps(40);
    assert!(h.query_by_label_contains("1 hidden\nA click").is_some(), "its tooltip says the whole text");
    drag(&mut h, badge.center(), egui::Vec2::ZERO, PointerButton::Primary);
    h.run_steps(3);
    assert!(h.query_by_label_contains("Layers of ").is_some(), "a click lists the layers");
}

/// A head's tooltip opens next to the pointer on its name, wherever the head sits in the list and however tall it is.
#[test]
fn a_heads_tooltip_opens_at_the_pointer_for_every_head() {
    let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
    let tracks = st.sample.tracks;
    for (t, px) in tracks.iter().zip([40_u16, 120, 200]) {
        st.layout.lane_mut(*t).set_size_px(Orientation::Horizontal, Some(px));
    }
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_notes(Some(Box::new(|f| {
        Some(eventfull_timeline::widget::LaneNote { text: format!("note of {}", f.label), ..Default::default() })
    })));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let mut below = Vec::new();
    for track in tracks {
        let t = h.state().timeline.as_ref().expect("timeline");
        let (Some(head), Some(name)) = (t.head_rect(track), t.name_rect(track)) else {
            continue;
        };
        let facts = t.tracks().get(track).expect("known");
        let (label, display) = (facts.label.clone(), facts.display.clone());
        let at = name.center();
        h.hover_at(at);
        // past the card's sizing frames, to where egui leaves it
        h.run_steps(6);
        h.get_by_label(&format!("note of {label}"));
        // the card's title: the name again, apart from the head's own node
        let tip = h.get_all_by_label(&display).map(|n| n.rect()).find(|r| *r != head).expect("the card's title");
        below.push((head.height(), tip.top() - at.y, tip.left() - at.x));
    }
    assert_eq!(below.len(), 3, "every head shown: {below:?}");
    for &(tall, down, right) in &below {
        assert!(
            (0.0..40.0).contains(&down),
            "a head {tall} tall: its card {down} below the pointer, not under the head"
        );
        assert!((-20.0..20.0).contains(&right), "a head {tall} tall: its card {right} right of the pointer");
        assert!((down - below[0].1).abs() < 1.0, "the same distance from the pointer on every head: {below:?}");
    }
}
