//! The locations widget (LOC-4), driven by accessible labels: an offline location shows why, a move asks before its
//! cancel, a move that cannot run is off and says why, and each click comes out as an intent.

use std::path::PathBuf;

use egui::vec2;
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_headless::cpu_harness;
use eventfull_locations::{Location, LocationId, LocationState, Offline};
use eventfull_locations_ui::{Intent, LocationRow, LocationsModel, LocationsView, MoveEnded, MoveRow, ProjectRow};
use exact_units::Bytes;
use exact_units::origins::UnixSecs;

const GB: u64 = 1_000_000_000;
const NOW: i64 = 1_766_150_000;
const HOME: LocationId = LocationId::from_bytes([1; 16]);
const SSD: LocationId = LocationId::from_bytes([2; 16]);
const ARCHIVE: LocationId = LocationId::from_bytes([3; 16]);
const STICK: LocationId = LocationId::from_bytes([4; 16]);

struct State {
    model: LocationsModel,
    view: LocationsView,
    intents: Vec<Intent>,
}

fn state(id: LocationId, name: &str, root: &str, online: Result<(), Offline>, space: Option<(u64, u64)>) -> LocationState {
    LocationState {
        location: Location { id, name: name.to_owned(), root: PathBuf::from(root) },
        base: id == HOME,
        new_projects: id == HOME,
        online,
        free: space.map(|(free, _)| Bytes::new(free)),
        capacity: space.map(|(_, capacity)| Bytes::new(capacity)),
    }
}

fn project(name: &str, size_gb: u64, days: i64) -> ProjectRow {
    ProjectRow {
        path: PathBuf::from(format!("{name}.wwt")),
        name: name.to_owned(),
        size: Some(Bytes::new(size_gb * GB)),
        changed: Some(UnixSecs::from_raw(NOW - days * 86_400)),
        held: None,
        moving: None,
        ended: None,
    }
}

/// Home (the base, new projects), a big SSD with a move running, an archive drive unplugged, a stick nearly full.
fn model() -> LocationsModel {
    let bench = ProjectRow {
        held: Some("it is open in a session: close it first".to_owned()),
        ..project("bench run", 3, 0)
    };
    let moving = ProjectRow {
        moving: Some(MoveRow {
            to: HOME,
            step: Some("copied".to_owned()),
            done: Bytes::new(9 * GB),
            total: Bytes::new(24 * GB),
            cancellable: true,
        }),
        ..project("soak test", 24, 6)
    };
    let failed = ProjectRow {
        ended: Some(MoveEnded::Failed {
            to: STICK,
            why: "the stick was pulled during the copy".to_owned(),
        }),
        ..project("car trip", 2, 40)
    };
    LocationsModel {
        locations: vec![
            LocationRow {
                state: state(HOME, "Home", "/home/me/Scopewright", Ok(()), Some((180 * GB, 512 * GB))),
                projects: vec![project("first light", 1, 2), bench],
            },
            LocationRow {
                state: state(SSD, "Big SSD", "/run/media/me/ssd/scopewright", Ok(()), Some((1_400 * GB, 2_000 * GB))),
                projects: vec![moving, project("night capture", 140, 1), failed],
            },
            LocationRow {
                state: state(ARCHIVE, "Archive", "/run/media/me/archive", Err(Offline::NoMarker), None),
                projects: Vec::new(),
            },
            LocationRow {
                state: state(STICK, "Stick", "/run/media/me/stick", Ok(()), Some((2 * GB, 32 * GB))),
                projects: Vec::new(),
            },
        ],
        now: UnixSecs::from_raw(NOW),
        free_min: Bytes::new(5 * GB),
        add_off: None,
    }
}

fn harness(model: LocationsModel) -> Harness<'static, State> {
    let state = State { model, view: LocationsView::new(), intents: Vec::new() };
    let mut h = cpu_harness().with_size(vec2(900.0, 520.0)).with_theme(egui::Theme::Dark).build_ui_state(
        |ui, s: &mut State| {
            if let Some(intent) = s.view.show(ui, &s.model) {
                s.intents.push(intent);
            }
        },
        state,
    );
    ve_theme::setup(&h.ctx);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.run_steps(3);
    h
}

/// Steps while the pointer rests until a label containing `text` shows, at most a second of frames.
fn shows(h: &mut Harness<'_, State>, text: &str) {
    for _ in 0..60 {
        if h.query_by_label_contains(text).is_some() {
            return;
        }
        h.step();
    }
    panic!("nothing says {text:?}");
}

fn click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn is_off(h: &Harness<'_, State>, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_disabled()
}

#[test]
fn an_offline_location_shows_why_and_only_forget_runs() {
    let mut h = harness(model());
    assert!(h.query_by_label_contains("No marker: its drive is unplugged").is_some(), "the rail says why");
    click(&mut h, "Archive");
    assert!(h.query_by_label_contains("Its projects show while it is online").is_some());
    assert!(is_off(&h, "Remove…"), "an offline location's marker cannot be deleted");
    assert!(is_off(&h, "Send new projects here"));
    h.get_by_label("Remove…").hover();
    shows(&mut h, "plug its drive in to remove its marker");

    click(&mut h, "Forget…");
    assert!(h.state().intents.is_empty(), "a forget asks first");
    shows(&mut h, "Forget Archive on this PC?");
    click(&mut h, "Forget location");
    assert_eq!(h.state().intents, [Intent::Forget { location: ARCHIVE }]);
}

#[test]
fn a_move_asks_before_its_cancel() {
    let mut h = harness(model());
    click(&mut h, "Big SSD");
    assert!(h.query_by_label("Moving to Home").is_some());
    assert!(h.query_by_label("copied: \u{2007}9.0 GB of 24.0 GB").is_some(), "the bar says its step and bytes");
    assert!(h.query_by_label_contains("The move to Stick failed: the stick was pulled").is_some());

    click(&mut h, "Cancel move…");
    assert!(h.state().intents.is_empty(), "the first click only asks");
    shows(&mut h, "Stop the move to Home?");
    click(&mut h, "Cancel");
    assert!(h.state().intents.is_empty(), "Cancel leaves the move running");
    assert!(h.query_by_label("Stop move").is_none());

    click(&mut h, "Cancel move…");
    click(&mut h, "Stop move");
    assert_eq!(h.state().intents, [Intent::CancelMove { from: SSD, path: PathBuf::from("soak test.wwt") }]);
}

#[test]
fn a_cancel_after_the_copy_is_placed_is_off_and_says_why() {
    let mut model = model();
    let moving = model
        .locations
        .get_mut(1)
        .and_then(|ssd| ssd.projects.get_mut(0))
        .and_then(|soak| soak.moving.as_mut())
        .expect("the soak test moves");
    moving.step = Some("placed".to_owned());
    moving.cancellable = false;
    let mut h = harness(model);
    click(&mut h, "Big SSD");
    assert!(is_off(&h, "Cancel move…"));
    h.get_by_label("Cancel move…").hover();
    shows(&mut h, "the move finishes by itself");
}

#[test]
fn a_move_that_cannot_run_is_off_and_says_why() {
    let mut h = harness(model());
    assert!(is_off(&h, "Move bench run…"), "the app holds an open project");
    h.get_by_label("Move bench run…").hover();
    shows(&mut h, "it is open in a session: close it first");

    click(&mut h, "Move first light…");
    for (to, why) in [("To Home", "it lies here"), ("To Archive", "`Archive` is offline: no marker")] {
        assert!(is_off(&h, to), "{to}");
        h.get_by_label(to).hover();
        shows(&mut h, why);
    }
    assert!(!is_off(&h, "To Stick"), "1.00 GB fits in its 2.00 GB");
    assert!(!is_off(&h, "To Big SSD"));
    click(&mut h, "To Big SSD");
    assert_eq!(h.state().intents, [Intent::Move { from: HOME, path: PathBuf::from("first light.wwt"), to: SSD }]);
}

#[test]
fn a_full_location_takes_no_move_and_the_base_is_never_removed() {
    let mut model = model();
    let first_light = model
        .locations
        .get_mut(0)
        .and_then(|home| home.projects.get_mut(0))
        .expect("home holds first light");
    first_light.size = Some(Bytes::new(5 * GB));
    let mut h = harness(model);
    click(&mut h, "Move first light…");
    h.get_by_label("To Stick").hover();
    shows(&mut h, "`Stick` has 2.00 GB free and the project takes 5.00 GB");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(is_off(&h, "Remove…"));
    assert!(is_off(&h, "Forget…"));
    h.get_by_label("Remove…").hover();
    shows(&mut h, "the base is never removed or forgotten");
}

#[test]
fn a_location_s_actions_come_out_as_intents() {
    let mut h = harness(model());
    click(&mut h, "Stick");
    click(&mut h, "Send new projects here");
    click(&mut h, "Remove…");
    shows(&mut h, "Remove Stick?");
    click(&mut h, "Remove location");
    click(&mut h, "Add location…");
    assert_eq!(
        h.state().intents,
        [
            Intent::NewProjects { location: STICK },
            Intent::Remove { location: STICK },
            Intent::Add
        ]
    );

    let mut model = model();
    model.add_off = Some("the web build keeps no locations".to_owned());
    let mut h = harness(model);
    assert!(is_off(&h, "Add location…"));
    h.get_by_label("Add location…").hover();
    shows(&mut h, "the web build keeps no locations");
}

#[test]
fn the_widget_as_a_snapshot() {
    let mut h = harness(model());
    click(&mut h, "Big SSD");
    h.snapshot_options("locations", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(200));
}
