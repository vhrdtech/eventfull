//! What an ask costs in a large project that is written to: entries come all the time, and each is a new version.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_home::{Answerer, Grant};
use eventfull_marks_api::{AskId, AskOwned, ClocksAskOwned, ClocksOfOwned, SessionId};
use eventfull_source_testkit::{World, all_lists, items, lane, marker};
use eventfull_testalloc::counts;
use exact_units::{Count, Nanos};

const NOW: Nanos<u64> = Nanos::new(0);

/// A project of `runs` closed runs and `user_items` user items beside a run still written.
struct Large {
    world: World,
    answerer: Answerer,
    user_items: u64,
}

/// What something cost the thread that did it.
#[derive(Debug, Clone, Copy)]
struct Cost {
    bytes: u64,
    time: Duration,
}

impl std::fmt::Display for Cost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes in {:?}", self.bytes, self.time)
    }
}

impl Large {
    fn new(runs: u64, user_items: u64) -> Self {
        let world = World::new();
        for seed in 1..=runs {
            world.begin(seed, 1, 0).close();
        }
        for n in 0..user_items {
            world.write(marker(world.item_id(n), Some(1), 3, "a note of some length, as people write them"));
        }
        let answerer = Answerer::new(Arc::clone(&world.store), SessionId([1; 16]), 4, NOW);
        Self { world, answerer, user_items }
    }

    /// An entry of the project.
    fn enter(&mut self) {
        let id = self.world.item_id(self.user_items);
        self.world.write(marker(id, Some(1), 4, "one more"));
        self.user_items += 1;
    }

    /// The whole answer to `ask`.
    fn ask(&self, ask: &AskOwned) -> Cost {
        let (before, start) = (counts().1, Instant::now());
        let mut giving = self.answerer.begin(AskId(1), ask, &[], NOW, &Grant::everything());
        while let Some(page) = self.answerer.next(&mut giving, NOW) {
            std::hint::black_box(page);
        }
        Cost { bytes: counts().1 - before, time: start.elapsed() }
    }

    /// The answer to `ask` after an entry, which the store has taken in already.
    fn ask_after_entry(&mut self, ask: &AskOwned) -> Cost {
        self.enter();
        // the tracks are made anew by the store, whoever asks first
        self.ask(&AskOwned::Clocks(ClocksAskOwned { clocks: ClocksOfOwned::Of(vec![]), rows: Count::new(1) }));
        self.ask(ask)
    }
}

/// The items of two lanes, one of them written now.
fn of_lanes() -> AskOwned {
    AskOwned::Items(items(&[lane(1), lane(2)]))
}

#[test]
fn an_ask_for_items_copies_no_state_of_the_project() {
    let cost = |runs, user_items| {
        let mut large = Large::new(runs, user_items);
        let _live = large.world.begin(1_000_000, 2, 0);
        large.ask_after_entry(&of_lanes());
        large.ask_after_entry(&of_lanes()).bytes
    };
    let (small, many_items, many_runs) = (cost(10, 10), cost(10, 1_000), cost(200, 10));
    assert!(many_items < small + 4_096, "{small} bytes, and {many_items} beside 1,000 user items");
    assert!(many_runs < small + 4_096, "{small} bytes, and {many_runs} beside 200 runs");
}

#[test]
fn the_numbers_of_a_project_are_counted_in_place() {
    let cost = |runs, user_items| {
        let mut large = Large::new(runs, user_items);
        large.ask(&AskOwned::Project);
        large.ask_after_entry(&AskOwned::Project).bytes
    };
    let (small, large) = (cost(10, 10), cost(200, 1_000));
    assert!(large < small + 1_024, "{small} bytes, and {large} beside 200 runs and 1,000 user items");
}

#[test]
fn a_list_asked_again_at_the_same_version_copies_no_state() {
    let large = Large::new(10, 1_000);
    for ask in all_lists().iter().filter(|a| matches!(***a, AskOwned::Runs(_))) {
        let (first, again) = (large.ask(ask), large.ask(ask));
        assert!(again.bytes <= first.bytes, "{first:?}, then {again:?}");
    }
}

#[test]
#[ignore = "CORE-289: to close a run takes longer the more there are, 10,000 of them some minutes"]
fn what_asks_cost_beside_ten_thousand_runs() {
    let mut large = Large::new(10_000, 1_000);
    let _live = large.world.begin(1_000_000, 2, 0);
    let mut asks: Vec<AskOwned> = all_lists().iter().map(|a| (**a).clone()).collect();
    asks.push(of_lanes());
    for ask in &asks {
        let costs: Vec<Cost> = (0..5).map(|_| large.ask_after_entry(ask)).collect();
        println!("after an entry {}, again {}: {ask:?}", costs[4], large.ask(ask));
    }
    large.enter();
    println!("with the tracks made anew {}", large.ask(&of_lanes()));
}
