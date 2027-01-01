//! The level of IQ.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::poll_fn;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_example_pipeline::{Above, LevelSettings, module};
use eventfull_feed::{EventRef, FeedSample, LevelsBatch, Runs as _, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_pipeline::{Engine, Step};
use eventfull_pipeline_testkit::{Tape, check_pipeline, job, output};
use eventfull_time::Tick;
use futures_lite::future::block_on;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackNum};

use crate::PROGRAM;

/// `count` samples of IQ whose I is `height` in the middle third, and 0 elsewhere.
fn iq(count: usize, height: i16) -> Vec<i16> {
    let middle = count / 3..count - count / 3;
    (0..count).flat_map(|n| [if middle.contains(&n) { height } else { 0 }, 0]).collect()
}

#[test]
fn a_burst_of_power_is_one_item_and_the_level_is_exact_in_time() {
    // 30 samples in 8 ticks: the period is no whole number of ticks
    let period = Ratio64::new(8, 30).expect("a period");
    let stretches = [(Tick(1000), iq(64 * 300 + 13, 24_576)), (Tick(1_000_000), iq(64 * 30, 32_767))];
    let tape = Tape::new().samples("iq", 2, period, &stretches).closed();
    let given = check_pipeline(&module(), "level", &LevelSettings::default(), (&tape, &[1]), &[true, true], Some(PROGRAM));

    let level = given.track("Level").floats();
    assert_eq!(level.len(), 330, "the 13 samples before the break fill no window");
    assert_eq!(level.first(), Some(&(1000, 0.0)));
    // window 150 begins 9600 samples after the first
    assert_eq!(level.get(150), Some(&(1000 + 9600 * 8 / 30, 0.5625)));
    assert_eq!(level.get(300), Some(&(1_000_000, 0.0)), "a new stretch after the break");

    let above = given.track("Above threshold").read::<Above>();
    let peaks: Vec<f32> = above.iter().map(|(_, above)| above.peak).collect();
    assert_eq!(peaks.len(), 2, "one in each stretch: {above:?}");
    assert_eq!(peaks.first(), Some(&0.5625));
}

/// `windows` windows of 64 samples of IQ whose I is `height`.
fn windows(windows: usize, height: i16) -> Vec<i16> {
    [height, 0].repeat(windows * 64)
}

#[test]
fn an_item_ends_with_the_power_at_a_break_and_at_the_end() {
    let period = Ratio64::new(10, 1).expect("a period");
    let first = [windows(1, 0), windows(2, 24_576), windows(1, 0), windows(2, 24_576)].concat();
    let stretches = [(Tick(0), first), (Tick(10_000), windows(2, 24_576))];
    let tape = Tape::new().samples("iq", 2, period, &stretches).closed();
    let given = check_pipeline(&module(), "level", &LevelSettings::default(), (&tape, &[1]), &[true, true], Some(PROGRAM));
    let above = given.track("Above threshold").read::<Above>();
    let spans: Vec<_> = above.iter().map(|(span, _)| *span).collect();
    // the power is above the threshold on both sides of the break, and nobody knows what it was between them
    assert_eq!(spans, [(640, 1920), (2560, 3840), (10_000, 11_280)]);
}

/// Keeps up to where each track is complete, by its label, and nothing else.
#[derive(Default)]
struct Marks {
    labels: BTreeMap<TrackNum, String>,
    until: BTreeMap<String, Tick>,
}

impl WriteItems for Marks {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Infallible> {
        if let DescribeOwned::Track(def) = definition {
            self.labels.insert(def.number, def.label.clone());
        }
        Ok(())
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
        Ok(())
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Infallible> {
        Ok(first_item)
    }

    fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), Infallible> {
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Infallible> {
        Ok(())
    }

    fn gap(&mut self, _: Gap) -> Result<(), Infallible> {
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Infallible> {
        let label = self.labels.get(&track).expect("a track is defined before its marks");
        self.until.insert(label.clone(), until);
        Ok(())
    }

    fn late(&mut self, _: Late) -> Result<(), Infallible> {
        Ok(())
    }

    fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
        Ok(())
    }
}

#[test]
fn nothing_is_held_back_where_a_batch_ends_with_a_window() {
    let period = Ratio64::new(10, 1).expect("a period");
    let tape = Tape::new().samples("iq", 2, period, &[(Tick(0), windows(2, 0))]).closed();
    let request = job("level", &LevelSettings::default(), (&tape, &[1]), &[true, true]);
    let runs = tape.runs(&output());
    let (inputs, reader) = (runs.inputs().expect("the inputs"), runs.reader().expect("a reader"));
    let work = module().start(&request).expect("the job starts");
    // each window comes in two batches: the first leaves it open, the second fills it
    let mut engine = Engine::new(work, &inputs, reader, Marks::default(), || Duration::ZERO).with_batch_max(1, 32);
    let how = loop {
        if let Step::Over(how) = block_on(poll_fn(|cx| engine.poll_step(cx))).expect("the job goes on") {
            break how;
        }
    };
    assert_eq!(how, HowOwned::Finished);
    let marks = engine.into_writer().until;
    let above = marks.get("Above threshold").expect("a mark of the items");
    assert!(*above >= Tick(1270), "complete at least up to the start of the last sample: {marks:?}");
}
