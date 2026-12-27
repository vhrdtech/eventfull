//! Numbers at the ends of what is allowed, on every scale: a picture or an error, and no panic.

use eventfull_chart_api::{
    AngleUnit, AxisOwned, Bars, Data, DecibelOf, Distribution, DrawnOwned, EPOCH_MAX, Grow, MarkOwned, PlaneOwned, Relation, Role, Scale,
    SecondOwned, Shown, TimeOrigin, VALUE_MAX, VALUE_MIN,
};
use eventfull_chart_draw::DrawError;
use eventfull_chart_trial::{Change as _, Sent, Sheet, axis, layer, offered, own, pack, series};
use eventfull_table_api::Region;
use ve_chart::{Canvas, ChartError, Layout, Palette, Words, describe, svg};

use crate::Known;

const SCALES: [Scale; 15] = [
    Scale::Linear,
    Scale::Log,
    Scale::Decibel(DecibelOf::Level),
    Scale::Decibel(DecibelOf::Power),
    Scale::Decibel(DecibelOf::Amplitude),
    Scale::Angle(AngleUnit::Degrees),
    Scale::Angle(AngleUnit::Radians),
    Scale::Angle(AngleUnit::Turns),
    Scale::Time(TimeOrigin::Start),
    Scale::Time(TimeOrigin::Calendar { epoch: EPOCH_MAX }),
    Scale::Time(TimeOrigin::Calendar { epoch: -EPOCH_MAX }),
    Scale::SquareRoot,
    Scale::Reciprocal,
    Scale::Probability(Distribution::Normal),
    Scale::Probability(Distribution::Weibull),
];

/// What came of a drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Came {
    Refused,
    /// An axis has no place or no room for its values, or one lies too far outside.
    NoPicture,
    Picture,
}

fn draw(sent: &Sent) -> Came {
    let Ok(checked) = sent.take(&offered(false), &Known) else {
        return Came::Refused;
    };
    let chart = eventfull_chart_draw::chart(&checked).expect("a checked drawing is a chart");
    let words = Words::default();
    let mut layout = Layout::new();
    let _ = describe(chart.chart());
    match chart.lay_out(&mut layout, &Canvas::new([500.0, 400.0], &words)) {
        Ok(scene) => {
            assert_ne!(svg(scene, &Palette::PAPER, "extremes"), "");
            Came::Picture
        }
        Err(DrawError::Layout(ChartError::NoRange { .. } | ChartError::NoRoom) | DrawError::Far) => Came::NoPicture,
        Err(other) => panic!("{other}"),
    }
}

/// `values` on both axes and as sizes of circles with colours.
fn everywhere(values: &[f64], as_axis: &dyn Fn(&str) -> AxisOwned) -> Came {
    let mut sheet = Sheet::default();
    let all = sheet.numbers(values.iter().copied());
    let line = layer("a", MarkOwned::Line(series(all, all)), Role::Series(0));
    let area = layer("b", MarkOwned::Area(series(all, all)), Role::Series(1));
    let sent = sheet.chart(Vec::new(), &[]);
    let mut pack = pack();
    let DrawnOwned::Chart(chart) = &mut pack.drawing.drawn else {
        panic!("a chart")
    };
    let PlaneOwned::Xy(xy) = &mut chart.panes[0].plane else {
        panic!("axes at a right angle")
    };
    (xy.x, xy.y, xy.square) = (own(as_axis("x")), own(as_axis("y")), false);
    let rows = values.len() as u32;
    let bars = Bars {
        edges: Data::Even { start: 0.0, step: 1.0, rows: rows + 1 },
        heights: all,
        base: Some(all),
        grow: Grow::Up,
    };
    chart.panes[0].layers = vec![line, area, layer("c", MarkOwned::Bars(bars), Role::Series(2))];
    draw(&Sent {
        drawing: eventfull_chart_api::DrawingOwned { columns: sent.drawing.columns, ..pack.drawing },
        columns: sent.columns,
    })
}

#[test]
fn values_at_the_ends_of_their_range_are_drawn_on_every_scale() {
    let ends = [
        vec![VALUE_MAX],
        vec![-VALUE_MAX, VALUE_MAX],
        vec![0.0, VALUE_MAX],
        vec![5e-324, 1e-300],
        vec![5e-324, VALUE_MAX],
        vec![-1e-320, 1e-320],
        vec![1e15, 1e15 + 0.125],
        vec![0.0],
        vec![1.0 - f64::EPSILON / 2.0, 0.5],
        vec![1e12, 1e13],
        vec![f64::from(f32::MAX), 3.0],
    ];
    let mut pictures = 0;
    for scale in SCALES {
        for values in &ends {
            println!("{scale:?} {values:?}");
            let came = everywhere(values, &|title| AxisOwned { scale, ..axis(title, "V") });
            assert_ne!(came, Came::Refused, "{scale:?} {values:?}");
            pictures += usize::from(came == Came::Picture);
        }
    }
    assert!(pictures > SCALES.len() * ends.len() / 2, "only {pictures} pictures");
}

#[test]
fn a_second_axis_with_any_relation_is_drawn() {
    let relations = [
        Relation::Linear { factor: VALUE_MAX, plus: VALUE_MAX },
        Relation::Linear { factor: VALUE_MIN, plus: VALUE_MAX },
        Relation::Linear { factor: -VALUE_MIN, plus: 0.0 },
        Relation::Reciprocal { over: VALUE_MAX, shift: 0.0, plus: 0.0 },
        Relation::Reciprocal { over: -VALUE_MIN, shift: -5.0, plus: 1.0 },
        Relation::Reciprocal { over: 1.0, shift: VALUE_MAX, plus: VALUE_MAX },
    ];
    for relation in relations {
        for scale in SCALES {
            for values in [
                [-VALUE_MAX, VALUE_MAX],
                [VALUE_MIN, VALUE_MIN * 3.0],
                [5e-324, 1e-320],
                [0.1, 0.9],
                [4.0, 6.0],
            ] {
                println!("{relation:?} {scale:?} {values:?}");
                let second = SecondOwned { title: "w".to_owned(), unit: "Hz".to_owned(), relation };
                let came = everywhere(&values, &|title| AxisOwned { scale, second: Some(second.clone()), ..axis(title, "") });
                assert_ne!(came, Came::Refused, "{relation:?} {scale:?} {values:?}");
            }
        }
    }
}

#[test]
fn a_fixed_range_and_folds_are_drawn_wherever_they_are() {
    let ranges = [
        [0.0, VALUE_MIN],
        [VALUE_MIN, VALUE_MIN * 2.0],
        [0.0, VALUE_MAX],
        [1e99, 1.000_01e99],
        [0.25, 0.250_000_1],
        [-VALUE_MIN, VALUE_MIN],
    ];
    let mut pictures = [0; 2];
    for scale in SCALES {
        for [from, to] in ranges {
            println!("{scale:?} {from}..{to}");
            let range = Shown::Fixed(Region { from, to });
            let ranged = everywhere(&[0.5, 0.25], &|title| AxisOwned { scale, range, ..axis(title, "V") });
            let folds = vec![
                Region { from: from + (to - from) * 0.25, to: from + (to - from) * 0.75 },
                Region { from: to * 2.0, to: to * 3.0 },
            ];
            let folded = everywhere(&[from, to], &|title| AxisOwned { scale, folds: folds.clone(), ..axis(title, "V") });
            pictures[0] += usize::from(ranged == Came::Picture);
            pictures[1] += usize::from(folded == Came::Picture);
        }
    }
    println!("{pictures:?} pictures of {}", SCALES.len() * ranges.len());
    assert!(pictures[0] >= 20 && pictures[1] >= 8, "{pictures:?}");
}

#[test]
fn many_names_folds_and_layers_are_drawn() {
    let mut sent = eventfull_chart_trial::many(eventfull_chart_trial::Many::Line, 1_000);
    let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
        panic!("a chart")
    };
    let PlaneOwned::Xy(xy) = &mut chart.panes[0].plane else {
        panic!("axes at a right angle")
    };
    let folds = (0..1_000).map(|i| Region { from: f64::from(i), to: f64::from(i) + 0.5 }).collect();
    xy.x = own(AxisOwned { folds, ..axis("x", "s") });
    let first = chart.panes[0].layers[0].clone();
    chart.panes[0].layers = (0..200)
        .map(|i| eventfull_chart_api::LayerOwned { name: format!("line {i}"), ..first.clone() })
        .collect();
    assert_eq!(draw(&sent), Came::Picture);
    let every = Data::Even { start: 0.0, step: 1.0, rows: 1_500 };
    let mut sent = eventfull_chart_trial::many(eventfull_chart_trial::Many::Line, 1_500);
    sent.first().mark = MarkOwned::Line(series(every, every));
    let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
        panic!("a chart")
    };
    let PlaneOwned::Xy(xy) = &mut chart.panes[0].plane else {
        panic!("axes at a right angle")
    };
    xy.y = own(AxisOwned {
        scale: Scale::Names,
        names: (0..1_500).map(|i| format!("sender {i}")).collect(),
        ..axis("y", "")
    });
    assert_eq!(draw(&sent), Came::Picture);
}

/// The bar is cut near the pane. `lay_out` gives no scene with a shape whose place a painter cannot count with.
#[test]
fn a_bar_from_far_outside_of_a_fixed_range_is_cut_near_the_pane() {
    for far in [1e8, 1e15, 1e30, 1e37, VALUE_MAX] {
        let came = everywhere(&[far], &|title| AxisOwned {
            range: Shown::Fixed(Region { from: 0.0, to: 1.0 }),
            ..axis(title, "V")
        });
        assert_eq!(came, Came::Picture, "{far}");
    }
}

#[test]
fn a_number_too_close_to_0_is_0_in_a_column_and_refused_in_the_drawing() {
    let mut sent = pack();
    sent.columns[0] = eventfull_table_api::ValuesOwned::F64((0..96).map(|_| 5e-324).collect());
    let checked = sent.take(&offered(false), &Known).unwrap();
    assert!(checked.numbers(&Data::Sent(0)).iter().all(|v| v == 0.0));
    let line = layer("", MarkOwned::Rule(eventfull_chart_api::Rule::X(1e-101)), Role::Quiet);
    *sent.first() = line;
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    assert_eq!(refused.why, eventfull_chart_api::Why::Number(eventfull_chart_api::What::Spot));
}
