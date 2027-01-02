//! The pages of [Answerer]: one version, within a message, nothing read again for a stamp that stands.

use std::num::NonZeroU32;
use std::sync::Arc;

use eventfull_core::{KeepRule, KeepWindow};
use eventfull_home::{Answerer, Giving, Grant};
use eventfull_marks_api::limits::{ANSWER_MAX, MESSAGE_MAX, PAGE_ROWS_MAX, SHOWS_MAX};
use eventfull_marks_api::{
    AskId, AskOwned, DropKind, Dropped, HoleKind, ItemsAskOwned, LaneEnd, MovedOwned, PageEnd, PageOwned, PartOwned, RecordHeldOwned,
    Refusal, RunRowOwned, SessionId, Stamp,
};
use eventfull_samples::keep::KeepSample;
use eventfull_source_testkit::{World, all_lists, items, lane, marker, runs};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use shrink_wrap::SerializeShrinkWrapOwned;

const NOW: Nanos<u64> = Nanos::new(0);
const HELD: Nanos<u64> = Nanos::new(30);

fn over(world: &World) -> Answerer {
    Answerer::new(Arc::clone(&world.store), SessionId([3; 16]), 2, HELD)
}

fn rest(answerer: &Answerer, giving: &mut Giving, now: Nanos<u64>) -> Vec<PageOwned> {
    std::iter::from_fn(|| answerer.next(giving, now)).collect()
}

fn pages(answerer: &Answerer, ask: &AskOwned, held: &[Option<Stamp>]) -> Vec<PageOwned> {
    rest(answerer, &mut answerer.begin(AskId(1), ask, held, NOW, &Grant::everything()), NOW)
}

fn starts(pages: &[PageOwned]) -> Vec<i64> {
    let parts = pages.iter().flat_map(|p| if let PartOwned::Items(parts) = &p.part { &parts[..] } else { &[] });
    parts.flat_map(|p| p.items.iter().map(|i| i.start.0)).collect()
}

/// A project whose first track takes more than one page.
fn long() -> (World, AskOwned, i64) {
    let world = World::new();
    let count = i64::try_from(PAGE_ROWS_MAX).expect("fits") + 100;
    world.closed(1, 1, 0..count);
    (world, AskOwned::Items(items(&[lane(1)])), count)
}

#[test]
fn pages_of_one_answer_are_of_one_version() {
    let (world, ask, count) = long();
    let answerer = over(&world);
    let mut giving = answerer.begin(AskId(1), &ask, &[], NOW, &Grant::everything());
    let first = answerer.next(&mut giving, NOW).expect("a page");
    assert_eq!(first.end, PageEnd::More);
    // the lane has other items now
    world.closed(2, 1, 0..3);
    let mut all = vec![first];
    all.extend(rest(&answerer, &mut giving, NOW));
    assert!(all.len() > 1 && all.iter().all(|p| p.at == all[0].at));
    assert_eq!(starts(&all), (0..count).collect::<Vec<_>>(), "as it was");
    let now = pages(&answerer, &ask, &[]);
    assert!(now[0].at.version > all[0].at.version);
    assert_eq!(starts(&now), [0, 1, 2]);
}

#[test]
fn a_page_of_a_version_let_go_is_refused_by_name() {
    let (world, ask, _) = long();
    let gone = |answerer: &Answerer, mut giving: Giving, now| {
        let rest = rest(answerer, &mut giving, now);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].part, PartOwned::Refused(Refusal::VersionGone));
    };
    let begun = |answerer: &Answerer| {
        let mut giving = answerer.begin(AskId(1), &ask, &[], NOW, &Grant::everything());
        assert_eq!(answerer.next(&mut giving, NOW).map(|p| p.end), Some(PageEnd::More));
        giving
    };
    let answerer = over(&world);
    let giving = begun(&answerer);
    answerer.let_go();
    gone(&answerer, giving, NOW);
    let giving = begun(&answerer);
    gone(&answerer, giving, Nanos::new(HELD.get() + 1));
    // past the limit the one longest unused goes
    let oldest = begun(&answerer);
    let held = [begun(&answerer), begun(&answerer)];
    gone(&answerer, oldest, NOW);
    for mut giving in held {
        assert!(rest(&answerer, &mut giving, NOW).iter().all(|p| matches!(p.part, PartOwned::Items(_))));
    }
}

#[test]
fn every_page_fits_a_message() {
    let world = World::new();
    world.closed(1, 1, 0..10_000);
    let mut run = world.begin(2, 3, 0);
    run.push(2, 0..9000, &[1; 130]);
    run.push(3, 0..3, &vec![2; 1 << 20]);
    let run = run.close();
    world.show_one(run, 2);
    world.show_one(run, 3);
    for seed in 10..40 {
        world.begin(seed, 0, 200_000).close();
    }
    let mut asks = all_lists();
    asks.push(Arc::new(AskOwned::Items(items(&[lane(1), lane(2), lane(3)]))));
    let answerer = over(&world);
    for ask in asks {
        let pages = pages(&answerer, &ask, &[]);
        let sizes: Vec<usize> = pages.iter().map(|p| p.to_ww_bytes_owned().expect("encodes").len()).collect();
        // what a message has around a page
        assert!(sizes.iter().all(|s| s + 32 <= MESSAGE_MAX.get() as usize), "{ask:?}: {sizes:?}");
        assert_eq!(pages.iter().filter(|p| p.end == PageEnd::More).count(), pages.len() - 1);
    }
}

#[test]
fn an_answer_that_stands_is_not_given_again() {
    let world = World::new();
    world.closed(1, 2, 0..10);
    world.write(marker(world.item_id(1), Some(1), 3, "x"));
    let answerer = over(&world);
    for ask in all_lists() {
        let first = pages(&answerer, &ask, &[]);
        let stamp = first.last().and_then(|p| p.stamp);
        assert!(stamp.is_some());
        let again = pages(&answerer, &ask, &[stamp]);
        assert_eq!(again.iter().map(|p| &p.part).collect::<Vec<_>>(), [&PartOwned::Same], "{ask:?}");
    }
    let ask = AskOwned::Items(items(&[lane(1), lane(2)]));
    let ends = |pages: &[PageOwned]| match &pages[0].part {
        PartOwned::Items(parts) => parts.iter().map(|p| p.end).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let first = ends(&pages(&answerer, &ask, &[]));
    let [LaneEnd::Whole(one), LaneEnd::Whole(two)] = first[..] else {
        panic!("{first:?}")
    };
    assert_eq!(ends(&pages(&answerer, &ask, &[Some(one), None])), [LaneEnd::Same(one), LaneEnd::Whole(two)]);
}

/// The bytes of `pages` as messages have them, and how the last ends.
fn whole(pages: &[PageOwned]) -> (usize, PageEnd) {
    let bytes = pages.iter().map(|p| p.to_ww_bytes_owned().expect("encodes").len()).sum();
    (bytes, pages.last().expect("one at least").end)
}

#[test]
fn an_answer_ends_at_its_bytes_and_says_so() {
    let world = World::new();
    let mut run = world.begin(1, 2, 0);
    run.push(1, 0..400, &vec![7; 50_000]);
    run.push(2, 0..3, b"after it");
    world.show(run.close());
    for seed in 10..110 {
        world.begin(seed, 0, 200_000).close();
    }
    let answerer = over(&world);
    let of_items = AskOwned::Items(ItemsAskOwned { head: None, ..items(&[lane(1), lane(2)]) });
    let given = pages(&answerer, &of_items, &[]);
    let (bytes, end) = whole(&given);
    assert!(bytes <= ANSWER_MAX && bytes > ANSWER_MAX / 2, "{bytes}");
    assert_eq!(end, PageEnd::Cut);
    let count = starts(&given).len();
    assert!(count > 100 && count < 400, "{count}");
    let PartOwned::Items(parts) = &given.last().expect("one").part else {
        panic!("no items")
    };
    assert_eq!(parts.iter().map(|p| p.end).collect::<Vec<_>>(), [LaneEnd::Cut; 2], "the lane after it too");

    let given = pages(&answerer, &AskOwned::Runs(runs()), &[]);
    let (bytes, end) = whole(&given);
    assert!(bytes <= ANSWER_MAX && bytes > ANSWER_MAX / 2, "{bytes}");
    assert_eq!(end, PageEnd::Cut);
}

/// The only run of the list of all runs.
fn only_run(answerer: &Answerer) -> RunRowOwned {
    let pages = pages(answerer, &AskOwned::Runs(runs()), &[]);
    match &pages[0].part {
        PartOwned::Runs(rows) if rows.len() == 1 => rows[0].clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_record_too_large_for_a_row_is_told_by_its_size() {
    let world = World::new();
    world.begin(1, 1, 800_000).close();
    let RecordHeldOwned::TooLarge(len) = only_run(&over(&world)).record else {
        panic!("it is given")
    };
    assert!(len.get() > 800_000);
}

#[test]
fn a_run_in_more_lanes_than_a_row_names_says_how_many() {
    const MORE: usize = 6;
    let world = World::new();
    let tracks = u32::try_from(SHOWS_MAX + MORE).expect("fits");
    let mut run = world.begin(1, tracks, 0);
    let answerer = over(&world);
    answerer.moves();
    (1..=tracks).for_each(|n| run.push(n, 0..1, b"x"));
    let (at, moves) = answerer.moves();
    assert_eq!(moves.news(at).tracks, MovedOwned::Any, "nor does news name as many");
    world.show(run.close());
    let row = only_run(&answerer);
    assert_eq!((row.shows.len(), row.more_shows.get() as usize), (SHOWS_MAX, MORE));
}

/// What went of a track under a rule that leaves an overview or none, and what the store has of it.
fn dropped(with_overview: bool) -> (Vec<Dropped>, usize) {
    let mut sample = KeepSample::new().expect("recorded");
    let window = KeepWindow { age: None, bytes: Some(Bytes::new(1 << 20)) };
    let rule = KeepRule {
        overview: with_overview,
        ..KeepRule::new(window, Bytes::new(1), Bytes::new(64 << 20))
    };
    let key = (sample.run(), sample.track);
    sample.store.set_keep_rule(None, key, rule).expect("a rule");
    sample.push(5_000).expect("pushed");
    let answerer = Answerer::new(Arc::clone(&sample.store), SessionId([3; 16]), 2, HELD);
    let pages = pages(&answerer, &AskOwned::Items(items(&[sample.track.into()])), &[]);
    let parts = pages.iter().flat_map(|p| if let PartOwned::Items(parts) = &p.part { &parts[..] } else { &[] });
    let holes = parts
        .flat_map(|p| &p.holes)
        .filter_map(|h| if let HoleKind::Dropped(d) = h.why { Some(d) } else { None });
    let every = TickSpan::new(Tick(0), sample.edge()).expect("ordered");
    (holes.collect(), sample.store.overview(key, every, NonZeroU32::MIN).spans().len())
}

#[test]
fn what_a_rule_dropped_says_whether_an_overview_is_left() {
    for with_overview in [true, false] {
        let (holes, spans) = dropped(with_overview);
        assert_ne!(holes.len(), 0);
        assert_eq!(spans > 0, with_overview, "as the store has it");
        for hole in holes {
            assert!(matches!(hole.why, DropKind::PastWindow(_)) && hole.first < hole.end, "{hole:?}");
            assert_eq!(hole.has_overview, with_overview, "{hole:?}");
        }
    }
}
