//! An honest bank of digital signals for the fuzz bodies of the feed (FEED-11).

#![expect(clippy::missing_panics_doc, reason = "tests only: a panic here is a fault of the test")]

use eventfull_feed::{BankLevels, CutLimits, CutPart, Cutter, LevelsBatch, LevelsRun, TrackShape};
use eventfull_feed_api::{EndOwned, FrameOwned, HowOwned, Mark};
use eventfull_signal::{GapCause, Levels};
use eventfull_time::Tick;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::{DescribeOwned, ItemNum, TrackNum};

use crate::untrusted_feed::{SMALL, block_parts, define, form, record, track_def};

/// The track that is a bank.
pub const BANK: u32 = 4;
/// The changes of the honest bank.
pub const CHANGES: u64 = 64;
/// The ticks between two of them.
const STEP: i64 = 10;
/// Where the first honest block ends: a change lies at that very tick.
const MIDDLE: i64 = 32 * STEP;
/// Up to where its blocks are known, and its last mark.
const KNOWN_TO: [i64; 2] = [64 * STEP, 80 * STEP];

/// The signals of the bank: one wire, eight that can be X, and 70 with strengths.
pub fn bank_def() -> LevelsDefOwned {
    let signal = |(width, levels)| SignalDefOwned {
        width: UNib32(width),
        levels,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let signals = [(1, SignalLevels::Two), (8, SignalLevels::Four), (70, SignalLevels::Nine)];
    LevelsDefOwned {
        signals: signals.map(signal).to_vec(),
        scopes: vec![],
        names: vec![],
        value_names: vec![],
        early: 0,
    }
}

/// All that the honest bank does: signal 0 toggles, signal 1 counts and is lost for a while, signal 2 is never known.
pub fn honest_levels() -> LevelsBatch {
    let TrackShape::Levels(shape) = form(BANK).shape else {
        panic!("its definition is that of a bank")
    };
    let (mut wire, mut lost, mut found) = (LevelsRun::new(0, 1), LevelsRun::new(1, 1), LevelsRun::new(1, 1));
    for change in 0..CHANGES {
        let tick = change.cast_signed() * STEP;
        match change {
            _ if change.is_multiple_of(2) => wire.changes.push(tick, Levels::of_bits(&[change / 2 % 2])),
            0..41 => lost.changes.push(tick, Levels::of_bits(&[change])),
            _ => found.changes.push(tick, Levels::of_bits(&[change])),
        }
    }
    lost.gap = Some((Tick(39 * STEP + 1), GapCause::Lost));
    LevelsBatch {
        track: TrackNum::new(BANK),
        first_item: ItemNum::ZERO,
        from: Tick(0),
        to: Tick(KNOWN_TO[0]),
        start: BankLevels::unknown(shape),
        runs: vec![wire, lost, found],
    }
}

/// What the bank does before `until` and at it, where a change may wait for the block after it.
fn first_part(batch: LevelsBatch) -> [LevelsBatch; 2] {
    let (mut first, rest) = batch.split(Tick(MIDDLE + 1));
    first.to = Tick(MIDDLE);
    // the change at the end was sent: what comes next starts there, after it
    [first, LevelsBatch { from: Tick(MIDDLE), ..rest }]
}

/// The frames of the honest bank for a side that holds it up to tick `known_to` and `next` changes of it: its definition (2
/// frames), its blocks (2 each), a mark and its end.
pub fn honest_bank(known_to: Option<i64>, next: u64) -> Vec<FrameOwned> {
    let track = TrackNum::new(BANK);
    let mut frames = define(&record(&DescribeOwned::Track(track_def(BANK))));
    let whole = honest_levels();
    let parts = match known_to {
        None => first_part(whole).to_vec(),
        Some(at) if at < KNOWN_TO[0] => vec![whole.after(Tick(at))],
        Some(_) => vec![],
    };
    let mut next = ItemNum::new(next);
    let mut cutter = Cutter::new(CutLimits::of(&SMALL));
    for part in parts {
        let cut = cutter.levels(&form(BANK), LevelsBatch { first_item: next, ..part }, None);
        for part in cut.expect("an honest bank goes into blocks") {
            let CutPart::Block(block) = part else {
                panic!("an honest change is too large: {part:?}")
            };
            next = block.next_item;
            frames.extend(block_parts(BANK, block.first_item.get(), &block.bytes, block.bytes.len().div_ceil(2)));
        }
    }
    if known_to.is_none_or(|at| at < KNOWN_TO[1]) {
        frames.push(FrameOwned::Mark(Mark { track, until: Tick(KNOWN_TO[1]) }));
    }
    frames.push(FrameOwned::End(EndOwned { track, items: next, how: HowOwned::Finished }));
    frames
}
