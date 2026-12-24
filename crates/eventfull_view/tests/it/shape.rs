//! Selections drawn as shapes over the lanes: a rectangle, a lasso and a free stroke cut into lane pieces (TL-207).

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::Selection;
use eventfull_view::shape::{Across, Band, PATH_POINTS_MAX, SelectTool, ShapeKind, ShapePath, clip_to_rect, contains, meets_rect};

/// Two lanes: track 1 from 0 to 40 points across, track 2 from 50 to 90.
fn bands() -> [Band; 2] {
    [
        Band { track: TrackId(1), across: (0.0, 40.0) },
        Band { track: TrackId(2), across: (50.0, 90.0) },
    ]
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

#[test]
fn a_rectangle_over_two_lanes_is_a_piece_on_each_with_its_part_across() {
    let mut path = ShapePath::new(ShapeKind::Rect, Tick(100), 10.0);
    path.to(Tick(150), 30.0);
    path.to(Tick(200), 70.0);
    let shape = path.shape(bands()).expect("a rectangle over both lanes");
    assert_eq!(shape.kind(), ShapeKind::Rect);
    assert_eq!(shape.pieces().len(), 2, "one piece per lane");
    let [a, b] = shape.pieces() else { panic!("two pieces") };
    assert_eq!(
        (a.track, a.span),
        (TrackId(1), span(100, 200)),
        "the rectangle's second corner moved to its last point"
    );
    assert_eq!(a.across, Across::Lane(0.25, 1.0), "from 10 to the lane's end");
    assert_eq!((b.track, b.span), (TrackId(2), span(100, 200)));
    assert_eq!(b.across, Across::Lane(0.0, 0.5), "from the lane's start to 70");
    assert_eq!(a.outline.len(), 4);
    assert_eq!(shape.span(), span(100, 200));
    assert_eq!(shape.tracks(), [TrackId(1), TrackId(2)]);
}

#[test]
fn an_open_line_is_cut_into_a_run_each_time_it_enters_the_rectangle() {
    let line = [[-10.0, 5.0], [5.0, 5.0], [20.0, 5.0], [20.0, 8.0], [5.0, 8.0]];
    let runs = clip_to_rect(&line, false, [0.0, 0.0], [10.0, 10.0]);
    assert_eq!(runs, [vec![[0.0, 5.0], [5.0, 5.0], [10.0, 5.0]], vec![[10.0, 8.0], [5.0, 8.0]]]);
    assert!(clip_to_rect(&line, false, [30.0, 0.0], [40.0, 10.0]).is_empty(), "outside it: nothing");
}

#[test]
fn a_closed_outline_keeps_the_part_inside_the_rectangle() {
    let square = [[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]];
    let parts = clip_to_rect(&square, true, [0.0, 0.0], [10.0, 10.0]);
    let [part] = parts.as_slice() else { panic!("one part: {parts:?}") };
    assert!(part.iter().flatten().all(|v| (0.0..=5.0).contains(v)), "{part:?}");
    assert!(contains(part, [2.5, 2.5]) && !contains(part, [6.0, 6.0]));
    assert!(clip_to_rect(&square, true, [6.0, 6.0], [10.0, 10.0]).is_empty(), "beside it: nothing");
}

#[test]
fn a_rectangle_in_the_gap_between_lanes_is_no_shape() {
    let mut path = ShapePath::new(ShapeKind::Rect, Tick(0), 42.0);
    path.to(Tick(10), 48.0);
    assert_eq!(path.shape(bands()), None);
}

#[test]
fn a_lasso_clipped_to_a_lane_keeps_its_outline_inside_the_unit_square() {
    let mut path = ShapePath::new(ShapeKind::Lasso, Tick(0), 20.0);
    for (t, a) in [(50, 0.0), (100, 20.0), (50, 60.0)] {
        path.to(Tick(t), a);
    }
    let shape = path.shape(bands()).expect("a lasso");
    assert_eq!(shape.tracks(), [TrackId(1), TrackId(2)], "it reaches into the second lane");
    for p in shape.pieces() {
        assert!(p.outline.len() >= 3, "a closed piece");
        assert!(p.outline.iter().flatten().all(|v| (0.0..=1.0).contains(v)), "{:?}", p.outline);
    }
    let second = shape.pieces().get(1).expect("a piece on the second lane");
    let Across::Lane(a0, a1) = second.across else { panic!("fractions") };
    assert!(a0 == 0.0 && (a1 - 0.25).abs() < 1e-9, "from the lane's start to 60: {a0} {a1}");
}

#[test]
fn a_stroke_leaving_a_lane_and_coming_back_is_two_pieces() {
    let mut path = ShapePath::new(ShapeKind::Stroke, Tick(0), 20.0);
    path.to(Tick(10), 45.0);
    path.to(Tick(20), 20.0);
    let shape = path.shape(bands()).expect("a stroke");
    assert_eq!(shape.pieces().len(), 2, "out of the first lane and back");
    assert!(shape.pieces().iter().all(|p| p.track == TrackId(1)));
    assert_eq!(shape.tracks(), [TrackId(1)]);
    assert!(!ShapeKind::Stroke.closed());
}

#[test]
fn a_long_path_keeps_at_most_its_bound_of_points_and_its_last() {
    let mut path = ShapePath::new(ShapeKind::Stroke, Tick(0), 0.0);
    for k in 1..=3000_i32 {
        path.to(Tick(i64::from(k)), f64::from(k % 40));
    }
    let points: Vec<_> = path.points().collect();
    assert!(points.len() <= PATH_POINTS_MAX, "{}", points.len());
    assert_eq!(points.last(), Some(&(Tick(3000), 0.0)), "the last point stays");
}

#[test]
fn values_replace_fractions_on_a_series_lane_only() {
    let mut path = ShapePath::new(ShapeKind::Rect, Tick(0), 10.0);
    path.to(Tick(10), 70.0);
    let shape = path
        .shape(bands())
        .expect("a rectangle")
        .with_values(|t, (a, b)| (t == TrackId(2)).then_some((100.0 * (1.0 - a), 100.0 * (1.0 - b))));
    let across: Vec<Across> = shape.pieces().iter().map(|p| p.across).collect();
    assert_eq!(across, [Across::Lane(0.25, 1.0), Across::Values(100.0, 50.0)], "values on the series lane only");
}

#[test]
fn outlines_meet_boxes_inside_on_their_edges_and_around_them() {
    let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    assert!(contains(&square, [5.0, 5.0]));
    assert!(!contains(&square, [15.0, 5.0]));
    assert!(meets_rect(&square, true, [4.0, 4.0], [6.0, 6.0]), "a box inside");
    assert!(meets_rect(&square, true, [-5.0, -5.0], [20.0, 20.0]), "a box around it");
    assert!(meets_rect(&square, true, [8.0, 8.0], [12.0, 12.0]), "a box over its corner");
    assert!(!meets_rect(&square, true, [11.0, 0.0], [12.0, 10.0]), "a box beside it");
    let line = [[0.0, 0.0], [10.0, 10.0]];
    assert!(meets_rect(&line, false, [4.0, 4.0], [6.0, 6.0]), "crossed");
    assert!(!meets_rect(&line, false, [6.0, 0.0], [10.0, 3.0]), "missed");
    assert!(!meets_rect(&square[..3], false, [4.0, 6.0], [5.0, 7.0]), "an open line covers nothing inside");
}

#[test]
fn a_shaped_selection_keeps_its_range_for_hosts_and_a_range_change_lets_the_shape_go() {
    let mut path = ShapePath::new(ShapeKind::Rect, Tick(100), 10.0);
    path.to(Tick(200), 70.0);
    let shape = path.shape(bands()).expect("a rectangle");
    let s = Selection::shaped(shape.clone(), []);
    assert_eq!(s.range(), Some(span(100, 200)), "a host reading the range");
    assert_eq!(s.tracks(), Some(&[TrackId(1), TrackId(2)][..]));
    assert_eq!(s.shape(), Some(&shape));
    assert_eq!(s.with_items([]).shape(), Some(&shape), "items alone keep it");
    assert_eq!(s.with_range(span(0, 10)).shape(), None, "a new range lets it go");
    assert_eq!(SelectTool::default(), SelectTool::Range);
    assert_eq!(SelectTool::Range.kind(), None);
    assert!(
        SelectTool::ALL.iter().all(|t| eventfull_view::widget_key(t.key_id()).is_some()),
        "each tool has its key"
    );
}
