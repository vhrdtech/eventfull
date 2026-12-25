//! A film on the XY view (TL-374), timed: 40 s of stereo at [RATE_HZ] that draw [PICTURES_HZ] pictures a
//! second, 7 680 000 samples, in a view of [SIZE_PX]. What the UI thread pays a frame, egui's own work and the upload
//! left out: the strokes found and handed to a provider that only copies them. The GPU's part is not measured.
//!
//! - played at [PICTURES_HZ] frames a second, forwards, backwards and jumping, in light that fades
//! - light kept for ever and lines, until the whole path is drawn: the frames it takes and the longest
//! - read: a step of a frame of a run in a store (`XyRead::read_step`)

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Rect, Shape, Vec2, pos2, vec2};
use eventfull_samples::xy::PoseStore;
use eventfull_time::Tick;
use eventfull_timeline::phosphor::{BeamFrame, BeamKept, BeamProvider, GlassFrame};
use eventfull_timeline::theme::{self, Mode, Theme};
use eventfull_timeline::xy::{XyLayer, XyView};
use eventfull_view::ViewContext;
use eventfull_view::xy::{Beam, BeamSegment, XyChannel, XyLook, XyPath, XyRead, XyRuns, XyStyle, XyTracks};
use exact_units::Nanos;

use crate::timing::ms;
use crate::xy_view::spread;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

const RATE_HZ: i64 = 192_000;
const PICTURES_HZ: i64 = 60;
/// 40 s.
const SAMPLES: i64 = RATE_HZ * 40;
const SIZE_PX: Vec2 = vec2(1200.0, 900.0);
/// Frames timed of each play.
const FRAMES: i64 = 300;
/// Against a light that never ends.
const FRAMES_MAX: usize = 2000;
/// The samples of the run read, and the most of a step.
const RUN_SAMPLES: usize = 1_000_000;
const STEP_ITEMS: u64 = 1 << 15;

/// A provider that copies the segments of a frame, as one with a GPU does.
#[derive(Default)]
struct Copies {
    taken: HashMap<u64, (u64, u64)>,
    room: Vec<BeamSegment>,
}

impl BeamProvider for Copies {
    fn kept(&self, beam: &Beam, _: Rect) -> BeamKept {
        if self.taken.get(&beam.id()) == Some(&(beam.version(), beam.added())) {
            BeamKept::Whole
        } else {
            BeamKept::Lost
        }
    }

    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<Shape> {
        self.taken.insert(frame.beam.id(), (frame.beam.version(), frame.beam.added()));
        self.room.clear();
        self.room.extend_from_slice(frame.beam.segments());
        std::hint::black_box(&self.room);
        None
    }

    fn glass(&mut self, _: &GlassFrame) -> Option<Shape> {
        None
    }
}

fn tick(sample: i64) -> Tick {
    Tick(sample * 1_000_000_000 / RATE_HZ)
}

/// Eight planets on their ways about a sun, each a small circle the beam runs once a picture.
fn film() -> Res<XyPath> {
    let mut p = XyPath::new(false);
    let picture = RATE_HZ / PICTURES_HZ;
    for i in 0..SAMPLES {
        let (at, planet) = ((i % picture) as f64 / picture as f64 * 8.0, i % picture * 8 / picture);
        let year = i as f64 / RATE_HZ as f64 / (planet + 1) as f64;
        let turn = at.fract() * core::f64::consts::TAU;
        let far = (planet + 1) as f64;
        p.push(tick(i), year.cos() * far + turn.cos() * 0.3, year.sin() * far + turn.sin() * 0.3, None)?;
    }
    Ok(p)
}

/// A view of the film.
struct Host {
    egui: egui::Context,
    ctx: ViewContext,
    view: XyView,
    beams: Copies,
}

impl Host {
    fn new(film: &XyLayer, look: XyLook) -> Res<Self> {
        let clock = eventfull_samples::ns_clock()?;
        let ctx = ViewContext::new(clock.key());
        let mut view = XyView::new(&ctx, &clock);
        view.set_look(look);
        view.set_path(Some(film.clone()));
        Ok(Self {
            egui: egui::Context::default(),
            ctx,
            view,
            beams: Copies::default(),
        })
    }

    /// One frame at 60 a second; what the paths took on the UI thread.
    fn frame(&mut self) -> Duration {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), SIZE_PX);
        let input = egui::RawInput {
            screen_rect: Some(rect),
            predicted_dt: 1.0 / 60.0,
            ..egui::RawInput::default()
        };
        let Self { egui, view, beams, .. } = self;
        let mut out = egui.run_ui(input, |ui| {
            if theme::install_fonts(ui.ctx()) {
                view.show(ui, rect, (&Theme::of(Mode::Dark), Some(beams)), None);
            }
        });
        out.textures_delta.clear();
        self.view.cost().took
    }

    /// Frames until nothing is left to draw.
    fn whole(&mut self) -> Res<Vec<Duration>> {
        let mut took = Vec::new();
        while took.len() < FRAMES_MAX {
            took.push(self.frame());
            if took.len() > 3 && self.view.cost().unfinished == 0 {
                return Ok(took);
            }
        }
        Err("the light never ends".into())
    }
}

/// The light that glows as long as `glow`, for ever without one.
fn phosphor(glow: Option<Nanos<u64>>) -> XyLook {
    XyLook { style: XyStyle::Phosphor, persistence: glow, ..XyLook::default() }
}

/// [FRAMES] frames whose playhead `at` puts at a sample; a line.
fn play(name: &str, film: &XyLayer, look: XyLook, at: impl Fn(i64) -> i64) -> Res<String> {
    let mut host = Host::new(film, look)?;
    let put = |host: &Host, k| host.ctx.update(|s| s.cursor = Some(tick(at(k))));
    put(&host, 0)?;
    host.whole()?;
    let (mut took, mut lit, mut unfinished) = (Vec::new(), 0, 0);
    for k in 1..=FRAMES {
        put(&host, k)?;
        took.push(host.frame());
        lit += host.view.cost().lit;
        unfinished += usize::from(host.view.cost().unfinished > 0);
    }
    let lit = lit / took.len();
    let (median, p95, slowest) = spread(&mut took);
    Ok(format!(
        "{name:<34} {lit:>8} {:>8.2} {:>8.2} {:>8.2} {unfinished:>10}",
        ms(median),
        ms(p95),
        ms(slowest)
    ))
}

/// The film drawn whole as `look`; a line.
fn whole(name: &str, film: &XyLayer, look: XyLook) -> Res<String> {
    let mut host = Host::new(film, look)?;
    let mut took = host.whole()?;
    let (frames, all) = (took.len(), took.iter().sum::<Duration>());
    let (median, p95, slowest) = spread(&mut took);
    Ok(format!(
        "{name:<34} {frames:>8} {:>8.2} {:>8.2} {:>8.2} {:>10.0}",
        ms(median),
        ms(p95),
        ms(slowest),
        ms(all)
    ))
}

/// The steps a run is read in; a line.
fn read() -> Res<String> {
    let pose = PoseStore::new(1, RUN_SAMPLES)?;
    let [x, y, _] = pose.tracks.map(XyChannel::of);
    let held = pose.store.read_run(pose.current())?;
    let mut read = XyRead::new(XyTracks { x, y, heading: None }, eventfull_samples::ns_clock()?.key());
    let (mut path, mut took) = (XyPath::new(false), Vec::new());
    loop {
        let start = Instant::now();
        let step = read.read_step(XyRuns::of(&held), &mut path, STEP_ITEMS)?;
        took.push(start.elapsed());
        if step.left == 0 {
            break;
        }
    }
    let steps = took.len();
    let (median, _, slowest) = spread(&mut took);
    Ok(format!(
        "read, {STEP_ITEMS} points a step: {steps} steps, {:.1} ms each, {:.1} ms the slowest",
        ms(median),
        ms(slowest)
    ))
}

/// Runs every case and prints its line.
pub(crate) fn run() -> Res<()> {
    let start = Instant::now();
    let film = XyLayer { name: "film".to_owned(), path: Arc::new(film()?) };
    println!("== xy film: {} samples made in {:.0} ms", film.path.len(), ms(start.elapsed()));
    let picture = RATE_HZ / PICTURES_HZ;
    let head = |what: [&str; 3]| format!("{:<34} {:>8} {:>8} {:>8} {:>8} {:>10}", what[0], what[1], "ms", "p95", "slowest", what[2]);
    println!("{}", head(["60 frames a second", "strokes", "unfinished"]));
    let from = SAMPLES / 2;
    for glow in [20, 1000, 10_000] {
        println!(
            "{}",
            play(&format!("play, {glow} ms glow"), &film, phosphor(Some(Nanos::new(glow * 1_000_000))), |k| from
                + k * picture)?
        );
    }
    println!(
        "{}",
        play("backwards, 20 ms glow", &film, phosphor(Some(Nanos::new(20_000_000))), |k| from - k * picture)?
    );
    println!(
        "{}",
        play("backwards, 10 000 ms glow", &film, phosphor(Some(Nanos::new(10_000_000_000))), |k| from
            - k * picture)?
    );
    println!(
        "{}",
        play("a jump a frame, 20 ms glow", &film, phosphor(Some(Nanos::new(20_000_000))), |k| k * 7919 * picture
            % SAMPLES)?
    );
    println!("{}", head(["the whole path", "frames", "together"]));
    println!("{}", whole("light for ever", &film, phosphor(None))?);
    println!("{}", whole("lines", &film, XyLook::default())?);
    println!("{}", read()?);
    Ok(())
}
