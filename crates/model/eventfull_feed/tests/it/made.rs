//! A run made up for the tests: one track of events and one of samples, as a source.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed::{Begin, Cut, CutLimits, CutPart, Cutter, EventItems, Source, Supply, SupplyBlock, TrackForm};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Late, Mark};
use eventfull_time::Tick;
use exact_units::MagnitudeOf;
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockDefOwned, ClockNum, DescribeOwned, ElementDesc, Ends, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment,
    SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};

pub const EVENTS: u32 = 1;
pub const IQ: u32 = 2;
/// Events that are gone: the source says a gap for them
pub const LOST: Range<u64> = 300..340;
/// The sample at which a new stretch starts
pub const STRETCH: u64 = 700;
/// What a block of a [MadeSource] is at most, whatever the other side takes
const CUT_MAX: CutLimits = CutLimits { block_max: 4096, unpacked_max: 1 << 20 };

pub struct Made {
    pub definitions: Vec<DescribeOwned>,
    pub events: EventItems,
    pub samples: Vec<i16>,
}

pub fn track(n: u32) -> TrackNum {
    TrackNum::new(n)
}

fn def(number: u32, name: &str, items: ItemsOwned, kind: TrackKindOwned) -> DescribeOwned {
    DescribeOwned::Track(TrackDefOwned {
        number: track(number),
        key: track_key(0xfeed, &[Segment::Name(name)]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: name.into(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    })
}

pub fn made() -> Made {
    let clock = DescribeOwned::Clock(ClockDefOwned {
        number: ClockNum::new(1),
        key: ww_tape::ClockKey::new(1),
        rate: eventfull_time::Rate::new(Magnitude::pow10(9)),
        resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
        origin: ww_tape::ClockOrigin::Boot,
        label: "host".into(),
        owner: [0; 32],
    });
    let element = |s| ItemsOwned::Numbers { element: ElementDesc::of_scalar(s, 1), unit: None };
    let grid = GridDefOwned {
        channels: UNib32(2),
        period: Ratio64::new(8, 1).expect("a period"),
        scale: Magnitude::ONE,
        summaries: None,
        media: None,
        axes: vec![],
    };
    let mut events = EventItems::default();
    for i in 0..1000_u32 {
        let payload = i.to_le_bytes().repeat(usize::try_from(i % 7).expect("small"));
        events.starts.push(i64::from(i) * 10);
        events.ends.push(i64::from(i) * 10 + i64::from(i % 5));
        events.flags.push(i % 3);
        events.lengths.push(u32::try_from(payload.len()).expect("small"));
        events.payload.extend(payload);
    }
    let definitions = vec![
        clock,
        def(
            EVENTS,
            "events",
            element(Scalar::U8),
            TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        ),
        def(IQ, "iq", element(Scalar::I16), TrackKindOwned::Series(grid)),
    ];
    Made { definitions, events, samples: (0..4000).collect() }
}

pub fn record(definition: &DescribeOwned) -> Vec<u8> {
    definition.to_ww_bytes_owned().expect("a definition encodes")
}

/// The blocks of `cut`, in which no item is too large for one.
pub fn blocks_of(cut: Cut) -> Vec<SupplyBlock> {
    let block = |part| match part {
        CutPart::Block(block) => block,
        CutPart::TooLarge { track, items } => panic!("track {track:?}: items {items:?} are too large"),
    };
    cut.into_iter().map(block).collect()
}

/// The grid that sample `item` lies on.
pub fn grid_of(item: u64) -> SeriesGrid {
    if item < STRETCH {
        SeriesGrid::start(0, 0, Magnitude::ONE)
    } else {
        SeriesGrid::start(STRETCH, 9000, Magnitude::ONE)
    }
}

/// Supplies a [Made] in runs of `step` items, the two tracks in turn.
pub struct MadeSource {
    made: Made,
    step: u64,
    cutter: Cutter,
    /// The next item of the events and of the samples; None once ended
    next: [Option<u64>; 2],
    ready: VecDeque<Supply>,
    /// What the other side has, by track
    pub taken: [u64; 2],
}

impl MadeSource {
    pub fn new(step: u64) -> Self {
        Self {
            made: made(),
            step,
            cutter: Cutter::new(CUT_MAX),
            next: [None; 2],
            ready: VecDeque::new(),
            taken: [0; 2],
        }
    }

    fn form(&self, at: usize) -> TrackForm {
        TrackForm::read(&record(&self.made.definitions[at])).expect("a track that a feed carries")
    }

    fn blocks(&mut self, cut: Cut) {
        self.ready.extend(blocks_of(cut).into_iter().map(Supply::Block));
    }

    fn some_events(&mut self) {
        let Some(at) = self.next[0] else { return };
        if at == 1000 {
            self.ready.push_back(late(at));
            self.ready.push_back(end(EVENTS, at));
            self.next[0] = None;
            return;
        }
        if LOST.contains(&at) {
            let gap = Gap {
                track: track(EVENTS),
                first_item: ItemNum::new(at),
                items: LOST.end - at,
                cause: GapCause::MemoryLimit,
            };
            self.ready.push_back(Supply::Gap(gap));
            self.next[0] = Some(LOST.end);
            return;
        }
        let until = (at + self.step).min(if at < LOST.start { LOST.start } else { 1000 });
        let range = usize::try_from(at).expect("small")..usize::try_from(until).expect("small");
        let items = self.made.events.part(range).expect("items there are");
        let form = self.form(1);
        let blocks = self.cutter.events(&form, ItemNum::new(at), &items).expect("items that cut");
        self.blocks(blocks);
        let until_tick = Tick(i64::try_from(until * 10).expect("small"));
        self.ready.push_back(Supply::Mark(Mark { track: track(EVENTS), until: until_tick }));
        self.ready.push_back(late(until));
        self.next[0] = Some(until);
    }

    fn some_samples(&mut self) {
        let Some(at) = self.next[1] else { return };
        if at == 2000 {
            self.ready.push_back(end(IQ, at));
            self.next[1] = None;
            return;
        }
        let until = (at + self.step).min(if at < STRETCH { STRETCH } else { 2000 });
        let range = usize::try_from(at * 2).expect("small")..usize::try_from(until * 2).expect("small");
        let form = self.form(2);
        let blocks = self.cutter.samples(&form, (ItemNum::new(at), grid_of(at)), &self.made.samples[range]);
        self.blocks(blocks.expect("samples that cut"));
        self.next[1] = Some(until);
    }
}

/// One item of a hundred came too late, up to event `at`.
fn late(at: u64) -> Supply {
    Supply::Late(Late { track: track(EVENTS), items: at / 100 })
}

fn end(number: u32, items: u64) -> Supply {
    Supply::End(EndOwned {
        track: track(number),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

impl Source for MadeSource {
    type Error = Infallible;

    fn begin(&mut self, begin: &Begin) -> Result<(), Infallible> {
        let next = |n| begin.go_on.iter().find(|p| p.track == track(n)).map_or(0, |p| p.item.get());
        self.next = [Some(next(EVENTS)), Some(next(IQ))];
        let takes = CutLimits::of(&begin.limits);
        self.cutter = Cutter::new(CutLimits {
            block_max: takes.block_max.min(CUT_MAX.block_max),
            unpacked_max: takes.unpacked_max.min(CUT_MAX.unpacked_max),
        });
        self.ready = self.made.definitions.iter().map(|d| Supply::Define(Arc::from(record(d)))).collect();
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
        if self.ready.is_empty() {
            self.some_events();
            self.some_samples();
        }
        Poll::Ready(Ok(self.ready.pop_front()))
    }

    fn wake_at(&self) -> Option<Duration> {
        None
    }

    fn taken(&mut self, number: TrackNum, next_item: ItemNum) {
        let slot = usize::from(number != track(EVENTS));
        assert!(self.taken[slot] <= next_item.get(), "what was taken does not go back");
        self.taken[slot] = next_item.get();
    }
}
