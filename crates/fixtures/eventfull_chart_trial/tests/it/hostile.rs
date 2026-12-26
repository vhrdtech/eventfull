//! Drawings that a module must not send. Each is an honest one with one thing changed, refused for that thing at its place.

use eventfull_chart_api::{
    AxisAt, AxisOfOwned, BlockOwned, ClickOwned, CountedOwned, Data, DrawnOwned, Error, FieldValuesOwned, Filler, Gap, GapWhy, LayerOwned,
    MarkOwned, OnOwned, OverOwned, Place, PlaneOwned, Refused, Role, Rule, Scale, Shown, Side, TimeOrigin, Track, What, Why, XyOwned,
};
use eventfull_chart_trial::{Change as _, Sent, all_marks, axis, ladder, layer, offered, overlay, pack, series, smith};
use eventfull_table_api::{ColumnAt, Region, ValuesOwned};
use shrink_wrap::prelude::*;

use crate::Known;

const LAYER: Place = Place::Layer { pane: 0, layer: 0 };

fn even(start: f64, step: f64, rows: u32) -> Data {
    Data::Even { start, step, rows }
}

fn mark(row: usize) -> Place {
    Place::Mark { pane: 0, layer: 0, row }
}

fn refusal(sent: &Sent) -> Refused {
    sent.take(&offered(true), &Known).expect_err("a hostile drawing")
}

/// The refusal of `sent` with its first layer changed.
fn changed(mut sent: Sent, change: impl FnOnce(&mut LayerOwned)) -> Refused {
    change(sent.first());
    refusal(&sent)
}

/// The refusal of the pack with its plane changed.
fn plane(change: impl FnOnce(&mut XyOwned)) -> Refused {
    let mut sent = pack();
    if let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn
        && let PlaneOwned::Xy(xy) = &mut chart.panes[0].plane
    {
        change(xy);
    }
    refusal(&sent)
}

#[test]
fn a_place_must_be_a_number_and_says_which_mark_is_wrong() {
    for wrong in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e101] {
        let mut sent = pack();
        let ValuesOwned::F64(x) = &mut sent.columns[0] else {
            panic!("floats")
        };
        x[17] = wrong;
        assert_eq!(refusal(&sent), Refused { at: mark(17), why: Why::Number(What::Spot) }, "{wrong}");
    }
    let said = Refused { at: mark(17), why: Why::Number(What::Spot) }.to_string();
    assert_eq!(
        said,
        "mark 18 in layer 1 of pane 1: a number of the places is not finite, not whole or outside its bounds"
    );
}

#[test]
fn a_value_may_be_missing_but_not_infinite() {
    let mut sent = pack();
    let ValuesOwned::F64(degrees) = &mut sent.columns[2] else {
        panic!("floats")
    };
    degrees[3] = f64::INFINITY;
    assert_eq!(refusal(&sent), Refused { at: mark(3), why: Why::Number(What::Shade) });
}

#[test]
fn a_layer_whose_parts_do_not_fit_is_refused() {
    let table = |column| Data::Offered(ColumnAt { table: 1, column });
    let region = |from, to| Region { from, to };
    type Change = Box<dyn Fn(&mut LayerOwned)>;
    let cases: Vec<(&str, Change, Place, Why)> = vec![
        ("ids of floats", Box::new(|l| l.ids = Some(Data::Sent(0))), LAYER, Why::Unfit(What::Id)),
        ("ids below 0", Box::new(|l| l.ids = Some(even(-1.0, 1.0, 96))), mark(0), Why::Number(What::Id)),
        ("ids at almost 0", Box::new(|l| l.ids = Some(even(1e-200, 1.0, 96))), LAYER, Why::Number(What::Id)),
        ("half ids", Box::new(|l| l.ids = Some(even(0.5, 1.0, 96))), LAYER, Why::Number(What::Id)),
        (
            "few ids",
            Box::new(|l| l.ids = Some(even(0.0, 1.0, 95))),
            LAYER,
            Why::Unequal { what: What::Id, has: 95, want: 96 },
        ),
        ("no such column", Box::new(|l| l.ids = Some(Data::Sent(3))), LAYER, Why::NoPlace(What::Column)),
        (
            "no such table",
            Box::new(|l| l.ids = Some(Data::Offered(ColumnAt { table: 2, column: 0 }))),
            LAYER,
            Why::NoPlace(What::Table),
        ),
        (
            "a column of texts",
            Box::new(|l| l.ids = Some(Data::Offered(ColumnAt { table: 0, column: 1 }))),
            LAYER,
            Why::NoPlace(What::Table),
        ),
        ("a wide line", Box::new(|l| l.look.width = 11.0), LAYER, Why::Number(What::Look)),
        ("a line of NaN", Box::new(|l| l.look.width = f32::NAN), LAYER, Why::Number(What::Look)),
        ("a point of size 0", Box::new(|l| l.look.size = 0.0), LAYER, Why::Number(What::Look)),
        (
            "a role of a newer version",
            Box::new(|l| l.look.role = Role::Unknown(99)),
            LAYER,
            Why::Newer(What::Look),
        ),
        ("no axis at the right", Box::new(|l| l.side = Side::Right), LAYER, Why::NoPlace(What::Axis)),
        ("lifted out of sight", Box::new(|l| l.lift = f64::MAX), LAYER, Why::Number(What::Lift)),
        (
            "a name that turns the text",
            Box::new(|l| l.name = "a\u{202e}b".to_owned()),
            LAYER,
            Why::Text(What::Text),
        ),
        ("a name too long", Box::new(|l| l.name = "x".repeat(201)), LAYER, Why::Text(What::Text)),
        (
            "a rule nowhere",
            Box::new(|l| *l = layer("", MarkOwned::Rule(Rule::X(f64::NAN)), Role::Quiet)),
            LAYER,
            Why::Number(What::Spot),
        ),
        (
            "shades on a line",
            Box::new(|l| l.mark = MarkOwned::Line(series(Data::Sent(0), Data::Sent(1)))),
            LAYER,
            Why::Unfit(What::Shade),
        ),
        (
            "a circle inside out",
            Box::new(|l| {
                if let MarkOwned::Circles(circles) = &mut l.mark {
                    circles.radius = even(1.0, -0.5, 96);
                }
            }),
            mark(3),
            Why::Number(What::Radius),
        ),
        (
            "a gap past the end",
            Box::new(|l| {
                let gaps = vec![Gap { from: 90, to: 97, why: GapWhy::LeftOut }];
                *l = layer(
                    "",
                    MarkOwned::Line(eventfull_chart_api::SeriesOwned { gaps, ..series(Data::Sent(0), Data::Sent(1)) }),
                    Role::Quiet,
                );
            }),
            LAYER,
            Why::Order(What::Gap),
        ),
        (
            "an error below 0",
            Box::new(move |l| {
                let y_error = Some(Error::Same(-1.0));
                *l = layer(
                    "",
                    MarkOwned::Points(eventfull_chart_api::SeriesOwned { y_error, ..series(table(0), table(1)) }),
                    Role::Quiet,
                );
            }),
            LAYER,
            Why::Number(What::Error),
        ),
        (
            "a range of colours that is none",
            Box::new(move |l| l.shades.as_mut().unwrap().heat.range = Shown::Fixed(region(1.0, 1.0))),
            LAYER,
            Why::Number(What::Range),
        ),
        (
            "a text of a card that is not there",
            Box::new(|l| l.card[0].values = FieldValuesOwned::Text { texts: vec!["one".to_owned()], which: even(0.0, 1.0, 96) }),
            mark(1),
            Why::NoPlace(What::Field),
        ),
    ];
    for (what, change, at, why) in cases {
        assert_eq!(changed(pack(), change), Refused { at, why }, "{what}");
    }
}

#[test]
fn a_click_reaches_nothing_but_what_was_offered() {
    let cases = [
        (ClickOwned::Show { track: Track::Same(200), at: None }, LAYER, Why::NoPlace(What::Track)),
        (
            ClickOwned::Show { track: Track::Each(even(150.0, 1.0, 96)), at: None },
            mark(50),
            Why::NoPlace(What::Track),
        ),
        (ClickOwned::Show { track: Track::Same(0), at: Some(Data::Sent(2)) }, LAYER, Why::Unfit(What::Tick)),
        (ClickOwned::Select { table: 2, rows: even(0.0, 0.0, 96) }, LAYER, Why::NoPlace(What::Table)),
        (ClickOwned::Select { table: 0, rows: even(0.0, 1.0, 96) }, mark(60), Why::NoPlace(What::Row)),
        (
            ClickOwned::Filter { table: 0, column: 1, from: Data::Sent(0), to: Data::Sent(0) },
            LAYER,
            Why::Unfit(What::Table),
        ),
        (
            ClickOwned::Filter {
                table: 0,
                column: 0,
                from: even(1.0, 0.0, 96),
                to: even(3.0, -1.0, 96),
            },
            mark(3),
            Why::Order(What::Click),
        ),
        (ClickOwned::Copy { field: 2 }, LAYER, Why::NoPlace(What::Field)),
        (
            ClickOwned::Set { property: 1, unit: "A".to_owned(), values: even(1.0, 0.0, 96) },
            LAYER,
            Why::NoPlace(What::Property),
        ),
        (
            ClickOwned::Set { property: 0, unit: "mA".to_owned(), values: even(1.0, 0.0, 96) },
            LAYER,
            Why::Unfit(What::Unit),
        ),
        (
            ClickOwned::Set { property: 0, unit: "A".to_owned(), values: even(0.0, 1.0, 96) },
            mark(6),
            Why::Number(What::Property),
        ),
    ];
    for (click, at, why) in cases {
        let what = format!("{click:?}");
        assert_eq!(changed(pack(), |l| l.click = Some(click)), Refused { at, why }, "{what}");
    }
    let set = ClickOwned::Set { property: 0, unit: "A".to_owned(), values: even(1.0, 0.0, 96) };
    let mut sent = pack();
    sent.first().click = Some(set);
    sent.take(&offered(true), &Known).expect("a property within its bounds, where a person allowed it");
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    assert_eq!(refused, Refused { at: LAYER, why: Why::NotAllowed(What::Click) });
}

#[test]
fn an_axis_that_cannot_be_drawn_is_refused() {
    let x = Place::Axis { pane: 0, axis: AxisAt::X };
    let own = |change: &dyn Fn(&mut eventfull_chart_api::AxisOwned)| {
        let mut x = axis("x", "mm");
        change(&mut x);
        AxisOfOwned::Own(x)
    };
    let fold = |from, to| Region { from, to };
    let fixed = |from, to| Shown::Fixed(Region { from, to });
    let cases = [
        (own(&|a| a.unit = "m\nm".to_owned()), x, Why::Text(What::Unit)),
        (own(&|a| a.range = fixed(0.0, f64::INFINITY)), x, Why::Number(What::Range)),
        (own(&|a| a.range = fixed(5.0, 1.0)), x, Why::Number(What::Range)),
        (own(&|a| (a.range, a.scale) = (fixed(0.0, 1.0), Scale::Log)), x, Why::Unfit(What::Range)),
        (own(&|a| a.names = vec!["a".to_owned()]), x, Why::Unfit(What::Scale)),
        (own(&|a| a.scale = Scale::Names), x, Why::Unfit(What::Scale)),
        (own(&|a| a.scale = Scale::Unknown(40)), x, Why::Newer(What::Scale)),
        (
            own(&|a| a.scale = Scale::Time(TimeOrigin::Calendar { epoch: i64::MAX })),
            x,
            Why::Number(What::Scale),
        ),
        (own(&|a| a.folds = vec![fold(1.0, 2.0), fold(2.0, 3.0)]), x, Why::Order(What::Fold)),
        (own(&|a| (a.folds, a.scale) = (vec![fold(1.0, 2.0)], Scale::Log)), x, Why::Unfit(What::Fold)),
        (AxisOfOwned::Before, Place::Pane(0), Why::NoPlace(What::Axis)),
    ];
    for (axis, at, why) in cases {
        let what = format!("{axis:?}");
        assert_eq!(plane(|xy| xy.x = axis), Refused { at, why }, "{what}");
    }
}

#[test]
fn a_mark_must_go_with_its_plane() {
    let bars = changed(smith(), |l| l.mark = MarkOwned::Rule(Rule::X(0.0)));
    assert_eq!(bars, Refused { at: LAYER, why: Why::Unfit(What::Mark) });
    let lifted = changed(smith(), |l| l.lift = 1.0);
    assert_eq!(lifted, Refused { at: LAYER, why: Why::Number(What::Lift) });
}

#[test]
fn an_overlay_names_each_pane_once() {
    let over = |change: &dyn Fn(&mut Vec<OverOwned>)| {
        let mut sent = overlay();
        if let DrawnOwned::Overlay(overlay) = &mut sent.drawing.drawn {
            change(&mut overlay.over);
        }
        refusal(&sent)
    };
    let pane = |pane, why| Refused { at: Place::Pane(pane), why };
    let units = |change: &dyn Fn(&mut CountedOwned, &mut Option<CountedOwned>)| {
        over(&|over| {
            if let OnOwned::Xy { y, right, .. } = &mut over[0].on {
                change(y, right);
            }
        })
    };
    let other = pane(0, Why::Unfit(What::Unit));
    assert_eq!(units(&|y, _| y.unit = "A".to_owned()), other);
    assert_eq!(units(&|_, right| right.as_mut().unwrap().unit = "V".to_owned()), other);
    let no_right = Refused {
        at: Place::Layer { pane: 0, layer: 1 },
        why: Why::NoPlace(What::Axis),
    };
    assert_eq!(units(&|_, right| *right = None), no_right, "a layer uses the axis that is left out");
    assert_eq!(over(&|over| over[0].on = OnOwned::Smith { reference: None }), other);
    assert_eq!(over(&|over| over[1].pane = 2), pane(1, Why::NoPlace(What::Pane)));
    assert_eq!(over(&|over| over.push(over[0].clone())), pane(2, Why::Order(What::Pane)));
    assert_eq!(over(&Vec::clear), Refused { at: Place::Drawing, why: Why::TooFew(What::Pane) });
}

#[test]
fn a_block_out_of_turn_is_refused() {
    let messages = pack().messages().unwrap();
    let offered = offered(false);
    let filler = || Filler::new(&messages[0], &offered).unwrap();
    let send = |filler: &mut Filler, column, values| filler.block(&BlockOwned { column, values }.to_ww_bytes_owned().unwrap());
    let first = Place::Column(0);
    let wrong = |column, values| send(&mut filler(), column, values).unwrap_err();
    assert_eq!(wrong(1, ValuesOwned::F64(vec![1.0])), Refused { at: first, why: Why::OutOfTurn });
    assert_eq!(wrong(0, ValuesOwned::F32(vec![1.0])), Refused { at: first, why: Why::Unfit(What::Column) });
    assert_eq!(wrong(0, ValuesOwned::F64(Vec::new())), Refused { at: first, why: Why::TooFew(What::Value) });
    let many = Why::TooMany { what: What::Value, has: 97, max: 96 };
    assert_eq!(wrong(0, ValuesOwned::F64(vec![0.0; 97])), Refused { at: first, why: many });
    assert_eq!(filler().finish(&Known).unwrap_err(), Refused { at: first, why: Why::OutOfTurn });

    let mut whole = filler();
    messages[1..].iter().for_each(|block| whole.block(block).unwrap());
    let late = send(&mut whole, 0, ValuesOwned::F64(vec![1.0])).unwrap_err();
    assert_eq!(late, Refused { at: Place::Drawing, why: Why::OutOfTurn });
}

#[test]
fn a_table_that_changed_since_it_was_offered_is_not_drawn() {
    struct Shorter;
    impl eventfull_chart_api::Tables for Shorter {
        fn column(&self, _: u64, _: u16) -> Option<ValuesOwned> {
            Some(ValuesOwned::F64(vec![1.0; 3]))
        }
    }
    let why = Why::Unequal { what: What::Row, has: 3, want: 4 };
    let refused = all_marks().take(&offered(false), &Shorter).unwrap_err();
    assert_eq!(refused, Refused { at: Place::Layer { pane: 0, layer: 5 }, why });
}

#[test]
fn a_column_of_another_type_than_offered_is_not_drawn() {
    struct Floats;
    impl eventfull_chart_api::Tables for Floats {
        fn column(&self, _: u64, column: u16) -> Option<ValuesOwned> {
            // the second column was offered as smaller floats
            Some(ValuesOwned::F64(vec![f64::from(column); 4]))
        }
    }
    let refused = all_marks().take(&offered(false), &Floats).unwrap_err();
    assert_eq!(
        refused,
        Refused {
            at: Place::Layer { pane: 0, layer: 5 },
            why: Why::Unfit(What::Table)
        }
    );
}

#[test]
fn any_cut_of_a_drawing_is_refused_and_no_cut_of_a_block_panics() {
    let offered = offered(true);
    for sent in [smith(), ladder(), pack(), all_marks(), overlay()] {
        let messages = sent.messages().unwrap();
        for end in 0..messages[0].len() {
            let cut = Filler::new(&messages[0][..end], &offered);
            assert!(cut.is_err(), "{end} of {} bytes were taken", messages[0].len());
        }
        for block in &messages[1..] {
            for end in (0..block.len()).step_by(7) {
                let mut filler = Filler::new(&messages[0], &offered).unwrap();
                // the lengths stand at the end, so a cut may read as a shorter block, which leaves the column short
                if filler.block(&block[..end]).is_ok() {
                    assert!(filler.finish(&Known).is_err(), "{end} of {} bytes made a drawing", block.len());
                }
            }
        }
    }
}
