//! Layers of a module over a chart of the app, which stays readable and keeps its own clicks.

use eventfull_chart_api::{
    Boxes, Checked, CountedOwned, Data, DrawnOwned, Ground, LayerOwned, MarkOwned, Offered, On, OnOwned, Rule, Scale, ShadesOwned, What,
    Why,
};
use eventfull_chart_draw::{DrawError, Drawn, Grounds, Origin};
use eventfull_chart_trial::{axis, layer, offered, overlay, series, under};
use ve_chart::{Canvas, Layout, Words};

use crate::Known;

const SIZE: [f32; 2] = [640.0, 760.0];

const fn even(start: f64, step: f64, rows: u32) -> Data {
    Data::Even { start, step, rows }
}

/// The overlay of the trial with other layers over its first pane.
fn with(layers: Vec<LayerOwned>) -> (Checked, Drawn) {
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    overlay.over[0].layers = layers;
    let checked = sent.take(&offered(true), &Known).expect("the overlay of the test is drawn");
    let drawn = eventfull_chart_draw::overlay(&checked, &under()).expect("the overlay of the test is drawn");
    (checked, drawn)
}

/// The values at the ends of the first pane, across and up.
fn ends(drawn: &Drawn) -> [[f64; 2]; 3] {
    let words = Words::default();
    let mut layout = Layout::new();
    let scene = drawn.lay_out(&mut layout, &Canvas::new(SIZE, &words)).expect("the overlay of the test is drawn");
    let ve_chart::Place::Xy { x, y, right: Some(right) } = &scene.panes()[0].place else {
        panic!("two axes")
    };
    [x, y, right].map(|axis| [axis.span().lo(), axis.span().hi()])
}

fn quiet(mark: MarkOwned) -> LayerOwned {
    layer("far", mark, eventfull_chart_api::Role::Quiet)
}

#[test]
fn nothing_a_module_adds_moves_an_axis_of_the_app() {
    let (_, plain) = with(Vec::new());
    let words = Words::default();
    let mut layout = Layout::new();
    let alone = layout.update(&under(), &Canvas::new(SIZE, &words)).unwrap();
    let ve_chart::Place::Xy { x, y, right: Some(right) } = &alone.panes()[0].place else {
        panic!("two axes")
    };
    let app = [x, y, right].map(|axis| [axis.span().lo(), axis.span().hi()]);
    assert_eq!(ends(&plain), app);
    let far = [
        MarkOwned::Points(series(even(1e6, 0.0, 1), even(1_000.0, 0.0, 1))),
        MarkOwned::Rule(Rule::Y(1e6)),
        MarkOwned::Area(series(even(0.0, 1.0, 9), even(-5.0, 1.0, 9))),
    ];
    for mark in far {
        let what = format!("{mark:?}");
        for side in [eventfull_chart_api::Side::Left, eventfull_chart_api::Side::Right] {
            let layer = LayerOwned { side, ..quiet(mark.clone()) };
            assert_eq!(ends(&with(vec![layer]).1), app, "{what}");
        }
    }
}

#[test]
fn an_axis_without_data_of_the_app_goes_over_that_of_the_module() {
    let mut chart = under();
    chart.panes[0].layers.pop();
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    let line = MarkOwned::Line(series(even(1.0, 1.0, 3), even(100.0, 4.0, 3)));
    overlay.over[0].layers = vec![LayerOwned { side: eventfull_chart_api::Side::Right, ..quiet(line) }];
    let checked = sent.take(&offered(true), &Known).unwrap();
    let [_, _, right] = ends(&eventfull_chart_draw::overlay(&checked, &chart).unwrap());
    assert!(right[0] <= 100.0 && right[1] >= 108.0 && right[0] > 50.0, "{right:?}");
}

#[test]
fn the_radius_of_the_app_stays_too() {
    use ve_chart as ve;
    let column = |start, step| ve::Column::Even { start, step, len: 5 };
    let line = ve::Series::new(column(0.0, 45.0), column(1.0, 1.0)).unwrap();
    let line = ve::Layer::new("gain", ve::Mark::Line(line), ve::Look::series(0));
    let polar = ve::Polar::new(ve::AngleUnit::Degrees, ve::Zero::Up, ve::Axis::new("Gain", "dB"));
    let chart = ve::Chart::new([ve::Pane::new(polar, [line])]);
    let grounds = Grounds::of(&chart);
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    let On::Polar { angle, zero, .. } = &grounds.list()[0].on else {
        panic!("a polar plane")
    };
    let radius = CountedOwned { unit: "dB".to_owned(), scale: Scale::Linear, names: 0 };
    overlay.over.truncate(1);
    overlay.over[0].on = OnOwned::Polar { angle: *angle, zero: *zero, radius };
    overlay.over[0].layers = vec![quiet(MarkOwned::Points(series(even(1.0, 0.0, 1), even(900.0, 0.0, 1))))];
    let checked = sent.take(&Offered { grounds: grounds.list(), ..offered(true) }, &Known).unwrap();
    let drawn = eventfull_chart_draw::overlay(&checked, &chart).unwrap();
    let out = |chart: &ve::Chart| {
        let words = Words::default();
        let mut layout = Layout::new();
        let scene = layout.update(chart, &Canvas::new(SIZE, &words)).unwrap();
        let ve::Place::Polar { out, .. } = &scene.panes()[0].place else {
            panic!("a polar plane")
        };
        [out.span().lo(), out.span().hi()]
    };
    assert_eq!(out(drawn.chart()), out(&chart));
}

/// Marks that go over the whole pane.
fn covers() -> Vec<LayerOwned> {
    let boxes = Boxes {
        from_x: even(-1e3, 0.0, 1),
        from_y: even(-1e3, 0.0, 1),
        to_x: even(1e3, 0.0, 1),
        to_y: even(1e3, 0.0, 1),
    };
    let sticks = MarkOwned::Sticks(series(even(0.0, 0.01, 1_001), even(3.6, 0.0, 1_001)));
    let points = MarkOwned::Points(series(even(0.0, 0.01, 1_001), even(3.1, 0.0004, 1_001)));
    let mut shaded = quiet(points.clone());
    shaded.shades = Some(ShadesOwned { values: even(1.0, 1.0, 1_001), heat: axis("Heat", "K") });
    vec![quiet(MarkOwned::Boxes(boxes)), quiet(sticks), quiet(points), shaded]
}

#[test]
fn whatever_covers_the_pane_lies_under_the_lines_of_the_app_and_takes_no_hit_from_them() {
    let (_, drawn) = with(covers());
    let names: Vec<_> = drawn.chart().panes[0].layers.iter().map(|layer| layer.name.as_str()).collect();
    assert_eq!(names[4..], ["supply", "load"]);
    let words = Words::default();
    let mut layout = Layout::new();
    let scene = drawn.lay_out(&mut layout, &Canvas::new(SIZE, &words)).unwrap();
    for step in 0..=100 {
        // beside the points of the app's line "load" on the axis at the right
        let x = f64::from(step) * 0.1;
        let at = scene.panes()[0].place.px(ve_chart::Side::Right, [x, 0.2 + 0.004 * f64::from(step)]).unwrap();
        let (hit, origin) = drawn.hit(scene, at.map(|v| v as f32 + 1.5), 6.0).unwrap();
        let Origin::App { pane: 0, layer, row: Some(_) } = origin else {
            panic!("{origin:?} at {x}")
        };
        assert_eq!(drawn.chart().panes[0].layers[hit.layer].name, ["supply", "load"][layer]);
    }
}

#[test]
fn over_an_area_of_the_app_a_line_is_seen_and_a_box_is_not() {
    let mut chart = under();
    let ve_chart::Mark::Line(volts) = chart.panes[0].layers[0].mark.clone() else {
        panic!("a line")
    };
    chart.panes[0].layers[0].mark = ve_chart::Mark::Area(volts);
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    let mut cover = covers();
    cover[0].name = "box".to_owned();
    overlay.over[0].layers = cover;
    let checked = sent.take(&offered(true), &Known).unwrap();
    let drawn = eventfull_chart_draw::overlay(&checked, &chart).unwrap();
    let names: Vec<_> = drawn.chart().panes[0].layers.iter().map(|layer| layer.name.as_str()).collect();
    assert_eq!(names, ["box", "far", "supply", "far", "far", "load"]);
}

#[test]
fn a_layer_for_other_names_or_another_scale_is_not_drawn() {
    use ve_chart as ve;
    let named = |names: [&str; 2]| {
        let xy = ve::Xy::new(ve::Axis::of_names("Party", names), ve::Axis::new("Time", "s"));
        ve::Chart::new([ve::Pane::new(xy, [])])
    };
    let chart = named(["host", "motor"]);
    let grounds = Grounds::of(&chart);
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    overlay.over.truncate(1);
    overlay.over[0].on = OnOwned::Xy {
        x: CountedOwned {
            unit: String::new(),
            scale: Scale::Names,
            names: eventfull_chart_api::names_key(["host", "motor"]),
        },
        y: CountedOwned { unit: "s".to_owned(), scale: Scale::Linear, names: 0 },
        right: None,
    };
    overlay.over[0].layers = vec![quiet(MarkOwned::Rule(Rule::X(0.0)))];
    let checked = sent.take(&Offered { grounds: grounds.list(), ..offered(true) }, &Known).unwrap();
    let drawn = |chart: &ve::Chart| eventfull_chart_draw::overlay(&checked, chart).map(|_| ());
    let other = Err(DrawError::Ground { pane: 0 });
    assert_eq!(drawn(&chart), Ok(()));
    assert_eq!(drawn(&named(["motor", "host"])), other);
    let mut log = chart.clone();
    let ve::Plane::Xy(xy) = &mut log.panes[0].plane else {
        panic!("two axes")
    };
    xy.y = ve::AxisOf::Own(Box::new(ve::Axis::new("Time", "s").scale(ve::Scale::Log)));
    assert_eq!(drawn(&log), other);
}

#[test]
fn colours_do_not_go_over_colours() {
    let mut shaded = quiet(MarkOwned::Points(series(even(1.0, 1.0, 3), even(3.2, 0.0, 3))));
    shaded.shades = Some(ShadesOwned { values: even(1.0, 1.0, 3), heat: axis("Heat", "K") });
    let (checked, drawn) = with(vec![shaded]);
    let over_colours = eventfull_chart_draw::overlay(&checked, drawn.chart()).unwrap_err();
    assert_eq!(over_colours, DrawError::Ground { pane: 0 });

    let grounds: Vec<Ground<'_>> = Grounds::of(drawn.chart()).list().to_vec();
    assert!(grounds[0].has_colours && !grounds[1].has_colours);
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    overlay.over[0].layers.clone_from(&checked.layers(0).to_vec());
    let refused = sent.take(&Offered { grounds: &grounds, ..offered(true) }, &Known).unwrap_err();
    assert_eq!(refused.why, Why::Unfit(What::Shade));
}

#[test]
fn an_overlay_lies_over_nothing_but_its_ground() {
    let checked = overlay().take(&offered(true), &Known).unwrap();
    let drawn = |chart: &ve_chart::Chart| eventfull_chart_draw::overlay(&checked, chart).map(|_| ());
    assert_eq!(Grounds::of(&under()).list(), offered(true).grounds);
    assert_eq!(drawn(&under()), Ok(()));
    let mut fewer = under();
    fewer.panes.remove(1);
    let why = drawn(&fewer).unwrap_err();
    assert_eq!(why.to_string(), "pane 2 of the chart is not the one it was drawn for");
    let mut ohms = under();
    ohms.panes[1].plane = ve_chart::Smith::in_ohms(75.0).into();
    assert_eq!(drawn(&ohms), Err(DrawError::Ground { pane: 1 }));
    let mut triangle = under();
    triangle.panes[1].plane = ve_chart::Triangle::new(["a", "b", "c"], 1.0).into();
    assert_eq!(drawn(&triangle), Err(DrawError::Ground { pane: 1 }));
    assert_eq!(eventfull_chart_draw::chart(&checked).unwrap_err(), DrawError::Other);
}

#[test]
fn an_overlay_must_mean_the_scale_of_its_ground_too() {
    let mut sent = overlay();
    let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn else {
        panic!("an overlay")
    };
    let counted = |unit: &str, scale| CountedOwned { unit: unit.to_owned(), scale, names: 0 };
    overlay.over[0].on = OnOwned::Xy {
        x: counted("s", Scale::Linear),
        y: counted("V", Scale::Linear),
        right: Some(counted("A", Scale::Linear)),
    };
    let refused = sent.take(&offered(true), &Known).unwrap_err();
    assert_eq!(refused.why, Why::Unfit(What::Unit));
    assert!(matches!(offered(true).grounds[0].on, On::Xy { .. }));
}
