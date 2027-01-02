//! Orientation in a lane's menu (TL-389): a series, a struct's items and three tracks drawn as one, the convention put and
//! undone in the project, and why a track cannot be one.

use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::{Actor, ActorId, PathEditOwned, PutPathOwned, TrackId};
use eventfull_orientation::{AngleOrder, FormOwned, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn, path_of};
use eventfull_samples::SampleError;
use eventfull_samples::attitude::{AttitudeTracks, LATE_ITEMS, items, turn_at, write_attitude, write_attitude_late};
use eventfull_samples::store::SampleStore;
use eventfull_store::Store;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{LaneAction, LaneActionControl, LaneActionGroup};
use eventfull_view::comments::Written;
use eventfull_view::edit::{EditError, PathWriter};
use eventfull_view::icons::{IconLane, IconRecorder, IconRect, IconShape, IconStyle, LaneForm, Rgba};

use crate::widget::{State, harness_of, menu_click, open_menu, over_seconds, settle, state_of};

/// Two turns nearer than this, in radians, are one: the numbers are stored as f32.
pub(crate) const NEAR: f64 = 1e-3;

/// The tumble's lanes over its 10 s, and none of the samples' own.
pub(crate) fn tumble(change: impl FnOnce(&mut State, &AttitudeTracks)) -> (Harness<'static, State>, AttitudeTracks) {
    tumble_by(write_attitude, change)
}

/// [tumble] with its run written by `write`.
pub(crate) fn tumble_by(
    write: impl FnOnce(&Store) -> Result<AttitudeTracks, SampleError>,
    change: impl FnOnce(&mut State, &AttitudeTracks),
) -> (Harness<'static, State>, AttitudeTracks) {
    tumble_in(SampleStore::new(2), write, change)
}

fn tumble_in(
    sample: Result<SampleStore, SampleError>,
    write: impl FnOnce(&Store) -> Result<AttitudeTracks, SampleError>,
    change: impl FnOnce(&mut State, &AttitudeTracks),
) -> (Harness<'static, State>, AttitudeTracks) {
    let sample = sample.expect("sample store");
    let tracks = write(&sample.store).expect("the tumble");
    let mut state = over_seconds(state_of(sample), 10.0);
    state.run = TickSpan::new(Tick(0), Tick(10_000_000_000));
    for t in state.sample.tracks {
        state.layout.lane_mut(t).hidden = true;
    }
    change(&mut state, &tracks);
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, tracks)
}

fn kept(h: &Harness<'_, State>, track: TrackId) -> Option<TrackOrientationsOwned> {
    let value = h.state().sample.store.path_value(&path_of(track))?;
    Some(TrackOrientationsOwned::read(&value).expect("reads"))
}

pub(crate) fn icons<'h>(h: &'h Harness<'_, State>, track: TrackId) -> Option<&'h IconLane> {
    let t = h.state().timeline.as_ref().expect("timeline");
    match t.body(track) {
        Some(Body::Icons(lane)) => Some(lane),
        _ => None,
    }
}

/// The turn of each model the lane of `track` draws, by its tick.
pub(crate) fn turns(h: &Harness<'_, State>, track: TrackId) -> Vec<(i64, Turn)> {
    let lane = icons(h, track).expect("an icon lane");
    let renderer = lane.renderer.as_ref().expect("a renderer");
    let none = Rgba::rgb(0, 0, 0);
    let style = IconStyle {
        colour: none,
        value: none,
        ink: none,
        faint: none,
        background: none,
        axes: [none; 3],
        line_px: 1.0,
        hairline_px: 1.0,
        at_cursor: false,
        beside: None,
    };
    let one = |i: &eventfull_view::icons::Icon| {
        let mut r = IconRecorder::default();
        renderer.paint(&lane.track, &lane.value(i)?, (IconRect::square([16.0, 16.0], 32.0), &style), &mut r);
        r.shapes.into_iter().find_map(|s| match s {
            IconShape::Model(_, turn, _) => Some((i.tick.0, turn)),
            _ => None,
        })
    };
    lane.icons.iter().filter_map(one).collect()
}

fn assert_tumbles(h: &Harness<'_, State>, track: TrackId) {
    let all = turns(h, track);
    assert!(all.len() > 5, "{} turns", all.len());
    assert_as_told(&all);
}

/// Each of `turns` is the tumble's at its tick.
fn assert_as_told(turns: &[(i64, Turn)]) {
    for (t, got) in turns.iter().copied() {
        let [w, x, y, z] = turn_at(t);
        let off = got.angle_to(Turn { w, x, y, z });
        assert!(off < NEAR, "at {t}: {off} rad off");
    }
}

/// Whether the button beside Draw as is off; the group below it has the same name.
fn is_button_off(h: &Harness<'_, State>) -> bool {
    h.get_by_role_and_label(Role::Button, "Orientation").accesskit_node().is_disabled()
}

#[test]
fn the_menu_makes_four_numbers_an_orientation_and_an_undo_takes_it_back() {
    let (mut h, tracks) = tumble(|_, _| ());
    let track = tracks.quaternion;
    assert!(icons(&h, track).is_none(), "four numbers without names are lines");
    assert_eq!(kept(&h, track), None);
    open_menu(&mut h, track);
    assert!(h.query_by_label("xyzw").is_none(), "no convention, no rows of one");
    menu_click(&mut h, "Orientation");
    settle(&mut h, 8);
    let first = kept(&h, track).expect("kept with the project");
    assert_eq!(h.state().layout.lane(track).map(|d| d.form), Some(LaneForm::Icons), "and drawn");
    assert_eq!(first.orientations.len(), 1);

    menu_click(&mut h, "xyzw");
    settle(&mut h, 8);
    let [w, x, y, z] = [3, 0, 1, 2].map(SourceOwned::channel);
    let want = TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z }));
    assert_eq!(kept(&h, track), Some(want), "w last");
    assert_tumbles(&h, track);

    let store = h.state().sample.store.clone();
    store.undo().expect("undone");
    settle(&mut h, 8);
    assert_eq!(kept(&h, track), Some(first), "one step back");
    store.undo().expect("undone");
    settle(&mut h, 8);
    assert_eq!(kept(&h, track), None);
    assert!(icons(&h, track).is_none(), "lines again: no icon fits");
}

/// What a host offers for the orientation of a lane: a command, one that holds, one that cannot run, and a setting.
fn offer(h: &mut Harness<'_, State>) {
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_actions(Some(Box::new(|_| {
        let entry = |id: &str| LaneAction {
            id: id.to_owned(),
            label: id.to_owned(),
            hover: format!("About {id}"),
            group: LaneActionGroup::Orientation,
            ..LaneAction::default()
        };
        let model = |id: &str, is_on| LaneAction {
            menu: vec!["Model".to_owned()],
            control: LaneActionControl::Choice,
            checked: Some(is_on),
            ..entry(id)
        };
        vec![
            entry("Find from the data"),
            LaneAction { checked: Some(true), ..entry("Shown large") },
            LaneAction {
                off: Some("No accelerometer beside it".to_owned()),
                ..entry("Check against gravity")
            },
            model("Body", true),
            model("Rover", false),
        ]
    })));
    h.run_steps(2);
}

fn chosen<'h>(h: &'h Harness<'_, State>) -> Vec<&'h str> {
    h.state().lane_actions.iter().map(|c| c.id.as_str()).collect()
}

/// The place of the one node called `label`, top first.
fn top_of(h: &Harness<'_, State>, label: &str) -> f32 {
    h.get_by_label(label).rect().top()
}

#[test]
fn a_hosts_entries_stand_in_the_group_under_the_convention() {
    let (mut h, tracks) = tumble(|s, t| s.layout.lane_mut(t.items).form = LaneForm::Icons);
    offer(&mut h);
    open_menu(&mut h, tracks.items);
    let is_on = |h: &Harness<'_, State>, label: &str| h.get_by_label(label).accesskit_node().toggled() == Some(Toggled::True);
    assert!(is_on(&h, "Shown large"), "what holds is checked");
    assert!(!is_on(&h, "Find from the data"));
    assert!(is_on(&h, "Body") && !is_on(&h, "Rover"), "the setting's value");
    assert!(top_of(&h, "Convention") < top_of(&h, "To top") && top_of(&h, "To top") < top_of(&h, "Find from the data"));
    menu_click(&mut h, "Rover");
    assert_eq!(chosen(&h), ["Rover"]);
    assert!(h.query_by_label("Convention").is_some(), "a setting leaves the menu open");

    assert!(h.get_by_label("Check against gravity").accesskit_node().is_disabled());
    h.get_by_label("Check against gravity").scroll_to_me();
    h.run_steps(4);
    h.get_by_label("Check against gravity").hover();
    h.run_steps(60);
    assert!(h.query_by_label_contains("No accelerometer beside it").is_some(), "the reason on hover");
    menu_click(&mut h, "Check against gravity");
    menu_click(&mut h, "Find from the data");
    assert_eq!(chosen(&h), ["Rover", "Find from the data"], "one that is off reports nothing");
    assert!(h.query_by_label("Convention").is_none(), "a command closes the menu");
    assert_eq!(kept(&h, tracks.items), None, "the timeline itself changed nothing");
}

#[test]
fn a_hosts_entries_stand_on_a_lane_without_a_convention_too() {
    let (mut h, tracks) = tumble(|_, _| ());
    offer(&mut h);
    open_menu(&mut h, tracks.quaternion);
    assert!(h.query_by_label("Convention").is_none(), "four numbers without names say none");
    menu_click(&mut h, "Find from the data");
    assert_eq!(chosen(&h), ["Find from the data"]);
}

#[test]
fn a_mounting_off_right_angles_is_told_by_its_angles_until_a_right_one_is_picked() {
    const ANGLES: &str = "roll 10.0\u{b0}, pitch \u{2212}5.0\u{b0}, yaw 30.0\u{b0}";
    let (mut h, tracks) = tumble(|s, t| {
        s.layout.lane_mut(t.quaternion).form = LaneForm::Icons;
        let [w, x, y, z] = [3, 0, 1, 2].map(SourceOwned::channel);
        let mounting = Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, [10.0, -5.0, 30.0].map(f64::to_radians));
        let of = OrientationOwned {
            mounting: Some(mounting),
            ..OrientationOwned::of(FormOwned::Quaternion { w, x, y, z })
        };
        let edit = TrackOrientationsOwned::one(of).put(t.quaternion, None).expect("an edit");
        s.sample.store.edit_paths(vec![edit]).expect("kept");
    });
    open_menu(&mut h, tracks.quaternion);
    assert!(h.query_by_label(ANGLES).is_some(), "the angles in words");
    assert!(top_of(&h, ANGLES) < top_of(&h, "To nose"), "above the rows, which stay");
    // a name of an axis stands in each row: the one in the row of the nose
    let row = h.get_by_label("To nose").rect().center().y;
    let nearest = |a: &f32, b: &f32| (a - row).abs().total_cmp(&(b - row).abs());
    let at = h.get_all_by_label("\u{2212}X").map(|n| n.rect().center().y).min_by(nearest).expect("a row");
    h.get_all_by_label("\u{2212}X").find(|n| n.rect().center().y == at).expect("in the row").click();
    settle(&mut h, 8);
    let mounting = kept(&h, tracks.quaternion).expect("kept").orientations[0].mounting.expect("turned");
    let nose = mounting.back().turned([1.0, 0.0, 0.0]);
    assert!((nose[0] + 1.0).abs() < 1e-9, "the sensor's -X to the nose: {nose:?}");
    assert!(h.query_by_label_contains("roll 10").is_none(), "a right angle is marked in its row");
    assert!(h.query_by_label("Mounting").is_none());
}

const PERSON: Actor = Actor { id: ActorId(7), session: 1 };

/// A host's writer: under its person, or sent to another process.
struct Hosts {
    is_sent: bool,
}

impl PathWriter for Hosts {
    fn write(&mut self, store: &Store, edit: PathEditOwned) -> Result<Written, EditError> {
        if self.is_sent {
            return Ok(Written::Sent);
        }
        Ok(Written::Made(store.edit_paths_as(PERSON, vec![edit])?))
    }
}

#[test]
fn a_hosts_writer_takes_the_choice_and_its_persons_undo_takes_it_back() {
    let (mut h, tracks) = tumble(|_, _| ());
    let track = tracks.quaternion;
    let set = |h: &mut Harness<'_, State>, is_sent| {
        let t = h.state_mut().timeline.as_mut().expect("timeline");
        t.set_path_writer(Some(Box::new(Hosts { is_sent })));
    };
    set(&mut h, true);
    open_menu(&mut h, track);
    menu_click(&mut h, "Orientation");
    settle(&mut h, 8);
    assert_eq!(kept(&h, track), None, "sent: the timeline itself writes nothing");

    set(&mut h, false);
    menu_click(&mut h, "Orientation");
    settle(&mut h, 8);
    assert!(kept(&h, track).is_some(), "the host wrote it");
    let store = h.state().sample.store.clone();
    store.undo_as(PERSON).expect("the person's own step");
    settle(&mut h, 8);
    assert_eq!(kept(&h, track), None);
}

#[test]
fn a_struct_with_named_parts_draws_by_itself_and_says_why_it_stays() {
    let (mut h, tracks) = tumble(|s, t| s.layout.lane_mut(t.items).form = LaneForm::Icons);
    assert_eq!(kept(&h, tracks.items), None, "nothing is written for it");
    assert_tumbles(&h, tracks.items);
    open_menu(&mut h, tracks.items);
    assert!(is_button_off(&h), "its names say so");
    menu_click(&mut h, "World to body");
    settle(&mut h, 8);
    let now = kept(&h, tracks.items).expect("a change is kept");
    let direction = now.orientations.first().map(|o| o.direction);
    assert_eq!(direction, Some(eventfull_orientation::Direction::WorldToBody));
    let back = |(t, got): (i64, Turn)| {
        let [w, x, y, z] = turn_at(t);
        got.angle_to(Turn { w, x, y, z }.back())
    };
    assert!(turns(&h, tracks.items).into_iter().map(back).all(|off| off < NEAR), "the way back");
    assert!(!is_button_off(&h), "what is kept can be taken away");
}

#[test]
fn three_tracks_beside_each_other_are_one_orientation() {
    let (mut h, tracks) = tumble(|_, _| ());
    let [roll, pitch, yaw] = tracks.angles;
    open_menu(&mut h, roll);
    menu_click(&mut h, "Orientation");
    settle(&mut h, 8);
    let kept = kept(&h, roll).expect("kept");
    let form = kept.orientations.first().map(|o| o.form.clone()).expect("one");
    let of: Vec<Option<TrackId>> = form.sources().into_iter().map(|s| s.track).collect();
    assert_eq!(of, [None, Some(pitch), Some(yaw)]);
    assert_tumbles(&h, roll);
}

#[test]
fn a_track_of_too_few_numbers_says_why_it_is_none() {
    let sample = SampleStore::new(2).expect("sample store");
    let track = sample.tracks[2];
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    open_menu(&mut h, track);
    assert!(is_button_off(&h));
}

#[test]
fn a_convention_that_does_not_read_is_told_and_not_guessed() {
    let (mut h, tracks) = tumble(|s, t| {
        s.layout.lane_mut(t.quaternion).form = LaneForm::Icons;
        // of a channel the track does not have
        let [w, x, y, z] = [0, 1, 2, 9].map(SourceOwned::channel);
        let of = TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z }));
        let edit = of.put(t.quaternion, None).expect("an edit");
        s.sample.store.edit_paths(vec![edit]).expect("kept");
    });
    assert!(icons(&h, tracks.quaternion).is_none(), "nothing is drawn by a guess");
    assert!(h.query_all_by_label_contains("channel").count() > 0, "the head says why");
    open_menu(&mut h, tracks.quaternion);
    assert!(h.query_by_label("Convention").is_some(), "and the menu");
    assert!(h.query_by_label("xyzw").is_none(), "with nothing to change in it");
}

/// The lane of the four numbers with a convention kept that reads its last one from the track `z` gives.
fn with_z_of(z: impl FnOnce(&AttitudeTracks) -> TrackId) -> (Harness<'static, State>, TrackId) {
    let (h, tracks) = tumble(|s, t| {
        s.layout.lane_mut(t.quaternion).form = LaneForm::Icons;
        let [w, x, y, last] = [0, 1, 2, 3].map(SourceOwned::channel);
        let of = TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z: last.of(z(t)) }));
        // made for another track, as an edit refuses a track's own: a file may hold anything
        let Ok(PathEditOwned::Put(put)) = of.put(t.items, None) else {
            panic!("an edit")
        };
        let put = PutPathOwned { path: path_of(t.quaternion), ..put };
        s.sample.store.edit_paths(vec![PathEditOwned::Put(put)]).expect("kept");
    });
    (h, tracks.quaternion)
}

/// The head of the lane of `track` says `why`, and its menu too.
fn says_why(h: &mut Harness<'_, State>, track: TrackId, why: &str) {
    let on_head = h.query_all_by_label_contains(why).count();
    assert!(on_head > 0, "the head says why");
    open_menu(h, track);
    assert!(h.query_all_by_label_contains(why).count() > on_head, "and the menu");
}

#[test]
fn a_convention_that_names_its_own_track_says_so() {
    let (mut h, track) = with_z_of(|t| t.quaternion);
    assert!(icons(&h, track).is_none(), "nothing is drawn");
    says_why(&mut h, track, "its own track");
}

#[test]
fn a_convention_that_names_a_track_not_there_says_so() {
    let (mut h, track) = with_z_of(|_| TrackId(1));
    assert!(icons(&h, track).is_none(), "nothing is drawn");
    says_why(&mut h, track, "not in the project");
}

#[test]
fn the_tracks_info_says_the_convention_in_words() {
    let (mut h, tracks) = tumble(|s, t| s.layout.lane_mut(t.items).form = LaneForm::Icons);
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(tracks.items);
    crate::info::read(&mut h, tracks.items);
    let t = h.state().timeline.as_ref().expect("timeline");
    let overview = t.overview(tracks.items).expect("read");
    let line = overview.lines.iter().find(|l| l.name == "Orientation").expect("a line of it");
    assert!(line.value.contains("body to world"), "{line:?}");
    assert_eq!(line.note, "by its names");
}

/// The ticks of the items that came past the reorder window.
fn late_ticks() -> Vec<i64> {
    let items = items().expect("the items");
    LATE_ITEMS.filter_map(|seq| Some(items.get(usize::from(seq))?.start.0)).collect()
}

#[test]
fn late_items_draw_their_orientation() {
    let (h, tracks) = tumble_by(write_attitude_late, |s, t| s.layout.lane_mut(t.items).form = LaneForm::Icons);
    assert_tumbles(&h, tracks.items);
    let drawn: Vec<i64> = turns(&h, tracks.items).into_iter().map(|(t, _)| t).collect();
    let folded: u64 = icons(&h, tracks.items).expect("icons").icons.iter().map(|i| i.folded).sum();
    assert_eq!(drawn.len() as u64 + folded, items().expect("the items").len() as u64, "every item once: {drawn:?}");
    assert!(late_ticks().iter().any(|t| drawn.contains(t)), "late ones too: {drawn:?}");
}

/// The lane of the series draws icons by a convention that reads its numbers from the items of the struct.
fn numbers_of_the_items(s: &mut State, t: &AttitudeTracks) {
    s.layout.lane_mut(t.quaternion).form = LaneForm::Icons;
    let [w, x, y, z] = ["q.w", "q.x", "q.y", "q.z"].map(|path| SourceOwned::field(path).of(t.items));
    let of = TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z }));
    s.sample.store.edit_paths(vec![of.put(t.quaternion, None).expect("an edit")]).expect("kept");
}

#[test]
fn an_orientation_reads_the_late_items_of_another_track() {
    let (h, tracks) = tumble_by(write_attitude_late, numbers_of_the_items);
    // an instant holds at its own tick alone, which few of a series' icons stand at
    let all = turns(&h, tracks.quaternion);
    assert_as_told(&all);
    let drawn: Vec<i64> = all.into_iter().map(|(t, _)| t).collect();
    assert!(late_ticks().iter().any(|t| drawn.contains(t)), "at a late item's tick: {drawn:?}");
}

/// The light of a lane tells of its own track, so its head says what another track's numbers leave out.
#[test]
fn an_orientation_says_that_another_track_leaves_late_items_out() {
    let (h, tracks) = tumble_in(SampleStore::without_late_room(2), write_attitude_late, numbers_of_the_items);
    let note = icons(&h, tracks.quaternion).expect("icons").note.clone().expect("a note");
    assert!(note.starts_with("imu.attitude: 4 late items"), "{note}");
    assert!(h.query_all_by_label_contains("4 late items").count() > 0, "on the head");
}
