//! Every rule of a job with recordings, broken once on the module's side and once on the host's.

use core::time::Duration;

use eventfull_feed_api::HowOwned;
use eventfull_reader_api::{
    FRAME_WAIT_MAX, FeedBreach, FoundOwned, LeftOutOwned, NextOwned, ROOM_FRAMES_MAX, ReadBreach, RestOwned, Short, TrackBreach,
};
use eventfull_table_api::{BlockOwned, Breach, CellsOwned, IDLE_STEPS_MAX, What};
use eventfull_time::{Clock, Rate, Tick};
use ww_tape::{ClockNum, ItemNum, Magnitude, TrackNum};

use crate::messages::table;
use crate::recordings::{BANK, BYTES, ITEMS, SAMPLES, STATED, clock, found, recording, wanted};
use crate::sides::{Frame, SIDES, Side, Sided, Turn, WORK, define, done, end, open, room, turn, with_rows};

const PERIOD: i64 = 1_000_000;

fn run(side: Side, recordings: &[(u16, &[TrackNum])], turns: &[Turn]) -> Result<(), ReadBreach> {
    let mut sided = Sided::new(side, found(), &wanted(recordings));
    turns.iter().try_for_each(|turn| sided.turn(turn))
}

/// Both sides find `breach` in a job with these recordings.
#[track_caller]
fn both(recordings: &[(u16, &[TrackNum])], turns: &[Turn], breach: FeedBreach) {
    for side in SIDES {
        assert_eq!(run(side, recordings, turns), Err(breach.into()), "{side:?}");
    }
}

/// What both sides find in the frames of one track, written after its definition.
#[track_caller]
fn both_in(track: TrackNum, frames: Vec<Frame>, how: TrackBreach) {
    let frames = [define(track), frames].concat();
    both(&[(0, &[track])], &[turn(vec![], open(0)), turn(frames, WORK)], FeedBreach::Track { track, how });
}

fn all(track: TrackNum, items: u64) -> Vec<Frame> {
    [define(track), vec![Frame::Items(track, 0, items, PERIOD * 9)], end(track, items)].concat()
}

/// A recording that comes whole in one turn.
fn whole(recording: u16) -> [Turn; 2] {
    let frames = all(SAMPLES, STATED);
    let until = frames.len() as u64;
    [turn(vec![], open(recording)), turn(frames, room(until))]
}

/// A job with one recording that ended after `items` samples, and what it says at the end.
fn ended_after(items: u64, short: Vec<Short>) -> [Turn; 3] {
    let rest = RestOwned {
        left_out: vec![LeftOutOwned { text: "The file ends early.".to_owned(), at: None }],
        short,
        ..RestOwned::default()
    };
    let frames = all(SAMPLES, items);
    let until = frames.len() as u64;
    [
        turn(vec![], open(0)),
        turn(frames, room(until)),
        turn(vec![], NextOwned::Done(rest)),
    ]
}

const fn short(recording: u16, track: TrackNum, left_out: u16) -> Short {
    Short { recording, track, left_out }
}

const ONE: &[(u16, &[TrackNum])] = &[(0, &[SAMPLES])];
const TWO: &[(u16, &[TrackNum])] = &[(0, &[SAMPLES]), (2, &[SAMPLES])];

#[test]
fn recordings_come_one_after_another_on_both_sides() {
    let [first, second, third, fourth] = [define(SAMPLES), define(BYTES), end(SAMPLES, 10), end(BYTES, u64::MAX)];
    let mut twice = second.clone();
    let Frame::Define(def) = &mut twice[1] else {
        panic!("a definition")
    };
    def.defined_twice = true;
    let turns = [
        turn(vec![], WORK),
        turn(vec![], open(0)),
        // more than is written: the rest is under way, and nothing of it has to be asked for
        turn([first, second].concat(), room(2)),
        turn([twice, vec![Frame::Gap(SAMPLES, 0, 3), Frame::Items(SAMPLES, 3, 4, 6 * PERIOD)]].concat(), room(7)),
        turn(vec![Frame::Gap(SAMPLES, 7, 3), Frame::Gap(BYTES, 0, u64::MAX)], WORK),
        turn(vec![third[0].clone(), fourth[0].clone(), Frame::Finish], room(13)),
        turn(vec![], open(2)),
        turn(all(ITEMS, 1000), room(5)),
        turn(vec![], done()),
    ];
    for side in SIDES {
        assert_eq!(run(side, &[(0, &[SAMPLES, BYTES]), (2, &[ITEMS])], &turns), Ok(()), "{side:?}");
    }
}

#[test]
fn a_recording_opens_only_when_it_is_the_next_one_wanted() {
    let undue = |recording| FeedBreach::NotDue { recording };
    both(TWO, &[turn(vec![], open(1))], undue(1));
    both(TWO, &[turn(vec![], open(2))], undue(2));
    both(TWO, &[turn(vec![], open(9))], undue(9));
    let [opened, written] = whole(0);
    both(TWO, &[opened.clone(), written.clone(), turn(vec![], open(0))], undue(0));
    both(ONE, &[opened, written, turn(vec![], open(1))], undue(1));
}

#[test]
fn a_track_is_defined_as_it_was_said() {
    let track = |track, how| FeedBreach::Track { track, how };
    let opened = turn(vec![], open(0));
    both(ONE, &[opened.clone(), turn(define(BYTES), WORK)], track(BYTES, TrackBreach::Unasked));
    let mut other = recording().tracks[0].def.clone();
    other.label.push('x');
    both(
        ONE,
        &[opened.clone(), turn(vec![Frame::Define(Box::new(other))], WORK)],
        track(SAMPLES, TrackBreach::Definition),
    );
    let early = turn(vec![Frame::Items(SAMPLES, 0, 1, 0)], WORK);
    both(ONE, &[opened.clone(), early], track(SAMPLES, TrackBreach::Undefined));

    let mut fast = clock().clock;
    fast.rate = Rate::new(Magnitude::pow10(12));
    let fast = Clock::try_from(&fast).expect("a clock");
    let number = ClockNum::new(1);
    both(
        ONE,
        &[opened.clone(), turn(vec![Frame::Clock(number, Box::new(fast))], WORK)],
        FeedBreach::Clock { clock: number },
    );
    let second = ClockNum::new(2);
    let clock = Clock::try_from(&clock().clock).expect("a clock");
    both(
        ONE,
        &[opened, turn(vec![Frame::Clock(second, Box::new(clock))], WORK)],
        FeedBreach::Clock { clock: second },
    );
}

#[test]
fn more_than_the_file_states_is_a_breach_at_once() {
    let many = TrackBreach::TooMany { stated: STATED };
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, STATED + 1, 0)], many);
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, STATED, 0), Frame::Gap(SAMPLES, STATED, 1)], many);
    both_in(SAMPLES, vec![Frame::Gap(SAMPLES, 0, STATED + 1)], many);
}

#[test]
fn fewer_than_the_file_states_need_a_reason() {
    let missing = FeedBreach::Short { recording: 0, track: SAMPLES };
    both(ONE, &ended_after(9, vec![]), missing);
    for side in SIDES {
        assert_eq!(run(side, ONE, &ended_after(9, vec![short(0, SAMPLES, 0)])), Ok(()), "{side:?}");
    }
}

#[test]
fn a_reason_is_for_a_track_that_is_short_and_given_once() {
    let excuse = |recording, track| FeedBreach::Excuse { recording, track };
    both(ONE, &ended_after(STATED, vec![short(0, SAMPLES, 0)]), excuse(0, SAMPLES));
    both(ONE, &ended_after(9, vec![short(0, BYTES, 0)]), excuse(0, BYTES));
    both(ONE, &ended_after(9, vec![short(1, SAMPLES, 0)]), excuse(1, SAMPLES));
    both(ONE, &ended_after(9, vec![short(0, SAMPLES, 1)]), excuse(0, SAMPLES));
    both(ONE, &ended_after(9, vec![short(0, SAMPLES, 0); 2]), excuse(0, SAMPLES));
}

#[test]
fn an_estimate_and_an_unknown_amount_limit_nothing() {
    for (track, items) in [(ITEMS, 0), (ITEMS, 1 << 50), (BYTES, 0), (BYTES, 1 << 50)] {
        let items_or_none = if items == 0 {
            vec![]
        } else {
            vec![Frame::Items(track, 0, items, 0)]
        };
        let frames = [define(track), items_or_none, end(track, items)].concat();
        let until = frames.len() as u64;
        let turns = [turn(vec![], open(0)), turn(frames, room(until)), turn(vec![], done())];
        for side in SIDES {
            assert_eq!(run(side, &[(0, &[track])], &turns), Ok(()), "{side:?}: {items} of {track:?}");
        }
    }
}

#[test]
fn a_module_waits_for_a_count_that_can_come() {
    let opened = turn(vec![], open(0));
    // two frames are written; the module's side knows of none taken yet, the host's either
    let named = |until| [opened.clone(), turn(define(SAMPLES), room(until))];
    both(ONE, &named(0), FeedBreach::Room { until: 0, before: 0, most: ROOM_FRAMES_MAX });
    let far = ROOM_FRAMES_MAX + 1;
    both(ONE, &named(far), FeedBreach::Room { until: far, before: 0, most: ROOM_FRAMES_MAX });
    both(ONE, &named(u64::MAX), FeedBreach::Room { until: u64::MAX, before: 0, most: ROOM_FRAMES_MAX });
    let again = [opened.clone(), turn(define(SAMPLES), room(2)), turn(vec![], room(2))];
    both(ONE, &again, FeedBreach::Room { until: 2, before: 2, most: ROOM_FRAMES_MAX + 2 });
    let [_, written] = whole(0);
    let past = [opened, written, turn(vec![], room(6))];
    both(ONE, &past, FeedBreach::Room { until: 6, before: 5, most: 5 });
    both(ONE, &[turn(vec![], room(1))], FeedBreach::NoFeed);
}

#[test]
fn a_wait_for_frames_that_never_come_ends_when_the_feed_does() {
    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(ONE));
        sided.turn(&turn(vec![], open(0))).expect("due");
        let frames = all(SAMPLES, STATED);
        sided.answer(&turn(frames, room(6))).expect("it may still write one");
        assert_eq!(sided.taken(), Err(FeedBreach::Unmet { until: 6, taken: 5 }.into()), "{side:?}");
    }
}

#[test]
fn the_count_of_an_earlier_attach_plays_no_part_in_the_next() {
    let [opened, written] = whole(0);
    let [opened_next, _] = whole(2);
    let next = turn(define(SAMPLES), room(1));
    for side in SIDES {
        let turns = [opened.clone(), written.clone(), opened_next.clone(), next.clone()];
        assert_eq!(run(side, TWO, &turns), Ok(()), "{side:?}: 1 is below the 5 of the attach before");
    }
    let zero = turn(define(SAMPLES), room(0));
    both(
        TWO,
        &[opened, written, opened_next, zero],
        FeedBreach::Room { until: 0, before: 0, most: ROOM_FRAMES_MAX },
    );
}

#[test]
fn a_job_that_turns_in_circles_ends() {
    let steps = u64::from(IDLE_STEPS_MAX) + 10;
    let many = turn(vec![Frame::Items(SAMPLES, 0, 1, 0)], WORK);
    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(ONE));
        sided.turn(&turn(vec![], open(0))).expect("due");
        sided.turn(&turn(define(SAMPLES), WORK)).expect("due");
        sided.turn(&many).expect("due");
        sided.check.frames(steps * 2).expect("the frames of blocks in parts");
        // each count is above the one before and was met long ago
        let ended = (1..=steps).find_map(|until| {
            let answered = sided.check.step(&turn(vec![], room(until)).step);
            answered.and_then(|()| sided.check.take()).err().map(|breach| (until, breach))
        });
        // the first of them follows the frames that were taken
        assert_eq!(ended, Some((u64::from(IDLE_STEPS_MAX) + 1, Breach::Idle.into())), "{side:?}");
    }
}

#[test]
fn frames_that_are_taken_count_as_progress() {
    let steps = u64::from(IDLE_STEPS_MAX) + 10;
    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(&[(0, &[BYTES])]));
        sided.turn(&turn(vec![], open(0))).expect("due");
        sided.turn(&turn(define(BYTES), WORK)).expect("due");
        for n in 0..steps {
            let until = n + 3;
            let next = if n % 2 == 0 { room(until) } else { WORK };
            sided
                .turn(&turn(vec![Frame::Items(BYTES, n, 1, 0)], next))
                .unwrap_or_else(|e| panic!("{side:?}, step {n}: {e}"));
        }
    }
}

#[test]
fn a_recording_is_over_only_once_all_of_it_was_taken() {
    let not_whole = |recording| FeedBreach::NotWhole { recording };
    let opened = turn(vec![], open(0));
    let unfinished = turn([define(SAMPLES), vec![Frame::Items(SAMPLES, 0, STATED, 0)]].concat(), WORK);
    both(TWO, &[opened.clone(), unfinished.clone(), turn(vec![], open(2))], not_whole(0));
    both(ONE, &[opened.clone(), unfinished.clone(), turn(vec![], done())], not_whole(0));
    // it finishes and does not wait for the host
    both(ONE, &[opened.clone(), unfinished.clone(), turn(end(SAMPLES, STATED), done())], not_whole(0));
    // a track that was wanted has no end
    both(&[(0, &[SAMPLES, BYTES])], &[opened.clone(), whole(0)[1].clone()], not_whole(0));
    // the second one never comes
    let [_, written] = whole(0);
    both(TWO, &[opened.clone(), written, turn(vec![], done())], not_whole(2));
    both(TWO, &[turn(vec![], done())], not_whole(0));

    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(ONE));
        sided.turn(&opened).expect("due");
        sided.answer(&turn(all(SAMPLES, STATED), room(5))).expect("due");
        sided.check.frames(5).expect("all of them");
        let broken = sided.check.clone().ended(0, false);
        assert_eq!(broken, Err(not_whole(0).into()), "{side:?}: the link broke");
        assert_eq!(sided.check.ended(2, true), Err(not_whole(2).into()), "{side:?}: another recording");
    }
}

#[test]
fn a_host_waits_ten_seconds_for_a_frame_that_was_promised() {
    let silent = FeedBreach::Silent { until: 9, taken: 2 };
    both(ONE, &[turn(vec![], open(0)), turn(define(SAMPLES), room(9))], silent);
    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(ONE));
        sided.turn(&turn(vec![], open(0))).expect("due");
        sided.answer(&turn(define(SAMPLES), room(2))).expect("due");
        assert!(sided.check.waited(FRAME_WAIT_MAX).is_err(), "{side:?}: none was taken yet");
        assert_eq!(sided.check.waited(Duration::from_nanos(9_999_999_999)), Ok(()));
        sided.taken().expect("both of them");
        assert_eq!(sided.check.waited(Duration::MAX), Ok(()), "{side:?}: then the host is late itself");
    }
}

#[test]
fn items_and_gaps_follow_on_each_other() {
    let order = |item, next| TrackBreach::Order { item: ItemNum::new(item), next: ItemNum::new(next) };
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 1, 1, 0)], order(1, 0));
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, 3, 0), Frame::Gap(SAMPLES, 4, 1)], order(4, 3));
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, 3, 0), Frame::Gap(SAMPLES, 2, 1)], order(2, 3));
    both_in(SAMPLES, vec![Frame::Gap(SAMPLES, 0, 0)], TrackBreach::Empty);
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, 0, 0)], TrackBreach::Empty);
    both_in(SAMPLES, vec![Frame::Items(SAMPLES, 0, 3, 0), end(SAMPLES, 4).remove(0)], order(4, 3));
    both_in(BYTES, vec![end(BYTES, 0).remove(0), Frame::Items(BYTES, 0, 1, 0)], TrackBreach::Over);
    both_in(BYTES, vec![end(BYTES, 0).remove(0), end(BYTES, 0).remove(0)], TrackBreach::Over);
    both_in(BYTES, vec![Frame::End(BYTES, 0, HowOwned::Cancelled)], TrackBreach::Unfinished);
    both_in(BYTES, vec![Frame::End(BYTES, 0, HowOwned::Failed("no".to_owned()))], TrackBreach::Unfinished);
}

#[test]
fn the_number_and_the_time_of_an_item_stay_in_range() {
    both_in(BYTES, vec![Frame::Gap(BYTES, 0, u64::MAX), Frame::Gap(BYTES, u64::MAX, 1)], TrackBreach::Range);
    both_in(BYTES, vec![Frame::Items(BYTES, 0, 5, 0), Frame::Gap(BYTES, 5, u64::MAX)], TrackBreach::Range);
    // two samples more reach past the last tick, where one does not
    let late = Frame::Items(SAMPLES, 0, 1, i64::MAX - PERIOD);
    both_in(SAMPLES, vec![late.clone(), Frame::Gap(SAMPLES, 1, 2)], TrackBreach::Range);
    let last = [
        turn(vec![], open(0)),
        turn([define(SAMPLES), vec![late, Frame::Gap(SAMPLES, 1, 1)]].concat(), WORK),
    ];
    for side in SIDES {
        assert_eq!(run(side, ONE, &last), Ok(()), "{side:?}");
    }
    // the file states nothing, so only the time can stop a gap at the start
    let mut unstated = found();
    unstated.recordings[0].tracks[0].amount = None;
    for side in SIDES {
        let mut sided = Sided::new(side, unstated.clone(), &wanted(ONE));
        sided.turn(&turn(vec![], open(0))).expect("due");
        let gap = [define(SAMPLES), vec![Frame::Gap(SAMPLES, 0, 1 << 62)]].concat();
        let how = TrackBreach::Range;
        assert_eq!(sided.turn(&turn(gap, WORK)), Err(FeedBreach::Track { track: SAMPLES, how }.into()), "{side:?}");
    }
}

#[test]
fn a_bank_goes_on_by_its_time_and_counts_its_changes() {
    let levels = |first, count, span| Frame::Levels(BANK, first, count, span);
    let good = [
        turn(vec![], open(0)),
        turn(
            [
                define(BANK),
                // nothing changes in the second, and the gap after the third has no count
                vec![
                    levels(0, 3, (5, 9)),
                    levels(3, 0, (9, 12)),
                    levels(3, 1, (12, 13)),
                    Frame::Gap(BANK, 4, 0),
                ],
                vec![levels(4, 2, (20, i64::MAX)), Frame::Gap(BANK, 6, 0)],
                end(BANK, 6),
            ]
            .concat(),
            room(10),
        ),
        turn(vec![], done()),
    ];
    for side in SIDES {
        assert_eq!(run(side, &[(0, &[BANK])], &good), Ok(()), "{side:?}");
    }
    let order = |item, next| TrackBreach::Order { item: ItemNum::new(item), next: ItemNum::new(next) };
    let time = |from, to| TrackBreach::Time { from: Tick(from), to: Tick(to) };
    both_in(BANK, vec![levels(1, 1, (0, 1))], order(1, 0));
    both_in(BANK, vec![levels(0, 2, (0, 1)), levels(1, 0, (1, 2))], order(1, 2));
    both_in(BANK, vec![levels(0, 2, (0, 1)), Frame::Gap(BANK, 1, 0)], order(1, 2));
    both_in(BANK, vec![levels(0, 2, (0, 1)), end(BANK, 3).remove(0)], order(3, 2));
    both_in(BANK, vec![levels(0, 1, (4, 4))], time(4, 4));
    both_in(BANK, vec![levels(0, 1, (4, 3))], time(4, 3));
    both_in(BANK, vec![levels(0, 1, (0, 5)), levels(1, 1, (4, 6))], time(4, 6));
    both_in(BANK, vec![levels(0, 1, (0, 5)), Frame::Gap(BANK, 1, 0), levels(1, 1, (4, 6))], time(4, 6));
    both_in(BANK, vec![levels(0, u64::MAX, (0, 5)), levels(u64::MAX, 1, (5, 6))], TrackBreach::Range);
    both_in(BANK, vec![end(BANK, 0).remove(0), levels(0, 1, (0, 1))], TrackBreach::Over);
}

#[test]
fn what_comes_is_of_the_kind_of_its_track() {
    both_in(BANK, vec![Frame::Items(BANK, 0, 1, 0)], TrackBreach::Kind);
    both_in(BANK, vec![Frame::Gap(BANK, 0, 1)], TrackBreach::Kind);
    both_in(SAMPLES, vec![Frame::Levels(SAMPLES, 0, 1, (0, 1))], TrackBreach::Kind);
    both_in(BYTES, vec![Frame::Levels(BYTES, 0, 1, (0, 1))], TrackBreach::Kind);
}

#[test]
fn rows_come_before_the_first_recording_only() {
    let mixed = FoundOwned { parts: vec![table("a", Some(2)), table("b", None)], ..found() };
    let rows = |table, rows| BlockOwned { table, columns: vec![CellsOwned::numbers(vec![1.0; rows])] };
    let mut wanted = wanted(TWO);
    wanted.parts = vec![0, 1];
    let run = |side, turns: &[Turn]| {
        let mut sided = Sided::new(side, mixed.clone(), &wanted);
        turns.iter().try_for_each(|turn| sided.turn(turn))
    };
    let [opened, written] = whole(0);
    let first = with_rows(turn(vec![], WORK), rows(0, 2));
    let good = [first.clone(), with_rows(opened.clone(), rows(1, 7)), written.clone()];
    for side in SIDES {
        assert_eq!(run(side, &good), Ok(()), "{side:?}");
        let undue = Err(Breach::OutOfTurn.into());
        let while_open = [first.clone(), opened.clone(), with_rows(turn(define(SAMPLES), WORK), rows(1, 1))];
        assert_eq!(run(side, &while_open), undue, "{side:?}");
        let between = [
            first.clone(),
            opened.clone(),
            written.clone(),
            with_rows(turn(vec![], open(2)), rows(1, 1)),
        ];
        assert_eq!(run(side, &between), undue, "{side:?}");
        let early = Breach::Short { rows: 0, said: 2 };
        assert_eq!(run(side, core::slice::from_ref(&opened)), Err(early.into()), "{side:?}: a table is not whole yet");
    }
}

#[test]
fn a_host_that_breaks_the_contract_is_told_so() {
    for side in SIDES {
        let mut sided = Sided::new(side, found(), &wanted(TWO));
        let check = &mut sided.check;
        assert_eq!(check.attached(1), Err(Breach::OutOfTurn.into()), "nothing is open");
        check.step(&turn(vec![], open(0)).step).expect("due");
        assert_eq!(check.clone().take(), Err(FeedBreach::NoFeed.into()), "it calls before it attaches");
        assert_eq!(check.clone().attached(0), Err(FeedBreach::Attach { number: 0, before: 0 }.into()));
        check.attached(4).expect("due");
        assert_eq!(check.clone().attached(5), Err(FeedBreach::NoFeed.into()), "it attaches twice");
        check.take().expect("due");
        assert_eq!(check.clone().take(), Err(Breach::OutOfTurn.into()), "it calls twice");
        check.step(&turn(vec![], room(5)).step).expect("due");
        assert_eq!(check.clone().take(), Err(FeedBreach::Unmet { until: 5, taken: 0 }.into()), "it calls too early");
        for frame in all(SAMPLES, STATED) {
            crate::sides::tell(check, &frame).expect("as it was said");
        }
        check.frames(5).expect("all of them");
        assert_eq!(check.clone().frames(4), Err(FeedBreach::Taken { taken: 4, before: 5 }.into()));
        check.ended(0, true).expect("whole");
        assert_eq!(check.clone().frames(6), Err(FeedBreach::Taken { taken: 6, before: 5 }.into()));
        assert_eq!(check.clone().ended(0, true), Err(FeedBreach::NoFeed.into()), "it is over");
        check.take().expect("due");
        check.step(&turn(vec![], open(2)).step).expect("due");
        assert_eq!(check.frames(5), Err(FeedBreach::NoFeed.into()), "frames of an attach that is over");
        assert_eq!(check.attached(4), Err(FeedBreach::Attach { number: 4, before: 4 }.into()));
    }
}

#[test]
fn a_breach_says_what_is_wrong() {
    let how = TrackBreach::TooMany { stated: 10 };
    let breach = ReadBreach::from(FeedBreach::Track { track: SAMPLES, how });
    assert_eq!(breach.to_string(), "track 1: more than the 10 items that the file states");
    let what = Breach::NoPlace(What::About).to_string();
    assert_eq!(what, "one of the bytes that tell of a recording is named and not there");
}
