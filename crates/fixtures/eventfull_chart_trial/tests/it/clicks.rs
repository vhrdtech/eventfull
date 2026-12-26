//! What a card says and what a click does.

use eventfull_chart_api::{Checked, ClickOwned, Data, Deed, Offered, OfferedTable, Property, Reading, What, Why};
use eventfull_chart_trial::{Change as _, FRAMES, LIMIT, TRACKS, ladder, offered, overlay, pack, supply};

use crate::Known;

fn deed(checked: &Checked, layer: usize, row: usize, offered: &Offered<'_>) -> Result<Option<Deed>, Why> {
    checked.deed(&checked.layers(0)[layer], row, offered)
}

#[test]
fn a_cell_of_a_pack_says_its_temperature_and_shows_its_lane() {
    let offered = offered(false);
    let checked = pack().take(&offered, &Known).unwrap();
    let cells = &checked.layers(0)[0];
    let card = checked.card(cells, 41, &offered);
    let shown = Ok(Some(Deed::Show { track: TRACKS + 141, at: None }));
    assert_eq!(card.click, shown, "the card says what the click does");
    let lines = card.lines;
    assert_eq!(
        lines,
        [
            Reading::Number { name: "Cell", unit: "", value: 42.0 },
            Reading::Number { name: "Temperature", unit: "°C", value: 58.5 }
        ]
    );
    assert_eq!(deed(&checked, 0, 41, &offered), shown);
    assert_eq!(checked.card(cells, 96, &offered).lines.len(), 0, "past the last cell there is no card");
    assert_eq!(deed(&checked, 0, 96, &offered), Ok(None), "nor a click");
    let fewer = Offered { tracks: &offered.tracks[..141], ..offered };
    assert_eq!(deed(&checked, 0, 41, &fewer), Err(Why::NoPlace(What::Track)), "the track is gone by now");
    assert_eq!(checked.card(cells, 41, &fewer).click, Err(Why::NoPlace(What::Track)), "and the card says so");
    let turned: Vec<u64> = offered.tracks.iter().rev().copied().collect();
    let turned = Offered { tracks: &turned, ..offered };
    assert_eq!(deed(&checked, 0, 41, &turned), shown, "the same track, wherever it stands");
}

#[test]
fn a_frame_says_its_kind_and_selects_its_row() {
    let offered = offered(false);
    let checked = ladder().take(&offered, &Known).unwrap();
    let lost = &checked.layers(0)[2];
    assert_eq!(checked.rows(lost), 2);
    assert_eq!(checked.card(lost, 1, &offered).lines.first(), Some(&Reading::Text { name: "Frame", text: "lost" }));
    assert_eq!(deed(&checked, 2, 1, &offered), Ok(Some(Deed::Select { table: FRAMES, row: 19 })));
    let only_points = Offered { tables: &offered.tables[1..], ..offered };
    assert_eq!(
        deed(&checked, 2, 1, &only_points),
        Err(Why::NoPlace(What::Table)),
        "another table is not selected instead"
    );
    let answers = &checked.layers(0)[1];
    let requests = &checked.layers(0)[0];
    assert_eq!(checked.id(requests, 1), checked.id(answers, 1), "a request and its answer are one exchange");
}

#[test]
fn a_property_is_set_only_while_it_is_allowed() {
    let may = offered(true);
    let refused = supply().take(&offered(false), &Known).unwrap_err();
    assert_eq!(refused.to_string(), "layer 1 of pane 1: one of the clicks is not allowed by the person");
    assert!(!Offered::default().may_set, "nothing is allowed until somebody allows it");

    let checked = supply().take(&may, &Known).unwrap();
    assert_eq!(deed(&checked, 0, 0, &may), Ok(Some(Deed::Set { property: LIMIT, value: 0.5 })));
    let taken_back = Offered { may_set: false, ..may };
    assert_eq!(deed(&checked, 0, 0, &taken_back), Err(Why::NotAllowed(What::Click)));
    let tighter = [Property { key: LIMIT, unit: "A", min: 0.0, max: 0.4 }];
    assert_eq!(deed(&checked, 0, 0, &Offered { properties: &tighter, ..may }), Err(Why::Number(What::Property)));
    let other = [Property { key: LIMIT, unit: "mA", min: 0.0, max: 5.0 }];
    assert_eq!(deed(&checked, 0, 0, &Offered { properties: &other, ..may }), Err(Why::Unfit(What::Unit)));
    // the supply it was drawn for is gone, and another one with the same unit and bounds stands in its place
    let another = [Property { key: LIMIT + 1, unit: "A", min: 0.0, max: 5.0 }];
    assert_eq!(deed(&checked, 0, 0, &Offered { properties: &another, ..may }), Err(Why::NoPlace(What::Property)));
}

#[test]
fn a_mark_over_a_chart_of_the_app_never_sets_a_property() {
    let mut sent = overlay();
    let values = Data::Even { start: 0.5, step: 0.0, rows: 1 };
    sent.layer(1).click = Some(ClickOwned::Set { property: 0, unit: "A".to_owned(), values });
    let refused = sent.take(&offered(true), &Known).unwrap_err();
    assert_eq!(refused.why, Why::NotAllowed(What::Click), "also where a person allowed it");
}

#[test]
fn a_table_that_shrank_is_not_pointed_into() {
    let offered = offered(false);
    let click = |click| {
        let mut sent = pack();
        sent.first().click = Some(click);
        sent.take(&offered, &Known).unwrap()
    };
    let same = |start, rows| Data::Even { start, step: 0.0, rows };
    let select = click(ClickOwned::Select { table: 0, rows: same(50.0, 96) });
    let filter = click(ClickOwned::Filter { table: 0, column: 2, from: same(1.0, 96), to: same(2.0, 96) });
    let now = |rows, columns: usize| OfferedTable {
        rows,
        columns: &offered.tables[0].columns[..columns],
        ..offered.tables[0]
    };
    let after = |checked: &Checked, table: OfferedTable<'_>| deed(checked, 0, 3, &Offered { tables: &[table], ..offered });
    assert_eq!(after(&select, now(51, 3)), Ok(Some(Deed::Select { table: FRAMES, row: 50 })));
    assert_eq!(after(&select, now(50, 3)), Err(Why::NoPlace(What::Row)));
    assert!(matches!(after(&filter, now(60, 3)), Ok(Some(Deed::Filter { table: FRAMES, column: 2, .. }))));
    assert_eq!(after(&filter, now(60, 2)), Err(Why::NoPlace(What::Table)));
}

#[test]
fn what_can_be_clicked_can_be_seen() {
    let looks = |has_click: bool| {
        let mut sent = supply();
        let layer = sent.first();
        (layer.look.width, layer.look.size) = (1e-6, 1e-6);
        if !has_click {
            layer.click = None;
        }
        let checked = sent.take(&offered(true), &()).unwrap();
        let drawn = eventfull_chart_draw::chart(&checked).unwrap();
        let look = drawn.chart().panes[0].layers[0].look;
        (look.width, look.size)
    };
    assert_eq!(looks(true), (1.0, 3.0));
    assert_eq!(looks(false), (1e-6, 1e-6));
}
