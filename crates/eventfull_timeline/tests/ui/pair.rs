//! A lane drawn as icons and data (TL-186): a row of icons over the lane's data as its kind draws it, on one time axis
//! with one cursor and one hover, chosen in the lane's menu beside the other forms.

use egui::Rect;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;
use eventfull_view::icons::LaneForm;

use crate::widget::{State, bodies_of, harness, harness_of, open_menu, settle, state_of, until};

/// The window the harness shows, from tick 0.
const WINDOW_NS: f64 = 2e9;
/// An icon row's default size: the theme's medium lane.
const ICONS_PX: f32 = 32.0;

fn form(h: &Harness<'_, State>, track: TrackId) -> LaneForm {
    h.state().layout.lane(track).map_or(LaneForm::Auto, |d| d.form)
}

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// Picks `name` in the "Draw as" of `track`'s lane menu and waits for the lanes to follow.
fn draw_as(h: &mut Harness<'_, State>, track: TrackId, name: &str) {
    open_menu(h, track);
    h.get_by_label(name).click();
    h.run_steps(2);
    settle(h, 8);
}

/// The harness of seed 3 with its series `phase` drawn as icons and data.
fn paired() -> (Harness<'static, State>, TrackId) {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    draw_as(&mut h, phase, "icons and data");
    assert_eq!(form(&h, phase), LaneForm::IconsAndData, "kept in the layout");
    (h, phase)
}

/// The bodies of `track` handed over last frame: its icon row and its data row, each by its rect.
fn rows(h: &Harness<'_, State>, track: TrackId) -> (Rect, Rect) {
    let bodies = bodies_of(h, &[track]);
    assert_eq!(bodies.len(), 2, "an icon row and a data row: {bodies:?}");
    let mut rects: Vec<Rect> = bodies.iter().map(|(_, r, _)| *r).collect();
    rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
    (rects[0], rects[1])
}

/// Where tick `t` lies along a lane `width` points long.
fn along(t: Tick, width: f32) -> f64 {
    t.0 as f64 / WINDOW_NS * f64::from(width)
}

/// A series drawn as icons and data draws an icon row of the default size at the lane's top and its lines under it,
/// both on the lane's time axis.
#[test]
fn a_pair_draws_icons_over_the_data_on_one_axis() {
    let (mut h, phase) = paired();
    h.state_mut().view.set_cursor(Some(Tick(1_000_000_000)));
    settle(&mut h, 8);
    let t = timeline(&h);
    let lane = t.lane_rect(phase).expect("phase on screen");
    let (icons, data) = rows(&h, phase);
    assert_eq!((icons.top(), icons.height()), (lane.top(), ICONS_PX), "the icon row at the lane's top");
    assert_eq!((data.top(), data.bottom()), (icons.bottom(), lane.bottom()), "the data row the rest of the lane");
    assert_eq!((icons.x_range(), data.x_range()), (lane.x_range(), lane.x_range()), "one time axis");
    let Some(Body::Series(series)) = t.body(phase) else {
        panic!("the data drawn as a series: {:?}", t.lane_error(phase))
    };
    let row = t.icon_row(phase).expect("the icon row laid out");
    assert!(row.icons.len() > 1, "icons along the row: {}", row.icons.len());
    assert!(row.side_px <= f64::from(ICONS_PX), "icons fit their row: {}", row.side_px);
    for icon in &row.icons {
        assert!(
            (icon.along - along(icon.tick, lane.width())).abs() < 1.0,
            "icon at {:?} on the axis: {}",
            icon.tick,
            icon.along
        );
    }
    let cursor = series.cursor.as_ref().expect("the series' value at the cursor");
    assert!((cursor.along - along(cursor.tick, lane.width())).abs() < 1.0, "the series on the same axis");
}

/// Both rows read the one cursor, and a pointer over either row hovers the same tick of the data.
#[test]
fn a_pair_shares_its_cursor_and_hover() {
    let (mut h, phase) = paired();
    let cursor = Tick(1_000_000_000);
    h.state_mut().view.set_cursor(Some(cursor));
    settle(&mut h, 8);
    let t = timeline(&h);
    let row = t.icon_row(phase).expect("the icon row laid out");
    let at = row.at_cursor().expect("an icon at the cursor");
    assert_eq!(row.value(at).map(|v| v.tick), Some(cursor), "the icon row's value at the cursor");
    let Some(Body::Series(series)) = t.body(phase) else {
        panic!("the data drawn as a series")
    };
    assert_eq!(series.cursor.as_ref().map(|c| c.tick), Some(cursor), "the data's value at the same cursor");

    let (icons, data) = rows(&h, phase);
    let x = icons.min.x + icons.width() * 0.4;
    let mut pointed = Vec::new();
    for y in [icons.center().y, data.center().y] {
        h.hover_at(egui::pos2(x, y));
        until(&mut h, "the data's value at the pointer", |s| {
            s.timeline
                .as_ref()
                .and_then(Timeline::pointed_values)
                .is_some_and(|(t, ..)| t == LaneTrack::of(phase))
        });
        let t = timeline(&h);
        let (_, tick, _) = t.pointed_values().expect("pointed");
        let Some(Body::Series(series)) = t.body(phase) else {
            panic!("the data drawn as a series")
        };
        assert_eq!(series.hover.as_ref().map(|v| v.tick), Some(tick), "the data row draws the hover");
        pointed.push(tick);
    }
    assert_eq!(pointed[0], pointed[1], "one hover over both rows");
}

/// The menu switches a lane from its kind to icons and data, to icons alone and back, each drawn as chosen; a set
/// icon row size moves the row and keeps the data row's; an events track of no states has the choice too.
#[test]
fn the_lane_menu_switches_a_pair_and_back() {
    let (mut h, phase) = paired();
    assert!(timeline(&h).icon_row(phase).is_some(), "paired");

    h.state_mut().layout.lane_mut(phase).icons_px = Some(48);
    settle(&mut h, 8);
    let (icons, data) = rows(&h, phase);
    assert_eq!(icons.height(), 48.0, "the icon row's size as set");
    assert!(data.height() >= 12.0, "the data row keeps room: {}", data.height());

    draw_as(&mut h, phase, "icons");
    assert_eq!(form(&h, phase), LaneForm::Icons);
    let t = timeline(&h);
    assert!(
        matches!(t.body(phase), Some(Body::Icons(_))) && t.icon_row(phase).is_none(),
        "icons alone, no row over them"
    );
    assert_eq!(bodies_of(&h, &[phase]).len(), 1, "one body");

    draw_as(&mut h, phase, "as its kind");
    assert_eq!(form(&h, phase), LaneForm::Auto);
    let t = timeline(&h);
    assert!(matches!(t.body(phase), Some(Body::Series(_))) && t.icon_row(phase).is_none(), "a series lane again");

    draw_as(&mut h, phase, "icons and data");
    assert!(timeline(&h).icon_row(phase).is_some(), "paired again");
    let (icons, _) = rows(&h, phase);
    assert_eq!(icons.height(), 48.0, "the icon row keeps its size");

    let errors = h.state().sample.tracks[1];
    open_menu(&mut h, errors);
    assert!(
        !h.get_by_label("icons and data").accesskit_node().is_disabled(),
        "events of no state draw icons (TL-203)"
    );
}

/// An edit track draws its clips: its menu has icons disabled, saying why.
#[test]
fn an_edit_track_draws_no_icons() {
    let mut h = harness_of(state_of(SampleStore::with_clips(3).expect("sample store")));
    settle(&mut h, 8);
    let [picture, _] = h.state().sample.edit.expect("edit tracks");
    open_menu(&mut h, picture);
    assert!(h.get_by_label("icons").accesskit_node().is_disabled(), "an edit track draws no icons");
    assert!(h.get_by_label("icons and data").accesskit_node().is_disabled(), "nor icons and data");
}
