//! Blocks of items whose times are on another PC (TL-378): drawn whole from their summaries and named coarse, over files that
//! say their bytes are not here.

use std::path::Path;

use eventfull_samples::store::SampleStore;
use eventfull_store::files::MovedFiles;
use eventfull_store::{EventReads, Follow, Store, StoreOptions};
use eventfull_time::Tick;
use eventfull_view::Orientation;
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, GroupGlyph, Mark, Severity};

use crate::events::{LANE_PX, LINE_PX, axis, can, width};

/// Items of the track, 100 us apart.
const ITEMS: i64 = 300 * 2048;
/// The item with an error, the first of a block's second half.
const ERROR_AT: i64 = 30 * 2048 + 1024;
/// Points of the lane: a block of 2048 items is 10 of them.
const LEN_PX: f64 = 3000.0;

fn lane(reads: &EventReads<'_>) -> EventLane {
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let axis = axis(&clock, 0.0, ITEMS as f64 * 1e-4, LEN_PX);
    let input = EventLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: &can(),
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: LINE_PX,
        look: &|_, _, _| {},
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout(reads, &input).expect("a lane")
}

/// The marks of the errors' pass of `lane`.
fn errors(lane: &EventLane) -> &[Mark] {
    lane.marks.get(lane.errors_from..).expect("the errors' pass")
}

/// A block that holds an error shows it over all of the block while its times are not here, never at a place inside; once they
/// are, the lane is the one over files that never were away.
#[test]
fn an_error_is_over_its_whole_block_until_its_place_is_known() {
    let near = SampleStore::short(1).expect("a sample store");
    let items = (0..ITEMS).map(|i| (Tick(i * 100_000), if i == ERROR_AT { eventfull_samples::can::FLAG_ERROR } else { 0 }));
    let track = near.noise_events("bus.frames", items, 5).expect("events");
    near.store.project().flush().expect("on disk");
    let shown = Path::new("/other-pc");
    let files = MovedFiles::new(shown, near.project_path().parent().expect("a folder"), 1);
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let path = shown.join(near.project_path().file_name().expect("a name"));
    let far = Store::open_read(&path, options, Follow::OnRefresh).expect("the project");
    let run = far.project().state().runs.keys().copied().find_map(|run| {
        let opened = far.opened_run(run).ok()?;
        opened.chain_of(track).event_reads(track).ok().filter(|r| r.end_ordinal() > 0)?;
        Some(opened)
    });
    let run = run.expect("the run of the track");
    let reads = run.chain_of(track).event_reads(track).expect("reads");

    files.set_far(true);
    let coarse = lane(&reads);
    let items: u64 = coarse.coarse.iter().map(|c| c.ordinals.end - c.ordinals.start).sum();
    assert_eq!(items, ITEMS as u64, "every block is coarse");
    let bad: Vec<_> = coarse.coarse.iter().filter(|c| c.severity == Some(Severity::Error)).collect();
    let [bad] = bad.as_slice() else {
        panic!("one block with an error: {bad:?}")
    };
    let [of_errors] = errors(&coarse) else {
        panic!("one error mark: {:?}", errors(&coarse))
    };
    let block = (300.0, 310.0);
    assert!(
        (of_errors.along0 - block.0).abs() < 0.5 && (of_errors.along1 - block.1).abs() < 0.5,
        "{of_errors:?}"
    );
    assert!((bad.along.0 - block.0).abs() < 0.5 && (bad.along.1 - block.1).abs() < 0.5, "{bad:?}");

    files.set_far(false);
    let exact = lane(&reads);
    assert_eq!(exact.coarse, []);
    let of_errors = errors(&exact).first().expect("an error mark");
    let at = f64::midpoint(of_errors.along0, of_errors.along1);
    assert!((at - 305.0).abs() < 2.0, "the error lies in the middle of its block: {at}");
}
