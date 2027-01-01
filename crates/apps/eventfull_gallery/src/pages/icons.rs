//! The icon lanes page (TL-162): each default renderer over a track of its kind, a heading as a needle, a pose and a
//! point in a box, flags as dots, a drive mode as its colour and a current as a gauge, the cursor's
//! icon highlighted. A second page draws a body's orientation (TL-389) from every form a track holds one in.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use egui::{Ui, UiBuilder};
use eventfull_core::TrackId;
use eventfull_datagen::attitude as item;
use eventfull_orientation::{About, Axis, FormOwned, OrientationOwned, SourceOwned};
use eventfull_samples::attitude;
use eventfull_samples::series::{FLAGS_NAMES, FLAGS_SPAN, SeriesRun, autorange_run, flags_run, floats_run, heading_run};
use eventfull_samples::{Item, StoredEvents, ns_clock};
use eventfull_time::{AxisAnchor, Clock, FloatSecs, Tick};
use eventfull_timeline::surface::{Body, Layer};
use eventfull_view::colour::{LaneColour, LaneHue};
use eventfull_view::decode::Decoders;
use eventfull_view::events::EventLayers;
use eventfull_view::icons::{
    FieldReads, IconKey, IconLane, IconLaneInput, IconRenderer as _, IconStates, IconTrack, OrientationIcon, PointIcon,
};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::series::{SeriesTrack, Wrap};
use eventfull_view::{Texts, ViewState, Window};

use super::panel::{Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};
use exact_units::Secs;

inventory::submit! {
    PageEntry {
        name: "Icons along a lane",
        group: "Elements",
        element: "Icon lane",
        order: 350,
        story: Story {
            problem: "A robot's heading, pose and drive mode read badly as lines: a heading wraps, a pose is three \
                      numbers that mean one place, a mode is a word. A person wants to see the robot's state at a \
                      glance along the time axis, as a video's thumbnails show its pictures.",
            setup: "Seven lanes of a robot, each drawn as icons: its heading from −π to π, its pose on a circle 1 m \
                    across, the same pose from a position track and a heading track, a point on a figure of eight, \
                    three state flags, its drive mode and a supply current. The cursor sits at 6.2 s.",
            try_it: "Drag a lane to pan: each icon keeps its tick and value. Zoom with Ctrl+wheel: the step between \
                     icons moves 1, 2, 5. Click to move the cursor: the icon nearest it shows the value there, \
                     outlined.",
            solution: "The lane samples its track at multiples of the shortest 1-2-5 step that leaves an icon's room, \
                       so a pan keeps every icon in place. Each holds the last sample at or before its tick, as a \
                       series lane's cursor does. A renderer an app registers by label or type draws each icon; \
                       without one the track's kind picks a default. A renderer may read other tracks too: the \
                       pose of two tracks reads its heading at each icon's tick.",
        },
        make: || Box::new(IconsPage::new(&PANELS)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A tumbling body",
        group: "Elements",
        element: "Series lane",
        order: 309,
        story: Story {
            problem: "How a thing stands is written as four numbers, three angles or nine, in many conventions, and none \
                      of them can be read as lines. A person wants to see which way it points, and to trust that every \
                      track of it is read the same way.",
            setup: "One body rolls once and pitches twice in 10 s, written as a series of x, y, z and w, as items of a \
                    struct every 500 ms, and as three series of angles. A last series grows to a wrong length after 5 s. \
                    The cursor sits at 6.2 s.",
            try_it: "Compare the lanes at one time: all stand alike. Drag a lane to pan and zoom with Ctrl+wheel: each \
                     icon keeps its tick.",
            solution: "The track's convention says what its numbers mean, and every form becomes one turn of a \
                       shaded model: a long nose, a fin on top, an orange left side and a violet right one. Without a \
                       GPU three axes stand for it: the nose is an arrow with a tail, the left side ends in a \
                       ring, the top in a crossbar. Numbers of a wrong length are drawn with a mark beside them.",
        },
        make: || Box::new(IconsPage::new(&TURNS)),
    }
}

/// The lanes' thickness across, horizontal and vertical.
const LANE_PX: (f32, f32) = (40.0, 110.0);
/// Where the cursor sits, in nanoseconds.
const CURSOR: Tick = Tick(6_200_000_000);
/// The pose's and the point's rate, samples a second, and their length in seconds.
const PATH_RATE_HZ: u32 = 50;
const PATH_SPAN: Secs<u32> = Secs::new(20);
/// The drive mode's run ends here, in nanoseconds.
const MODES_END: Tick = Tick(20_000_000_000);

/// A pose on a circle 1 m across, once round in 10 s, its heading along the circle: x, y and heading per sample.
fn pose_values() -> Vec<f32> {
    (0..PATH_RATE_HZ * PATH_SPAN.get())
        .flat_map(|i| {
            let a = core::f64::consts::TAU * f64::from(i) / f64::from(PATH_RATE_HZ * 10);
            let heading =
                (a + core::f64::consts::FRAC_PI_2 + core::f64::consts::PI).rem_euclid(core::f64::consts::TAU) - core::f64::consts::PI;
            #[expect(clippy::cast_possible_truncation, reason = "a sample written as f32")]
            [(0.5 * a.cos()) as f32, (0.5 * a.sin()) as f32, heading as f32]
        })
        .collect()
}

/// A point on a figure of eight, once round in 10 s: x and y per sample.
fn point_values() -> Vec<f32> {
    (0..PATH_RATE_HZ * PATH_SPAN.get())
        .flat_map(|i| {
            let a = core::f64::consts::TAU * f64::from(i) / f64::from(PATH_RATE_HZ * 10);
            #[expect(clippy::cast_possible_truncation, reason = "a sample written as f32")]
            [a.sin() as f32, (a.sin() * a.cos()) as f32]
        })
        .collect()
}

/// A drive mode's changes: (start in nanoseconds, mode).
const MODES: [(i64, &str); 6] = [
    (0, "idle"),
    (2_000_000_000, "explore"),
    (7_500_000_000, "return"),
    (11_000_000_000, "run"),
    (16_000_000_000, "brake"),
    (18_000_000_000, "done"),
];

/// A series run and its track, opened.
type Series = (SeriesRun, SeriesTrack);

/// The page's runs.
struct Runs {
    heading: Series,
    pose: Series,
    /// The pose's x and y alone, and its heading alone: a pose of two tracks.
    position: Series,
    pose_heading: Series,
    point: Series,
    flags: Series,
    current: Series,
    modes: StoredEvents,
    turns: Turns,
}

/// A tumbling body in every form.
struct Turns {
    quaternion: Series,
    items: StoredEvents,
    fields: FieldReads,
    angles: [Series; 3],
    /// The quaternion, a tenth too long after half its time.
    long: Series,
}

fn runs() -> &'static Result<Runs, String> {
    static RUNS: OnceLock<Result<Runs, String>> = OnceLock::new();
    RUNS.get_or_init(|| {
        let open = |run: SeriesRun| SeriesTrack::open(run.chain(), run.track()).map(|t| (run, t)).map_err(|e| e.to_string());
        let clock = ns_clock().map_err(|e| e.to_string())?;
        let pose = floats_run(clock.clone(), "robot.pose", 3, PATH_RATE_HZ, &pose_values()).map_err(|e| e.to_string())?;
        let point = floats_run(clock.clone(), "robot.target", 2, PATH_RATE_HZ, &point_values()).map_err(|e| e.to_string())?;
        let values = pose_values();
        let xy: Vec<f32> = values.as_chunks::<3>().0.iter().flat_map(|&[x, y, _]| [x, y]).collect();
        let yaw: Vec<f32> = values.as_chunks::<3>().0.iter().map(|&[_, _, h]| h).collect();
        let position = floats_run(clock.clone(), "physics.position", 2, PATH_RATE_HZ, &xy).map_err(|e| e.to_string())?;
        let pose_heading = floats_run(clock.clone(), "physics.heading", 1, PATH_RATE_HZ, &yaw).map_err(|e| e.to_string())?;
        let items = MODES.map(|(t, m)| Item {
            start: Tick(t),
            end: Tick(t),
            flags: 0,
            payload: m.as_bytes().to_vec(),
        });
        Ok(Runs {
            heading: open(heading_run().map_err(|e| e.to_string())?)?,
            pose: open(pose)?,
            position: open(position)?,
            pose_heading: open(pose_heading)?,
            point: open(point)?,
            flags: open(flags_run().map_err(|e| e.to_string())?)?,
            current: open(autorange_run(7).map_err(|e| e.to_string())?)?,
            turns: turns(&clock)?,
            modes: StoredEvents::new(clock, "drive.mode", items).map_err(|e| e.to_string())?,
        })
    })
}

/// The orientation of the struct's items: by the names of its fields.
fn of_items() -> OrientationOwned {
    let [w, x, y, z] = ["q.w", "q.x", "q.y", "q.z"].map(SourceOwned::field);
    OrientationOwned::of(FormOwned::Quaternion { w, x, y, z })
}

fn turns(clock: &Clock) -> Result<Turns, String> {
    let open = |label: &str, channels: usize, values: &[f32]| {
        let run = floats_run(clock.clone(), label, channels, attitude::RATE_HZ, values).map_err(|e| e.to_string())?;
        let track = SeriesTrack::open(run.chain(), run.track()).map_err(|e| e.to_string())?;
        Ok::<_, String>((run, track))
    };
    let values = attitude::quaternions();
    let half = values.len() / 2;
    let long: Vec<f32> = values.iter().enumerate().map(|(i, v)| if i < half { *v } else { v * 1.1 }).collect();
    let [roll, pitch, yaw] = attitude::ANGLE_LABELS;
    let bundles = BTreeMap::from([(item::HASH.to_vec(), Arc::<[u8]>::from(item::bundle()))]);
    let icon = OrientationIcon::new(of_items(), TrackId(0), |_| None);
    let items = attitude::items().map_err(|e| e.to_string())?;
    Ok(Turns {
        quaternion: open(attitude::QUATERNION_LABEL, 4, &values)?,
        fields: FieldReads::new(&attitude::items_def(1), &bundles, icon.fields(None), &|_| None),
        items: StoredEvents::new(clock.clone(), attitude::ITEMS_LABEL, items).map_err(|e| e.to_string())?,
        angles: [
            open(roll, 1, &attitude::angles(0))?,
            open(pitch, 1, &attitude::angles(1))?,
            open(yaw, 1, &attitude::angles(2))?,
        ],
        long: open(LONG_LABEL, 4, &long)?,
    })
}

/// The label of [Turns::long].
const LONG_LABEL: &str = "imu.long";

/// Which track a panel draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Heading,
    Pose,
    /// A pose of two tracks: the position's lane reads the heading track.
    TwoTracks,
    Point,
    Flags,
    Mode,
    Current,
    /// A body's orientation as a series of four numbers, as items, as three tracks, and of a wrong length.
    Quaternion,
    Items,
    Angles,
    Long,
}

impl Data {
    /// What the renderer knows of its track, as a host's look would say it.
    fn track(self) -> IconTrack {
        let names = |n: &[&str]| n.iter().map(|&s| s.to_owned()).collect();
        let f = eventfull_core::Element::F32;
        match self {
            Self::Heading => IconTrack {
                unit: "rad".into(),
                wrap: Some(Wrap::PlusMinusPi),
                ..IconTrack::series("pose.yaw", f, 1)
            },
            // the pose's box spans its x and y, never the heading's wider values
            Self::Pose => IconTrack {
                unit: "m".into(),
                names: names(&["x", "y", "heading"]),
                ..IconTrack::series("robot.pose", f, 3)
            },
            Self::TwoTracks => IconTrack {
                unit: "m".into(),
                names: names(&["x", "y"]),
                inputs: vec![IconTrack { unit: "rad".into(), ..IconTrack::series("physics.heading", f, 1) }],
                ..IconTrack::series("physics.position", f, 2)
            },
            Self::Point => IconTrack {
                unit: "m".into(),
                names: names(&["x", "y"]),
                ..IconTrack::series("robot.target", f, 2)
            },
            Self::Flags => IconTrack {
                names: names(&FLAGS_NAMES),
                ..IconTrack::series("sensors.state", eventfull_core::Element::Bool, 3)
            },
            Self::Mode => IconTrack::states("drive.mode"),
            Self::Current => IconTrack { unit: "A".into(), ..IconTrack::series("supply.current", f, 1) },
            Self::Quaternion => IconTrack::series(attitude::QUATERNION_LABEL, f, 4),
            Self::Long => IconTrack::series(LONG_LABEL, f, 4),
            Self::Items => IconTrack::events(attitude::ITEMS_LABEL),
            Self::Angles => {
                let [roll, pitch, yaw] = attitude::ANGLE_LABELS.map(|label| IconTrack::series(label, f, 1));
                IconTrack { inputs: vec![pitch, yaw], ..roll }
            }
        }
    }

    /// Its lane's palette entry (TL-161): blue for motion, purple for states, green for sensors.
    const fn hue(self) -> u8 {
        match self {
            Self::Flags | Self::Mode => 3,
            Self::Current => 2,
            Self::Heading | Self::Pose | Self::TwoTracks | Self::Point | Self::Quaternion | Self::Items | Self::Angles | Self::Long => 0,
        }
    }
}

/// The panels: caption, track and window span in seconds.
const PANELS: [(&str, Data, f64); 7] = [
    ("A heading from −π to π as a needle, zero to the right", Data::Heading, 20.0),
    ("A pose: a dot in the range of its x and y, a tick for its heading", Data::Pose, 20.0),
    ("A pose of two tracks: the position's icons read the heading track", Data::TwoTracks, 20.0),
    ("A point: x and y in the lane's range", Data::Point, 20.0),
    ("Flags as dots: slipping, wall contact, in goal", Data::Flags, FLAGS_SPAN.get()),
    ("A drive mode as its colour and its name", Data::Mode, 20.0),
    ("A supply current as a gauge over its range", Data::Current, 20.0),
];

/// The panels of the body's orientation.
const TURNS: [(&str, Data, f64); 4] = [
    ("A series of x, y, z and w", Data::Quaternion, 10.0),
    ("Items of a struct, by the names of its fields", Data::Items, 10.0),
    ("Three series: roll, pitch and yaw", Data::Angles, 10.0),
    ("A series whose length is wrong after 5 s", Data::Long, 10.0),
];

/// One panel: its caption and view, and what it laid out last.
struct Panel {
    caption: &'static str,
    data: Data,
    view: ViewState,
    lane: Option<Result<IconLane, String>>,
}

impl Panel {
    /// "41 icons every 500 ms · angle".
    fn status(&self) -> String {
        match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(l)) => {
                #[expect(clippy::cast_precision_loss, reason = "a step in nanoseconds, written")]
                let ms = l.step as f64 / 1e6;
                let name = l.renderer.as_ref().map_or("none", |r| r.name());
                // the icons of items stand at the items, at no step
                let every = if l.step > 0 { format!(" every {ms} ms") } else { String::new() };
                format!("{} icons{every} · {name}", l.icons.len())
            }
        }
    }
}

struct IconsPage {
    panels: Vec<Panel>,
    decoders: Arc<Decoders>,
    ruler_style: RulerStyle,
    head: HeadFit<(RulerStyle, Orientation)>,
}

impl IconsPage {
    fn new(panels: &[(&'static str, Data, f64)]) -> Self {
        let panels = match (ns_clock(), runs()) {
            (Ok(clock), Ok(_)) => panels
                .iter()
                .filter_map(|&(caption, data, span_s)| {
                    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-0.4), FloatSecs::of(span_s + 0.8)).ok()?;
                    let mut view = ViewState::new(clock.clone(), w).ok()?;
                    view.set_cursor(Some(CURSOR));
                    Some(Panel { caption, data, view, lane: None })
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            panels,
            decoders: Arc::new(decoders()),
            ruler_style: RulerStyle::Compact,
            head: HeadFit::new(),
        }
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals, runs: &Runs) {
        let o = g.orientation;
        let look = (self.ruler_style, o);
        let head = self.head.len(look, head_limits(o));
        let lane_px = match o {
            Orientation::Horizontal => LANE_PX.0,
            Orientation::Vertical => LANE_PX.1,
        };
        let bands = Bands::new(ui.available_size(), &g.theme, o, (lane_px, head), self.ruler_style);
        let mut style = self.ruler_style;
        let decoders = &self.decoders;
        let panels = &mut self.panels;
        let n = panels.len();
        scroll(ui, o, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("icons-panel", k)).max_rect(ui.max_rect()));
            let track = panel.data.track();
            if let Ok(Some(band)) = ruler_band(&child, g, slot.origin, &bands, &mut panel.view, (&track.label, &mut style)) {
                let vo = view_orientation(o);
                let across_px = f64::from(match vo {
                    eventfull_view::Orientation::Horizontal => band.body.height(),
                    eventfull_view::Orientation::Vertical => band.body.width(),
                });
                let input = IconLaneInput {
                    axis: &band.axis,
                    clock: &band.clock,
                    map: None,
                    across_px,
                    cursor: panel.view.cursor(),
                    end: (panel.data == Data::Mode).then_some(MODES_END),
                    smooth: false,
                    track: &track,
                };
                let mut lane = panel.lane.take().and_then(Result::ok).unwrap_or_default();
                let laid = lay_out(&mut lane, runs, panel.data, &input).map(|()| {
                    lane.renderer = Some(Arc::clone(decoders.icon_renderer(&lane.track)));
                    lane
                });
                if let Ok(l) = &laid {
                    let painter = child.painter();
                    painter.rect_filled(band.body, 0.0, g.theme.colors.bg);
                    let layer = Layer {
                        colour: Some(LaneHue { colour: LaneColour::palette(panel.data.hue()), axes: true }),
                        ..Layer::default()
                    };
                    g.paint_layer(painter, (band.body, vo), Body::Icons(l), (layer, None));
                }
                panel.lane = Some(laid);
            }
            caption_ui(ui, slot.caption, &g.theme, panel.caption, &panel.status(), o);
        });
        self.head.settle(ui, look, bands.need.get(), head_limits(o));
        self.ruler_style = style;
    }
}

/// The pages' decoders: the pose of two tracks registered for the position, reading the heading by its label, and the body's
/// orientation for each of its tracks.
fn decoders() -> Decoders {
    let mut d = Decoders::default();
    let pose = PointIcon::pose_of(IconKey::Label("physics.heading".to_owned()));
    d.register_icons(IconKey::Label("physics.position".to_owned()), Arc::new(pose));
    let quaternion = |[w, x, y, z]: [SourceOwned; 4]| OrientationOwned::of(FormOwned::Quaternion { w, x, y, z });
    let last = || quaternion([3, 0, 1, 2].map(SourceOwned::channel));
    let angle = |track: TrackId| SourceOwned::channel(0).of(track);
    let angles = OrientationOwned::of(FormOwned::Angles {
        first: Axis::X,
        second: Axis::Y,
        third: Axis::Z,
        about: About::Fixed,
        unit: None,
        values: vec![SourceOwned::channel(0), angle(TrackId(1)), angle(TrackId(2))],
    });
    let [roll, ..] = attitude::ANGLE_LABELS;
    for (label, of) in [
        (attitude::QUATERNION_LABEL, last()),
        (LONG_LABEL, last()),
        (attitude::ITEMS_LABEL, of_items()),
        (roll, angles),
    ] {
        let icon = OrientationIcon::new(of, TrackId(0), |_| None);
        d.register_icons(IconKey::Label(label.to_owned()), Arc::new(icon));
    }
    d
}

/// Lays `lane` out from the run of `data` over `input`.
fn lay_out(lane: &mut IconLane, runs: &Runs, data: Data, input: &IconLaneInput<'_>) -> Result<(), String> {
    let series = |(run, track): &Series, lane: &mut IconLane| lane.layout_series(run.chain(), track, input).map_err(|e| e.to_string());
    match data {
        Data::Heading => series(&runs.heading, lane),
        Data::Pose => series(&runs.pose, lane),
        Data::TwoTracks => {
            series(&runs.position, lane)?;
            let (run, track) = &runs.pose_heading;
            lane.read_input_series(0, (run.chain(), track), (input.cursor, input.end, None))
                .map_err(|e| e.to_string())
        }
        Data::Point => series(&runs.point, lane),
        Data::Flags => series(&runs.flags, lane),
        Data::Current => series(&runs.current, lane),
        Data::Quaternion => series(&runs.turns.quaternion, lane),
        Data::Long => series(&runs.turns.long, lane),
        Data::Angles => {
            let [roll, others @ ..] = &runs.turns.angles;
            series(roll, lane)?;
            for (k, (run, track)) in others.iter().enumerate() {
                lane.read_input_series(k, (run.chain(), track), (input.cursor, input.end, None))
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Data::Items => {
            let reads = runs.turns.items.reads().map_err(|e| e.to_string())?;
            let states = IconStates {
                look: &|_, _, out: &mut Texts| out.list_str(""),
                category: &|_| None,
                numbers: &|_, payload, out| runs.turns.fields.read(payload, out),
                unknown: &[],
            };
            lane.layout_events(EventLayers::One(&reads), input, states).map_err(|e| e.to_string())
        }
        Data::Mode => {
            let reads = runs.modes.reads().map_err(|e| e.to_string())?;
            let look = |o: u64, _: u32, out: &mut Texts| {
                // a mode that does not read gets no label
                reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).ok();
            };
            let states = IconStates {
                look: &look,
                category: &|_| None,
                numbers: &|_, _, _| {},
                unknown: &[],
            };
            lane.layout_states(EventLayers::One(&reads), input, states).map_err(|e| e.to_string())
        }
    }
}

impl Page for IconsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        match runs() {
            Ok(runs) => self.panels(ui, g, runs),
            Err(e) => {
                ui.label(format!("No sample data: {e}"));
            }
        }
    }
}
