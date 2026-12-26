//! The charts as SVG against the files beside, the same bytes on every PC.
//!
//! `UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_chart_trial pictures` writes them anew, to be looked at.

use std::path::Path;

use eventfull_chart_api::MarkOwned;
use eventfull_chart_draw::{Drawn, Origin};
use eventfull_chart_trial::{all_marks, ladder, offered, overlay, pack, smith, under};
use ve_chart::{Canvas, Layout, Palette, Words, check, svg};

use crate::Known;

fn all() -> Vec<(&'static str, Drawn, [f32; 2])> {
    let chart = |sent: eventfull_chart_trial::Sent| {
        let checked = sent.take(&offered(false), &Known).expect("a chart of the trial is drawn");
        eventfull_chart_draw::chart(&checked).expect("a chart of the trial is drawn")
    };
    let checked = overlay().take(&offered(true), &Known).expect("a chart of the trial is drawn");
    let over = eventfull_chart_draw::overlay(&checked, &under()).expect("a chart of the trial is drawn");
    vec![
        ("smith", chart(smith()), [520.0, 540.0]),
        ("ladder", chart(ladder()), [560.0, 620.0]),
        ("pack", chart(pack()), [720.0, 460.0]),
        ("all_marks", chart(all_marks()), [760.0, 1500.0]),
        ("overlay", over, [640.0, 760.0]),
    ]
}

#[test]
fn every_chart_is_its_picture() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures");
    let is_update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let words = Words::default();
    let mut changed = Vec::new();
    for (name, chart, size) in all() {
        let mut layout = Layout::new();
        let scene = chart.lay_out(&mut layout, &Canvas::new(size, &words)).unwrap();
        assert_eq!(check(chart.chart(), scene), [], "{name}");
        let picture = svg(scene, &Palette::PAPER, name);
        let file = folder.join(format!("{name}.svg"));
        if is_update {
            std::fs::write(&file, &picture).unwrap();
        } else if std::fs::read_to_string(&file).ok().as_ref() != Some(&picture) {
            changed.push(file);
        }
    }
    assert!(changed.is_empty(), "other than the file: {changed:#?}");
}

#[test]
fn a_mark_is_found_where_it_is_drawn() {
    let checked = pack().take(&offered(false), &Known).unwrap();
    let chart = eventfull_chart_draw::chart(&checked).unwrap();
    let words = Words::default();
    let mut layout = Layout::new();
    let scene = chart.lay_out(&mut layout, &Canvas::new([720.0, 460.0], &words)).unwrap();
    // the edge of cell 1 of row 2
    let at = scene.panes()[0].place.px(ve_chart::Side::Left, [9.2, 38.2]).unwrap();
    let (_, found) = chart.hit(scene, at.map(|v| v as f32), 4.0).unwrap();
    assert_eq!(found, Origin::Module { pane: 0, layer: 0, row: 24 });
    assert_eq!(checked.id(&checked.layers(0)[0], 24), Some(24));
}

#[test]
fn a_line_of_equal_value_and_a_rule_are_one_row_wherever_they_are_hit() {
    let checked = all_marks().take(&offered(false), &Known).unwrap();
    let chart = eventfull_chart_draw::chart(&checked).unwrap();
    let words = Words::default();
    let mut layout = Layout::new();
    let scene = chart.lay_out(&mut layout, &Canvas::new([760.0, 1500.0], &words)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (pane, area) in scene.panes().iter().enumerate() {
        for step in 0..1_600u16 {
            let share = [f32::from(step % 40) / 40.0, f32::from(step / 40) / 40.0];
            let px = [0, 1].map(|i| area.rect.min[i] + area.rect.size()[i] * share[i]);
            let Some(Origin::Module { pane: of, layer, row }) = chart.hit(scene, px, 6.0).map(|(_, origin)| origin) else {
                continue;
            };
            assert_eq!(of, pane);
            let hit = &checked.layers(pane)[layer];
            assert!(row < checked.rows(hit), "row {row} of {:?}", hit.name);
            seen.insert((pane, layer));
        }
    }
    let one = |mark: &MarkOwned| matches!(mark, MarkOwned::Contours(_) | MarkOwned::Rule(_) | MarkOwned::Region(_));
    let ones = (0..5).flat_map(|pane| checked.layers(pane).iter().enumerate().map(move |(at, layer)| ((pane, at), layer)));
    let missed: Vec<_> = ones
        .filter(|(at, layer)| one(&layer.mark) && !seen.contains(at))
        .map(|(_, layer)| &layer.name)
        .collect();
    assert!(missed.is_empty(), "never hit: {missed:?}");
}
