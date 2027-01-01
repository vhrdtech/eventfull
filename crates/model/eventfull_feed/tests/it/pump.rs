//! What a pump says to a writer that counts the items itself, and to one that keeps the numbers.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::task::{Context, Poll, Waker};

use eventfull_feed::{
    ByTime, EventBatch, EventItems, EventRef, FeedSample, LevelsBatch, News, Pump, SampleBatch, SampleFlags, SampleValues, TrackForm,
    TrackShape, WriteItems,
};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Late, Mark};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, Magnitude, Ratio64, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::by_time::Script;
use crate::made::{EVENTS, IQ, made, record, track};

/// What a writer was told of a track, by its own numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    /// Another run follows
    Restart,
    Begin(u64),
    Item(i64),
    Grid(Box<SeriesGrid>),
    /// How many samples
    Samples(usize),
    /// How many samples with flags, and which
    Flagged(usize, u32),
    /// First item, how many
    Gap(u64, u64),
    End,
    Mark(i64),
}
use Told::{Begin, End, Flagged, Grid, Item, Restart, Samples};

/// A writer that answers each track with its next number.
#[derive(Default)]
struct Writer {
    /// The next item of each track; None where it keeps the numbers of the feed
    next: BTreeMap<u32, Option<u64>>,
    told: Vec<Told>,
}

impl Writer {
    fn counting() -> Self {
        Self {
            next: BTreeMap::from([(EVENTS, Some(0)), (IQ, Some(0))]),
            told: vec![],
        }
    }
}

impl WriteItems for Writer {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, _: &DescribeOwned) -> Result<(), Infallible> {
        Ok(())
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
        self.told.push(Restart);
        Ok(())
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Infallible> {
        self.told.push(Begin(first_item.get()));
        let own = self.next.get(&track.get()).copied().flatten();
        Ok(own.map_or(first_item, ItemNum::new))
    }

    fn push(&mut self, _: TrackNum, item: EventRef<'_>) -> Result<(), Infallible> {
        self.told.push(Item(item.start.0));
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, grid: SeriesGrid) -> Result<(), Infallible> {
        self.told.push(Grid(Box::new(grid)));
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, values: &[T], flags: u32) -> Result<(), Infallible> {
        self.told.push(if flags == 0 {
            Samples(values.len() / 2)
        } else {
            Flagged(values.len() / 2, flags)
        });
        Ok(())
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Infallible> {
        panic!("these tests have no bank: {batch:?}")
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Infallible> {
        self.told.push(Told::Gap(gap.first_item.get(), gap.items));
        Ok(())
    }

    fn mark(&mut self, _: TrackNum, until: Tick) -> Result<(), Infallible> {
        self.told.push(Told::Mark(until.0));
        Ok(())
    }

    fn late(&mut self, _: Late) -> Result<(), Infallible> {
        Ok(())
    }

    fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
        self.told.push(End);
        Ok(())
    }
}

/// What `pump` tells `writer` of `news`.
fn told(pump: &mut Pump, mut writer: Writer, news: Vec<News>) -> Vec<Told> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut script = Script { news: news.into(), closed: true };
    let pumped = pump.poll(&mut cx, &mut script, &mut writer);
    assert!(matches!(pumped, Poll::Ready(Ok(()))), "all of it is there: {pumped:?}");
    writer.told
}

fn define(definition: DescribeOwned) -> News {
    News::Define(Box::new(definition))
}

fn events(first: u64, starts: &[i64]) -> News {
    let items = EventItems {
        starts: starts.to_vec(),
        ends: starts.to_vec(),
        flags: vec![0; starts.len()],
        lengths: vec![0; starts.len()],
        ..EventItems::default()
    };
    News::Events(EventBatch { track: track(EVENTS), first_item: ItemNum::new(first), items })
}

fn gap(number: u32, first: u64, items: u64) -> News {
    News::Gap(Gap {
        track: track(number),
        first_item: ItemNum::new(first),
        items,
        cause: GapCause::Damaged,
    })
}

fn end(number: u32, items: u64) -> News {
    News::End(EndOwned {
        track: track(number),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

/// Items 5 and 6, a gap, item 9.
fn later_part() -> Vec<News> {
    vec![
        define(made().definitions.swap_remove(1)),
        events(5, &[50, 60]),
        gap(EVENTS, 7, 2),
        events(9, &[90]),
        end(EVENTS, 10),
    ]
}

#[test]
fn gaps_go_by_the_numbers_of_the_writer() {
    let counted = told(&mut Pump::default(), Writer::counting(), later_part());
    assert_eq!(counted, [Begin(5), Item(50), Item(60), Told::Gap(2, 2), Item(90), End], "item 5 is its item 0");
    let kept = told(&mut Pump::default(), Writer::default(), later_part());
    assert_eq!(kept, [Begin(5), Item(50), Item(60), Told::Gap(7, 2), Item(90), End], "the numbers stay");
}

#[test]
fn a_track_that_begins_with_a_gap_begins_at_it() {
    let news = vec![gap(EVENTS, 5, 2), events(7, &[70])];
    let counted = told(&mut Pump::default(), Writer::counting(), news);
    assert_eq!(counted, [Begin(5), Told::Gap(0, 2), Item(70)], "what is left out has numbers too");
}

#[test]
fn another_run_with_the_same_definition_is_another_track() {
    let mut pump = Pump::default();
    let first = told(&mut pump, Writer::counting(), later_part());
    let again = told(&mut pump, Writer::counting(), vec![end(EVENTS, 10)]);
    assert_eq!(again, [], "the same end is said once");
    let mut news = later_part();
    news.insert(0, News::Restart(track(EVENTS)));
    let anew = told(&mut pump, Writer::counting(), news);
    assert_eq!(anew[0], Restart, "the writer hears of it before anything of the other run");
    assert_eq!(anew[1..], first, "all of it, its end too");
}

/// The samples track with `ticks` ticks for `samples` samples.
fn samples_def(ticks: u64, samples: u64) -> TrackDefOwned {
    let DescribeOwned::Track(mut def) = made().definitions.swap_remove(2) else {
        panic!("the samples track is defined third");
    };
    let TrackKindOwned::Series(grid) = &mut def.kind else {
        panic!("a series");
    };
    grid.period = Ratio64::new(ticks, samples).expect("a period");
    def
}

/// `count` samples from number `first` on `grid`.
fn samples(def: &TrackDefOwned, first: u64, count: usize, grid: SeriesGrid) -> News {
    let form = TrackForm::read(&record(&DescribeOwned::Track(def.clone()))).expect("a track of a feed");
    let TrackShape::Series { shape, period } = form.shape else {
        panic!("a series");
    };
    let first_item = ItemNum::new(first);
    News::Samples(SampleBatch {
        track: track(IQ),
        first_item,
        first_tick: grid.tick(period, first_item).expect("a tick within the run"),
        grid,
        shape,
        values: SampleValues::from(vec![0_i16; count * 2]),
        flags: SampleFlags::default(),
    })
}

#[test]
fn a_grid_goes_on_through_another_scale() {
    let def = samples_def(8, 1);
    let grid = SeriesGrid::start(100, 1000, Magnitude::ONE);
    let scaled = grid.rescaled(Magnitude::pow10(-3));
    let news = || {
        vec![
            define(DescribeOwned::Track(def.clone())),
            samples(&def, 100, 3, grid),
            samples(&def, 103, 3, grid),
            samples(&def, 106, 2, scaled),
        ]
    };
    let kept = told(&mut Pump::default(), Writer::default(), news());
    assert_eq!(
        kept,
        [
            Begin(100),
            Grid(Box::new(grid)),
            Samples(3),
            Samples(3),
            Grid(Box::new(scaled)),
            Samples(2)
        ],
        "the grid of the source"
    );
    let counted = told(&mut Pump::default(), Writer::counting(), news());
    let own = SeriesGrid::start(0, 1000, Magnitude::ONE);
    let expected = [
        Begin(100),
        Grid(Box::new(own)),
        Samples(3),
        Samples(3),
        Grid(Box::new(own.rescaled(Magnitude::pow10(-3)))),
        Samples(2),
    ];
    assert_eq!(counted, expected, "the same grid by its own numbers");
}

#[test]
fn samples_are_told_with_their_flags() {
    let def = samples_def(8, 1);
    let grid = SeriesGrid::start(100, 1000, Magnitude::ONE);
    let News::Samples(mut batch) = samples(&def, 100, 10, grid) else {
        panic!("samples")
    };
    batch.flags.push(2..5, 1);
    batch.flags.push(5..6, 8);
    let news = vec![define(DescribeOwned::Track(def)), News::Samples(batch)];
    let expected = [
        Begin(100),
        Grid(Box::new(grid)),
        Samples(2),
        Flagged(3, 1),
        Flagged(1, 8),
        Samples(4),
    ];
    assert_eq!(told(&mut Pump::default(), Writer::default(), news), expected, "a part for each change of flags");
}

#[test]
fn a_fractional_period_keeps_its_times_by_other_numbers() {
    let def = samples_def(8, 3);
    let period = Ratio64::new(8, 3).expect("a period");
    let grid = SeriesGrid::start(2, 10, Magnitude::ONE);
    // three samples are 8 ticks: sample 8 is at a whole tick, 7 and 9 are not
    for (first, exact) in [(8, true), (9, false), (7, false)] {
        let news = vec![define(DescribeOwned::Track(def.clone())), samples(&def, first, 30, grid)];
        let counted = told(&mut Pump::default(), Writer::counting(), news);
        let [Begin(_), Grid(own), Samples(30)] = counted.as_slice() else {
            panic!("from {first}: {counted:?}");
        };
        let tick = |grid: &SeriesGrid, item| grid.tick(period, ItemNum::new(item)).expect("a tick within the run");
        for n in 0..30 {
            let off = tick(own, n) - tick(&grid, first + n);
            assert!(off == 0 || (!exact && off.abs() == 1), "from {first}, sample {n} is {off} ticks off");
        }
        assert_eq!(tick(own, 0), tick(&grid, first), "from {first}: the first sample is at its time");
    }
}

#[test]
fn a_mark_is_not_after_the_samples_that_a_fractional_period_puts_early() {
    let def = samples_def(1000, 3);
    let period = Ratio64::new(1000, 3).expect("a period");
    let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
    let scaled = grid.rescaled(Magnitude::pow10(3));
    // sample 3 is at 1000, and the mark says that all before it have come
    for (name, writer, first, early) in [("kept", Writer::default(), 3, 0), ("counted", Writer::counting(), 2, 1)] {
        let news = vec![
            define(DescribeOwned::Track(def.clone())),
            samples(&def, 1, 2, grid),
            News::Mark(Mark { track: track(IQ), until: Tick(1000) }),
            samples(&def, 3, 1, scaled),
        ];
        let told = told(&mut Pump::default(), writer, news);
        let marks: Vec<i64> = told.iter().filter_map(|t| if let Told::Mark(until) = t { Some(*until) } else { None }).collect();
        assert_eq!(marks, [1000 - early], "{name}: the mark");
        let at = grids(&told).last().and_then(|g| g.tick(period, ItemNum::new(first)));
        assert_eq!(at, Some(1000 - early), "{name}: the sample at it, on another scale");
    }
}

/// The ticks of `count` samples from `first` on `grid`.
fn ticks(grid: &SeriesGrid, period: Ratio64, first: u64, count: u64) -> Vec<i64> {
    (first..first + count)
        .map(|n| grid.tick(period, ItemNum::new(n)).expect("a tick within the run"))
        .collect()
}

/// The grids that a writer was told, in order.
fn grids(told: &[Told]) -> Vec<SeriesGrid> {
    told.iter().filter_map(|t| if let Grid(grid) = t { Some(**grid) } else { None }).collect()
}

#[test]
fn a_writer_that_keeps_the_numbers_keeps_the_times_of_a_fractional_period() {
    let def = samples_def(1000, 3);
    let period = Ratio64::new(1000, 3).expect("a period");
    let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
    let source = vec![define(DescribeOwned::Track(def.clone())), samples(&def, 1, 3, grid)];
    let kept = grids(&told(&mut Pump::default(), Writer::default(), source));
    assert_eq!(kept.len(), 1, "one stretch");
    assert_eq!(ticks(&kept[0], period, 1, 3), [333, 666, 1000], "from sample 1 on");

    // sample 1 is lost, those after it are on the same grid
    let source = vec![
        define(DescribeOwned::Track(def.clone())),
        samples(&def, 0, 1, grid),
        gap(IQ, 1, 1),
        samples(&def, 2, 2, grid),
    ];
    let kept = grids(&told(&mut Pump::default(), Writer::default(), source));
    assert_eq!(kept.len(), 2, "the writer is told after the gap where the samples go on");
    assert_eq!(ticks(&kept[1], period, 2, 2), [666, 1000], "after the gap");
}

#[test]
fn samples_after_a_gap_stay_on_the_grid_of_those_before() {
    // one sample lost at a period of 1 to 1.5 ticks leaves no gap in time: only the same grid can go on there
    let def = samples_def(4, 3);
    let period = Ratio64::new(4, 3).expect("a period");
    let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
    let scaled = grid.rescaled(Magnitude::pow10(-3));
    for (name, writer, first) in [("kept", Writer::default(), 1), ("counted", Writer::counting(), 0)] {
        let source = vec![
            define(DescribeOwned::Track(def.clone())),
            samples(&def, 1, 1, grid),
            gap(IQ, 2, 1),
            samples(&def, 3, 3, grid),
            gap(IQ, 6, 1),
            samples(&def, 7, 1, scaled),
        ];
        let told = grids(&told(&mut Pump::default(), writer, source));
        assert_eq!(told.len(), 3, "{name}: one after each gap");
        assert!(told.iter().all(|g| g.same_grid(&told[0])), "{name}: {told:?}");
        assert_eq!(told[2].scale, scaled.scale, "{name}: the scale of the source");
        assert_eq!(told[0].tick(period, ItemNum::new(first)), Some(1), "{name}: the first sample at its time");
    }
}

#[test]
fn a_run_after_another_goes_in_order_and_is_written_from_its_beginning() {
    let definition = || define(made().definitions.swap_remove(1));
    let news = vec![
        definition(),
        events(5, &[50, 60]),
        end(EVENTS, 7),
        News::Restart(track(EVENTS)),
        definition(),
        events(0, &[10, 20]),
        end(EVENTS, 2),
    ];
    let script = Script { news: news.into(), closed: true };
    let mut by = ByTime::new(script, Bytes::new(1 << 20));
    let mut writer = Writer::default();
    let mut cx = Context::from_waker(Waker::noop());
    let pumped = Pump::default().poll(&mut cx, &mut by, &mut writer);
    assert!(matches!(pumped, Poll::Ready(Ok(()))), "all of it is there: {pumped:?}");
    let want = [Begin(5), Item(50), Item(60), End, Restart, Begin(0), Item(10), Item(20), End];
    assert_eq!(writer.told, want, "two runs with equal definitions, each with its own numbers, times and end");
    assert_eq!(by.out_of_order(), 0, "the times of the first run do not count for the second");
}
