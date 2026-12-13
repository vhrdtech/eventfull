//! A series lane over complex samples (TL-82): ww_tape's RF capture (example_rf), its I and Q drawn as two values.

use std::sync::OnceLock;

use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceBytes, ReadMode};
use eventfull_time::{AxisAnchor, Clock, FloatSecs, Tick};
use eventfull_view::series::{self, Channels, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use example_capture::rf::Rf;

const PANEL_PX: f64 = 1000.0;

struct Capture {
    chain: ChainReader<PieceBytes>,
    clock: Clock,
    track: SeriesTrack,
    /// I and Q of every sample, interleaved.
    raw: Vec<i16>,
}

fn capture() -> &'static Capture {
    static CAPTURE: OnceLock<Capture> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let captured = example_rf::record(&Rf::scaled(1000).expect("a scaled capture")).expect("recorded");
        let chain = ChainReader::from_bytes(vec![captured.bytes], ReadMode::Prefix).expect("open");
        let clock = chain
            .described()
            .clocks
            .values()
            .find(|c| c.key().0 == example_capture::rf::clock().key.get())
            .cloned()
            .expect("the RF clock");
        let id = chain
            .described()
            .tracks
            .values()
            .find(|t| t.key == example_capture::rf::iq_key())
            .map(track_def_id)
            .expect("the track iq");
        let track = SeriesTrack::open(&chain, id).expect("a complex track opens");
        let read = chain.samples::<i16>(id, None).expect("samples");
        assert_eq!(read.stopped, None);
        let raw = read.runs.into_iter().flat_map(|r| r.values).collect();
        Capture { chain, clock, track, raw }
    })
}

fn layout_lane(c: &Capture, start_s: f64, span_s: f64, channels: Channels) -> SeriesLane {
    let w = Window::new(AxisAnchor::new(c.clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    let axis = TimeAxis::new(&c.clock, w, Viewport::new(PANEL_PX).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &axis,
        clock: &c.clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 120.0,
        channels,
        unit: "".into(),
        names: &[],
        value: &ValueAxisState::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(&c.chain, &c.track, &input).expect("a lane")
}

#[test]
fn a_complex_channel_draws_i_and_q_apart() {
    let c = capture();
    assert_eq!(c.track.channels(), 2, "one channel, I and Q");
    let r = layout_lane(c, 0.0, 60.0, Channels::Auto);
    let names: Vec<_> = r.lanes.iter().map(|l| r.name(l)).collect();
    assert_eq!(names, [Some("I"), Some("Q")]);
    assert!(r.level.is_some(), "the minute reads summaries");
    for part in 0..2 {
        let columns: Vec<_> = r.envelopes.iter().filter(|e| e.channel == part).flat_map(|e| r.columns_of(e).iter()).collect();
        assert!(!columns.is_empty(), "part {part} is drawn");
        let drawn = columns
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), k| (lo.min(k.min), hi.max(k.max)));
        let values = c.raw.iter().skip(part).step_by(2).map(|&v| f64::from(v));
        let written = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert_eq!(drawn, written, "part {part}: the envelope spans the samples written");
    }
}

#[test]
fn zoomed_in_a_complex_channel_draws_its_samples() {
    let c = capture();
    let r = layout_lane(c, 7.3, 0.001, Channels::Overlay);
    assert_eq!(r.level, None);
    assert_eq!(r.traces.len(), 2, "a trace each for I and Q");
    for t in &r.traces {
        let points = r.points_of(t);
        assert!(points.len() > 10, "{} points", points.len());
        for p in points {
            let i = usize::try_from(p.index).expect("an index") * 2 + t.channel;
            assert_eq!(Some(p.value), c.raw.get(i).copied().map(f64::from), "sample {} part {}", p.index, t.channel);
        }
    }
}
