//! Lanes and groups fold (TL-313): every lane's arrow folds it to one line and opens it, a drag of its edge does the
//! same without its icon changing, an open group's row folds the group, and folding slides.

use egui::accesskit::Toggled;
use egui::{Event, PointerButton, Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::head::HeadIcon;
use eventfull_timeline::widget::{FOLD_LANE_LABEL, FOLD_LANES_LABEL, SETTINGS_LABEL, Timeline, TimelineOptions};
use eventfull_view::{LayoutOwned, Orientation};
use shrink_wrap::prelude::*;

use crate::widget::{State, drag, harness, harness_sized, lane_frames, open_menu, settle, state_of};

/// The size of a folded lane as the layout has it by default.
const FOLDED_PX: f32 = 22.0;

/// Steps until what a click folded or opened stands still.
fn slid(h: &mut Harness<'_, State>) {
    h.run_steps(lane_frames());
    settle(h, 8);
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

/// The store with a lane of every kind, time along `o`, in a window that shows them all.
fn every_kind(o: Orientation) -> Harness<'static, State> {
    let mut state = state_of(SampleStore::with_every_kind(17).expect("sample store"));
    state.layout.arrangement.orientation = o;
    let mut h = harness_sized(state, TimelineOptions::default(), [4000.0, 1600.0]);
    settle(&mut h, 20);
    h
}

/// The names of the lanes with a button that says `does` ("Fold" or "Open") them, groups left out.
fn arrows(h: &Harness<'_, State>, does: &str) -> Vec<String> {
    h.query_all_by_label_contains(&format!("{does} "))
        .filter_map(|n| n.accesskit_node().label())
        .filter_map(|l| l.strip_prefix(&format!("{does} ")).map(str::to_owned))
        .filter(|l| !l.starts_with("group "))
        .collect()
}

/// The size across time of each lane of a track on screen, with its label.
fn sizes(h: &Harness<'_, State>, o: Orientation) -> Vec<(String, f32)> {
    let t = timeline(h);
    let across = |r: Rect| if o == Orientation::Horizontal { r.height() } else { r.width() };
    t.tracks().facts().filter_map(|f| Some((f.label.clone(), across(t.lane_rect(f.id)?)))).collect()
}

/// Each lane, whatever it shows, folds to the layout's one line by its arrow and opens to the size it had; the folds
/// come back with a saved layout.
#[test]
fn every_lane_kind_folds_and_opens_by_its_arrow() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = every_kind(o);
        let before = sizes(&h, o);
        let names = arrows(&h, "Fold");
        assert!(names.len() >= 8 && names.len() == before.len(), "an arrow on each lane: {names:?} {before:?}");
        for name in &names {
            h.get_by_label(&format!("Fold {name}")).click();
            slid(&mut h);
        }
        settle(&mut h, 20);
        assert_eq!(arrows(&h, "Open"), names, "{o:?}: every lane folded");
        for (label, px) in sizes(&h, o) {
            assert!(one_line(px), "{label} {o:?}: one line, not {px}");
        }

        let bytes = h.state().layout.to_ww_bytes_owned().expect("encodes");
        let mut state = state_of(SampleStore::with_every_kind(17).expect("sample store"));
        state.layout = LayoutOwned::from_ww_bytes_owned(&bytes).expect("reads");
        let mut again = harness_sized(state, TimelineOptions::default(), [4000.0, 1600.0]);
        settle(&mut again, 20);
        assert_eq!(arrows(&again, "Open"), names, "{o:?}: folded as saved");

        for name in &names {
            h.get_by_label(&format!("Open {name}")).click();
            slid(&mut h);
        }
        settle(&mut h, 20);
        assert_eq!(sizes(&h, o), before, "{o:?}: the sizes from before");
    }
}

/// With lanes set not to fold, no head has an arrow and a lane folded before shows whole.
#[test]
fn the_view_settings_turn_folding_off() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    h.state_mut().layout.lane_mut(phase).folded = true;
    settle(&mut h, 8);
    assert!(one_line(timeline(&h).head_rect(phase).expect("shown").height()));
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(3);
    h.get_by_label(FOLD_LANES_LABEL).click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    slid(&mut h);
    assert!(h.state().layout.lanes_stay_open);
    assert!(timeline(&h).head_rect(phase).expect("shown").height() > FOLDED_PX, "open again");
    assert!(arrows(&h, "Fold").is_empty() && arrows(&h, "Open").is_empty(), "no arrows");
}

/// The lane's menu folds it to one line and opens it (TL-317); with lanes set not to fold its button is off.
#[test]
fn the_lane_menu_folds_a_lane_and_opens_it() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let toggled = |h: &Harness<'_, State>| h.get_by_label(FOLD_LANE_LABEL).accesskit_node().toggled();
    open_menu(&mut h, phase);
    h.run_steps(3);
    assert_eq!(toggled(&h), Some(Toggled::False));
    h.get_by_label(FOLD_LANE_LABEL).click();
    slid(&mut h);
    assert_eq!(toggled(&h), Some(Toggled::True), "the menu stays open");
    assert!(one_line(timeline(&h).head_rect(phase).expect("shown").height()));
    h.get_by_label(FOLD_LANE_LABEL).click();
    slid(&mut h);
    assert!(timeline(&h).head_rect(phase).expect("shown").height() > FOLDED_PX, "open again");

    h.state_mut().layout.lanes_stay_open = true;
    h.run_steps(2);
    h.get_by_label(FOLD_LANE_LABEL).click();
    slid(&mut h);
    assert!(!h.state().layout.lane(phase).is_some_and(|l| l.folded), "off while lanes do not fold");
}

/// The arrow shows in the icon's place while the pointer is on the head, and only then.
#[test]
fn the_arrow_takes_the_icons_place_under_the_pointer() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let head = timeline(&h).head_rect(phase).expect("shown");
    assert_eq!(timeline(&h).head_icon(phase), Some(HeadIcon::Series));
    h.hover_at(head.center());
    h.run_steps(2);
    assert_eq!(timeline(&h).head_icon(phase), Some(HeadIcon::Fold));
    h.event(Event::PointerGone);
    h.run_steps(2);
    assert_eq!(timeline(&h).head_icon(phase), Some(HeadIcon::Series));
}

/// Whether a lane `px` thick is folded to one line.
fn one_line(px: f32) -> bool {
    (px - FOLDED_PX).abs() < 0.01
}

/// Moves the pointer to `to` and steps; the height of `track`'s lane set in the layout and whether it is folded, its
/// icon checked to be the kind's.
fn moved(h: &mut Harness<'_, State>, track: TrackId, to: Pos2) -> bool {
    h.event(Event::PointerMoved(to));
    h.step();
    assert_eq!(timeline(h).head_icon(track), Some(HeadIcon::Series), "the kind's icon with the pointer at {to:?}");
    h.state().layout.lane_folded(track)
}

/// Moves the pointer to the place `at` gives each of `sizes`: the first at which `track`'s lane is `folded`, as it then
/// stays.
fn turns_once(h: &mut Harness<'_, State>, track: TrackId, sizes: &[f32], (folded, at): (bool, &dyn Fn(f32) -> Pos2)) -> f32 {
    let now: Vec<bool> = sizes.iter().map(|size| moved(h, track, at(*size))).collect();
    let first = now.iter().position(|f| *f == folded).expect("turns on the way");
    assert!(now[first..].iter().all(|f| *f == folded), "turned at {}, then back: {now:?}", sizes[first]);
    sizes[first]
}

/// A drag of a lane's edge up and down across the size it folds at folds and opens it, its head showing the kind's icon
/// in every frame, though the pointer crosses in and out of the head. Past the size it folded at the lane stays folded
/// for a few points more, so a pointer held near it flips nothing.
#[test]
fn a_drag_across_the_fold_keeps_the_icon() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let head = timeline(&h).head_rect(phase).expect("shown");
    let set = h.state().layout.lane(phase).and_then(|d| d.size_px(Orientation::Horizontal));
    let edge = egui::pos2(head.center().x, head.bottom());
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.hover_at(edge);
    h.step();
    h.event(press(edge, true));
    h.step();
    let at = |size: f32| egui::pos2(edge.x, head.top() + size);
    // up through the head in steps of a point: open, then folded once
    let mut sizes = Vec::new();
    let mut size = head.height();
    while size > FOLDED_PX - 4.0 {
        size -= 1.0;
        sizes.push(size);
    }
    let folded_at = turns_once(&mut h, phase, &sizes, (true, &at));
    // back and forth around that size: nothing flips
    for k in 0..12_u8 {
        let by = if k % 2 == 0 { 2.0 } else { -2.0 };
        assert!(moved(&mut h, phase, at(folded_at + by)), "stays folded within a few points");
    }
    sizes.reverse();
    sizes.push(head.height());
    let opened_at = turns_once(&mut h, phase, &sizes, (false, &at));
    assert!(opened_at >= folded_at + 4.0, "opens past where it folded: {opened_at} against {folded_at}");
    // folded again and let go, it keeps the size from before for its arrow
    assert!(moved(&mut h, phase, at(FOLDED_PX)));
    h.event(press(at(FOLDED_PX), false));
    h.step();
    assert_eq!(
        h.state().layout.lane(phase).and_then(|d| d.size_px(Orientation::Horizontal)),
        set,
        "the size kept for the arrow"
    );
    settle(&mut h, 8);
    assert!(one_line(timeline(&h).head_rect(phase).expect("shown").height()));
}

/// The row of the open group `label`, where a click folds it.
fn row(h: &Harness<'_, State>, label: &str) -> Rect {
    h.get_by_label(&format!("Fold group {label}")).rect()
}

/// A click anywhere on an open group's row folds the group, as its head's chevron does; a drag there selects a range,
/// and with the middle button pans, as over a lane. With time down an open group has no row, its name in the heads.
#[test]
fn an_open_groups_row_folds_it_and_leaves_drags_to_the_lanes() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, ..] = h.state().sample.tracks;
    let at = row(&h, "can0").center();
    let by = vec2(120.0, 0.0);
    drag(&mut h, at, by, PointerButton::Primary);
    assert!(h.state().view.selection().range().is_some(), "a drag selects");
    assert!(timeline(&h).head_rect(frames).is_some(), "and folds nothing");
    let start = h.state().view.window();
    drag(&mut h, at, by, PointerButton::Middle);
    assert_ne!(h.state().view.window(), start, "a middle drag pans");
    assert!(timeline(&h).head_rect(frames).is_some(), "and folds nothing");
    drag(&mut h, at, egui::Vec2::ZERO, PointerButton::Primary);
    slid(&mut h);
    assert!(timeline(&h).head_rect(frames).is_none(), "the group's lanes folded away");
    assert!(h.query_by_label("Fold group can0").is_none(), "no open row left");
}

/// An open group's row says its name at its end: the head says it at the start.
#[test]
fn an_open_groups_name_stands_at_the_end_of_its_row() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let row = row(&h, "can0");
    let ink = eventfull_timeline::theme::Theme::LIGHT.colors.ink4;
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let inked = |from: f32| {
        let close = |p: &image::Rgba<u8>| p.0.iter().zip(ink.to_array()).take(3).all(|(a, b)| a.abs_diff(b) < 24);
        let on = |x: u32, y: u32| {
            Rect::from_min_size(egui::pos2(from, row.top()), vec2(80.0, row.height())).contains(egui::pos2(x as f32, y as f32))
        };
        img.enumerate_pixels().filter(|(x, y, p)| on(*x, *y) && close(p)).count()
    };
    let (start, end) = (inked(row.left()), inked(row.right() - 80.0));
    assert!(end > start + 10, "the name's ink: {end} pixels at the end, {start} at the start");
}

/// A folded group's row shows its lanes in little; a click on one opens the group with that lane selected.
#[test]
fn a_folded_groups_strip_opens_it_at_its_lane() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, errors, _] = h.state().sample.tracks;
    h.get_by_label("Fold group can0").click();
    slid(&mut h);
    assert!(timeline(&h).head_rect(errors).is_none(), "folded");
    let strip = h
        .query_all_by_label_contains("can0: ")
        .filter_map(|n| n.accesskit_node().label().map(|l| (l, n.rect())))
        .find(|(l, _)| l.ends_with("frames"))
        .expect("the strip of can0.frames");
    drag(&mut h, strip.1.center(), egui::Vec2::ZERO, PointerButton::Primary);
    slid(&mut h);
    assert!(timeline(&h).head_rect(errors).is_some() && timeline(&h).head_rect(frames).is_some(), "open again");
    assert_eq!(timeline(&h).selected_lanes().collect::<Vec<_>>(), [&frames.into()], "the strip's lane selected");
}

/// Half way through a fold every closing lane lies past its group's row and before what follows the group: nothing of it
/// shows over a header. With time across its size only shrinks.
#[test]
fn a_closing_lane_stays_between_its_header_and_the_next() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut state = crate::widget::state(3);
        state.layout.arrangement.orientation = o;
        let mut h = harness_sized(state, TimelineOptions::default(), [1200.0, 700.0]);
        settle(&mut h, 8);
        let [frames, errors, phase] = h.state().sample.tracks;
        let across = |r: Rect| match o {
            Orientation::Horizontal => (r.top(), r.bottom()),
            Orientation::Vertical => (r.left(), r.right()),
        };
        let header = (o == Orientation::Horizontal).then(|| row(&h, "can0"));
        let can0 = eventfull_view::GroupKeyOwned::Path { segments: vec!["can0".to_owned()] };
        h.state_mut().layout.set_collapsed(&can0, true);
        // each lane's head and body as they were a frame ago
        let mut last = [[f32::INFINITY; 2]; 2];
        let mut half = false;
        for _ in 0..lane_frames() {
            h.step();
            let t = timeline(&h);
            let next = t.head_rect(phase).map(|r| across(r).0).expect("the lane of the next group");
            for (track, last) in [errors, frames].into_iter().zip(&mut last) {
                for (r, last) in [t.head_rect(track), t.lane_rect(track)].into_iter().zip(last) {
                    let Some(r) = r else { continue };
                    let (a, b) = across(r);
                    if let Some(header) = header {
                        assert!(a >= header.bottom() - 0.5, "{o:?}: past its header: {r:?} {header:?}");
                    }
                    assert!(b <= next + 0.5, "{o:?}: before the next group's lane at {next}: {r:?}");
                    // with time down the lanes share the window, so one may grow into room another leaves
                    if o == Orientation::Horizontal {
                        assert!(b - a <= *last + 0.01, "only shrinks: {} after {last}", b - a);
                    }
                    half |= last.is_finite() && b - a < *last;
                    *last = b - a;
                }
            }
        }
        assert!(half, "{o:?}: seen between open and folded");
        settle(&mut h, 8);
        assert!(timeline(&h).lane_rect(frames).is_none(), "{o:?}: gone");
    }
}
