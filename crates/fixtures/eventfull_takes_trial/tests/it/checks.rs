//! The test that every reader of recordings passes, on wasm32 too.

use eventfull_table_host::FeedLink;
use eventfull_table_testkit::{Sample, check_recordings};
use eventfull_takes_trial::{Piece, Take, made_signals, samples, takes, takes_file};
use exact_units::Micros;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test(unsupported = test)]
fn a_reader_keeps_the_contract_in_a_page() {
    let pieces = vec![
        Piece::Lost(2),
        Piece::Samples(samples(6, 2)),
        Piece::Note(3000, 7),
        Piece::Samples(samples(4, 2)),
    ];
    let file = takes_file(&[3, 1], &[Take { channels: 2, period: Micros::new(10), pieces }, made_signals(9)]);
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    check_recordings(&module, link, &[Sample { reader: "takes", name: "a.take", bytes: &file }], &[]);
}
