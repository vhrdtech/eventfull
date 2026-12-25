//! A grid track being written, followed live (CORE-178): its heat-map lane draws each batch the producer writes,
//! sealed or not, without a reopen, the way a recording's lane grows. A grid track of several layers draws each over
//! its own ticks (TL-255).

use egui::{Rect, vec2};
use egui_kittest::Harness;
use eventfull_samples::grid::LayeredGrid;
use eventfull_samples::sound::{SOUND_FROM, SOUND_RATE_HZ, SOUND_SAMPLES, SoundSpectrogram};
use eventfull_samples::status::GrowingGrid;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::heatmap::{DB_SPAN_NO_FLOOR, LevelRange};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const WIDTH: f32 = 720.0;
const HIGH: f32 = 280.0;

struct S<G> {
    grid: G,
    /// The store the timeline shows: the grid's own, or one reading its file as another process would.
    shown: std::sync::Arc<eventfull_store::Store>,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

/// A timeline over the grid's 0.4 s.
fn harness(grid: GrowingGrid, apart: bool) -> Harness<'static, S<GrowingGrid>> {
    let shown = if apart {
        let options = eventfull_store::StoreOptions::deterministic();
        std::sync::Arc::new(eventfull_store::Store::open_read(&grid.path(), options, eventfull_store::Follow::OnRefresh).expect("read"))
    } else {
        std::sync::Arc::clone(&grid.store)
    };
    harness_over(grid, shown, 0.4)
}

/// A timeline over store `shown` from tick 0 for `seconds`, holding `grid`.
fn harness_over<G: 'static>(grid: G, shown: std::sync::Arc<eventfull_store::Store>, seconds: f64) -> Harness<'static, S<G>> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(seconds)).expect("window");
    let s = S {
        grid,
        shown,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("grid"),
    };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S<G>| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.shown), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "grid",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick((seconds * 1e9) as i64)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
        },
        s,
    )
}

fn settle<G>(h: &mut Harness<'_, S<G>>) {
    for _ in 0..40 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// The heat-map lane's columns with a level in any row: how far along it is drawn.
fn drawn(h: &Harness<'_, S<GrowingGrid>>) -> usize {
    drawn_columns(h, h.state().grid.track).0.len()
}

/// The columns of `track`'s heat-map lane with a level in any row, and its columns.
fn drawn_columns<G>(h: &Harness<'_, S<G>>, track: eventfull_core::TrackId) -> (Vec<usize>, usize) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Heatmap(l)) = t.body(track) else {
        panic!("a heat-map lane")
    };
    let drawn = (0..l.columns)
        .filter(|c| (0..l.rows).any(|r| l.levels.get(r * l.columns + c).is_some_and(|v| !v.is_nan())))
        .collect();
    (drawn, l.columns)
}

/// Two spectrograms on one track, each a layer over its recording's ticks, draw on one lane: the first over its 6 s,
/// nothing between, the second over its 6 s from 8 s.
#[test]
fn a_grid_of_two_layers_draws_both_on_one_lane() {
    two_blocks(LayeredGrid::new(3).expect("sample"));
}

/// So too where the second spectrogram's run counts a file's own clock, placed at 8 s by a manual map (TL-263): it
/// draws where the map places it, not over the first at its own tick 0.
#[test]
fn a_grid_layer_on_another_clock_draws_at_its_mapped_place() {
    two_blocks(LayeredGrid::placed(3).expect("sample"));
}

/// Checks that `grid`'s lane draws two blocks of 6 s each, apart.
fn two_blocks(grid: LayeredGrid) {
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, 14.0);
    settle(&mut h);
    let (drawn, _) = drawn_columns(&h, track);
    // the drawn columns' blocks, each from its first to past its last
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for c in drawn {
        match blocks.last_mut() {
            Some(b) if b.1 == c => b.1 = c + 1,
            _ => blocks.push((c, c + 1)),
        }
    }
    let [first, second] = blocks.as_slice() else {
        panic!("two spectrograms apart: {blocks:?}")
    };
    let width = |b: &(usize, usize)| (b.1 - b.0) as f64;
    assert!((width(first) / width(second) - 1.0).abs() < 0.05, "6 s each: {blocks:?}");
    // the idle stretch between them may fold, so only its being there is checked
    assert!(second.0 > first.1, "a gap between: {blocks:?}");
}

/// Each batch written, none sealed, draws further along the lane, frame after frame, to the input's end.
#[test]
fn a_growing_grid_draws_each_batch_as_it_is_written() {
    grows(false);
}

/// So too in a store reading the writer's file, as another process would.
#[test]
#[ignore = "CORE-132: a store open to read follows no series track of a run being written, a grid's neither"]
fn a_growing_grid_draws_each_batch_in_a_store_reading_its_file() {
    grows(true);
}

/// Grows the grid a batch at a time to its input's end, the timeline over the grid's store or, `apart`, over one
/// reading its file, which needs each batch sealed; checks that each batch draws further.
fn grows(apart: bool) {
    let mut grid = GrowingGrid::new().expect("sample");
    if apart {
        grid.seal().expect("the first batch sealed");
    }
    let mut h = harness(grid, apart);
    settle(&mut h);
    let mut seen = vec![drawn(&h)];
    assert!(seen[0] > 0, "the first batch drawn, apart {apart}");
    loop {
        let more = h.state_mut().grid.grow().expect("a batch");
        if apart {
            h.state_mut().grid.seal().expect("sealed");
            h.state().shown.refresh().expect("read on");
        }
        settle(&mut h);
        seen.push(drawn(&h));
        if !more {
            break;
        }
    }
    assert!(seen.len() >= 4, "several batches, apart {apart}: {seen:?}");
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "drawn further at each batch, apart {apart}: {seen:?}");
}

/// The columns of `track`'s heat-map lane: rows with a level in each, the lane's rows, its range.
fn rows_drawn<G>(h: &Harness<'_, S<G>>, track: eventfull_core::TrackId) -> (Vec<usize>, usize, LevelRange) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Heatmap(l)) = t.body(track) else {
        panic!("a heat-map lane")
    };
    let rows_at = |c: usize| (0..l.rows).filter(|r| l.levels.get(r * l.columns + c).is_some_and(|v| !v.is_nan())).count();
    ((0..l.columns).map(rows_at).collect(), l.rows, l.range)
}

/// Seconds a timeline over a [SoundSpectrogram] spans: its whole sound, from 2 s to 47.3 s, as an app shows a file.
const SOUND_WINDOW_S: f64 = 50.0;

/// A spectrogram whose computed part is digital silence so far, every level below range, reads a range below 0 dB:
/// not the sentinel of no power, -3277.8 to -3276.8 dB, which drew a pale block.
#[test]
fn a_spectrogram_of_silence_so_far_reads_a_range_below_0_db() {
    let grid = SoundSpectrogram::new().expect("sample");
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, SOUND_WINDOW_S);
    for _ in 0..4 {
        h.step();
        let (drawn, _, range) = rows_drawn(&h, track);
        assert!(drawn.iter().any(|n| *n > 0), "the first batch drawn");
        assert!(range.lo >= -2.0 * DB_SPAN_NO_FLOOR && range.hi <= 0.0, "a range below 0 dB: {range:?}");
    }
}

/// Each batch written while the spectrogram is computed keeps the rows drawn before: a column drawn in every row stays
/// so, its rows not read again from the bottom at each batch, which drew a staircase of empty tiles.
#[test]
fn a_spectrogram_being_computed_keeps_the_rows_it_drew() {
    let grid = SoundSpectrogram::new().expect("sample");
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, SOUND_WINDOW_S);
    let mut whole: Vec<bool> = Vec::new();
    for frame in 0..48 {
        if frame % 2 == 1 && !h.state_mut().grid.grow().expect("a batch") {
            break;
        }
        h.step();
        let (drawn, rows, _) = rows_drawn(&h, track);
        whole.resize(drawn.len(), false);
        let lost: Vec<usize> = (0..drawn.len()).filter(|c| whole[*c] && drawn[*c] < rows).collect();
        assert!(lost.is_empty(), "frame {frame}: columns drawn in every row before lost rows: {lost:?}");
        for (w, n) in whole.iter_mut().zip(&drawn) {
            *w |= *n == rows;
        }
    }
    assert!(whole.iter().filter(|w| **w).count() > 200, "most of the sound drawn whole");
}

/// A finished spectrogram, its project file still open, draws every row to the sound's end: not the summaries' alone,
/// whose last block the file holds only once closed, which left the top right corner empty.
#[test]
fn a_finished_spectrogram_draws_every_row_to_its_end() {
    let grid = SoundSpectrogram::new().expect("sample");
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, SOUND_WINDOW_S);
    h.step();
    h.state_mut().grid.finish().expect("finished");
    settle(&mut h);
    let (drawn, rows, _) = rows_drawn(&h, track);
    let end_s = SOUND_FROM.0 as f64 / 1e9 + SOUND_SAMPLES as f64 / f64::from(SOUND_RATE_HZ);
    // the columns of the sound, less one at each end that may be cut
    let from = (SOUND_FROM.0 as f64 / 1e9 / SOUND_WINDOW_S * drawn.len() as f64).ceil() as usize + 1;
    let to = (end_s / SOUND_WINDOW_S * drawn.len() as f64).floor() as usize - 1;
    let short: Vec<(usize, usize)> = (from..to).filter(|c| drawn[*c] < rows).map(|c| (c, drawn[c])).collect();
    assert!(short.is_empty(), "every row of columns {from}..{to}, of {rows}: {short:?}");
}

/// Each batch written draws its new columns in every row in the frame that first shows them: not its low rows first,
/// the rest growing upward over the next frames as the lane read the tail a band of tiles at a time.
#[test]
fn a_spectrogram_being_computed_draws_each_new_column_whole() {
    let grid = SoundSpectrogram::new().expect("sample");
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, SOUND_WINDOW_S);
    settle(&mut h);
    let mut before = rows_drawn(&h, track).0;
    let mut batches = 0;
    while h.state_mut().grid.grow().expect("a batch") {
        h.step();
        let (drawn, rows, _) = rows_drawn(&h, track);
        let short: Vec<(usize, usize)> = (0..drawn.len())
            .filter(|c| before[*c] == 0 && (1..rows).contains(&drawn[*c]))
            .map(|c| (c, drawn[c]))
            .collect();
        assert!(short.is_empty(), "batch {batches}: new columns drawn in some of {rows} rows: {short:?}");
        before = drawn;
        batches += 1;
    }
    assert!(batches >= 4, "several batches: {batches}");
}

/// A spectrogram computed four batches a frame, an analysis job catching up, fills a column at a time: each frame
/// draws a column in every row or in none, not a band of low rows across the sound first (TL-231).
#[test]
fn a_spectrogram_catching_up_fills_whole_columns() {
    let grid = SoundSpectrogram::new().expect("sample");
    let (store, track) = (std::sync::Arc::clone(&grid.store), grid.track);
    let mut h = harness_over(grid, store, SOUND_WINDOW_S);
    let mut computed = false;
    let mut pending = 0;
    for frame in 0..100 {
        for _ in 0..4 {
            computed = computed || !h.state_mut().grid.grow().expect("a batch");
        }
        h.step();
        let (drawn, rows, _) = rows_drawn(&h, track);
        let short: Vec<(usize, usize)> = (0..drawn.len()).filter(|c| (1..rows).contains(&drawn[*c])).map(|c| (c, drawn[c])).collect();
        assert!(short.is_empty(), "frame {frame}: columns drawn in some of {rows} rows: {short:?}");
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Heatmap(l)) = t.body(track) else {
            panic!("a heat-map lane")
        };
        if l.pending {
            pending += 1;
        } else if computed {
            assert!(pending >= 2, "the fill spans several frames: {pending}");
            return;
        }
    }
    panic!("the lane is whole within 100 frames");
}
