//! Any order of answers and facts: nothing panics, and no wait is left with nothing under way.

use core::time::Duration;

use eventfull_feed_api::HowOwned;
use eventfull_reader_api::{FRAME_WAIT_MAX, FeedBreach, JobCheck, NextOwned, ReadBreach, RestOwned, StepOwned};
use ww_tape::TrackNum;

use crate::recordings::{BANK, BYTES, ITEMS, SAMPLES, STATED, found, wanted};
use crate::sides::{Frame, WORK, define, done, open, room, tell};

/// Numbers that look random and are the same in every run: splitmix64.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, end: u64) -> u64 {
        self.next() % end
    }

    fn one_of<T: Copy>(&mut self, of: &[T]) -> T {
        of[usize::try_from(self.below(of.len() as u64)).expect("small")]
    }

    /// Mostly a small number, now and then one at the end of the range.
    fn number(&mut self) -> u64 {
        match self.below(12) {
            0 => u64::MAX - self.below(3),
            1 => self.next(),
            _ => self.below(12),
        }
    }
}

/// What the two sides of a real job know: a sequence that uses it gets far.
#[derive(Clone, Copy, Default)]
struct Known {
    taken: u64,
    attach: u32,
    next: [u64; 5],
}

fn tick(number: u64) -> i64 {
    i64::from_le_bytes(number.to_le_bytes())
}

/// One call, answer or fact, right or wrong.
fn act(check: &mut JobCheck, known: &mut Known, dice: &mut Dice) -> Result<(), ReadBreach> {
    let track: TrackNum = dice.one_of(&[SAMPLES, ITEMS, BYTES, BANK]);
    let at = usize::try_from(track.get()).expect("small");
    let first = if dice.below(8) == 0 { dice.number() } else { known.next[at] };
    let step = |check: &mut JobCheck, next| check.step(&StepOwned { block: None, next });
    match dice.below(15) {
        0 | 1 => check.take(),
        2 => step(check, WORK),
        3 => {
            let until = if dice.below(4) == 0 {
                dice.number()
            } else {
                known.taken.saturating_add(dice.below(4))
            };
            step(check, room(until))
        }
        4 => step(check, open(dice.one_of(&[0, 1, 2]))),
        5 => {
            let next = if dice.below(2) == 0 {
                done()
            } else {
                NextOwned::Done(RestOwned::default())
            };
            step(check, next)
        }
        6 => {
            let number = known.attach + dice.one_of(&[0, 1]);
            check.attached(number)?;
            *known = Known { attach: number, ..Known::default() };
            Ok(())
        }
        7 => define(track).iter().try_for_each(|frame| tell(check, frame)),
        8 => {
            let count = {
                let any = dice.number();
                dice.one_of(&[1, STATED, any])
            };
            tell(check, &Frame::Items(track, first, count, tick(dice.number())))?;
            known.next[at] = first + count;
            Ok(())
        }
        9 => {
            let count = dice.number();
            let count = if track == BANK && dice.below(4) != 0 { 0 } else { count };
            tell(check, &Frame::Gap(track, first, count))?;
            known.next[at] = first + count;
            Ok(())
        }
        13 => {
            let (count, from, to) = (dice.number(), tick(dice.number()), tick(dice.number()));
            tell(check, &Frame::Levels(track, first, count, (from, to)))?;
            known.next[at] = first + count;
            Ok(())
        }
        10 => tell(check, &Frame::End(track, first, HowOwned::Finished)),
        11 | 12 => {
            let taken = if dice.below(8) == 0 {
                dice.number()
            } else {
                known.taken.saturating_add(dice.below(3))
            };
            check.frames(taken)?;
            known.taken = taken;
            Ok(())
        }
        _ => {
            let recording = dice.one_of(&[0, 2]);
            check.ended(recording, dice.below(8) != 0)
        }
    }
}

/// Whatever the check let through, the host can go on, or it stops the job itself.
fn never_stuck(check: &JobCheck, known: Known, case: &str) {
    match check.clone().take() {
        Err(ReadBreach::Feed(FeedBreach::Unmet { until, .. })) => {
            let mut goes_on = check.clone();
            goes_on.frames(until).unwrap_or_else(|e| panic!("{case}: no frame can come: {e}"));
            goes_on.take().unwrap_or_else(|e| panic!("{case}: the frames came: {e}"));
            assert_eq!(check.waited(Duration::ZERO), Ok(()), "{case}");
            assert!(check.waited(FRAME_WAIT_MAX).is_err(), "{case}: it waits for ever");
        }
        Err(ReadBreach::Feed(FeedBreach::NoFeed)) => {
            let mut goes_on = check.clone();
            goes_on.attached(known.attach + 1).unwrap_or_else(|e| panic!("{case}: it cannot attach: {e}"));
            goes_on.take().unwrap_or_else(|e| panic!("{case}: it is attached: {e}"));
        }
        _ => {}
    }
}

#[test]
fn no_order_of_answers_and_facts_panics_or_waits_for_ever() {
    let (mut over, mut waits) = (0, 0);
    // the check is copied at every step: without a bundle that is quick
    let mut lean = found();
    for recording in &mut lean.recordings {
        recording.about = None;
        recording.bundles.clear();
        recording.tracks.retain(|track| track.def.number != ITEMS);
    }
    for seed in 0..1500 {
        let mut dice = Dice(seed);
        let mut check = JobCheck::new(100);
        check.take().expect("due");
        check.step(&StepOwned { block: None, next: NextOwned::Choose(lean.clone()) }).expect("due");
        let last: &[TrackNum] = match seed % 3 {
            0 => &[SAMPLES, BYTES],
            1 => &[BYTES],
            _ => &[BANK],
        };
        check.read(&wanted(&[(0, &[SAMPLES]), (2, last)])).expect("due");
        // one in four goes on with what a breach left; the others go back to before it, and so get far
        let goes_on_broken = seed % 4 == 0;
        let mut known = Known::default();
        for n in 0..600 {
            let before = (check.clone(), known);
            let acted = act(&mut check, &mut known, &mut dice);
            if goes_on_broken {
                continue;
            }
            if acted.is_err() {
                (check, known) = before;
            }
            waits += u32::from(matches!(check.clone().take(), Err(ReadBreach::Feed(FeedBreach::Unmet { .. }))));
            never_stuck(&check, known, &format!("seed {seed}, step {n}"));
        }
        over += u32::from(check.is_over());
    }
    assert!(over > 20, "only {over} jobs came to their end");
    assert!(waits > 1000, "only {waits} waits were seen");
}
