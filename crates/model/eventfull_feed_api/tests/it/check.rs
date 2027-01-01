use eventfull_feed_api::{
    AttachOwned, AttachedOwned, BLOCK_MIN, Bad, BlockPartOwned, DefinePartOwned, EndOwned, FRAME_MIN, FeedErrorOwned, FrameOwned, Gap,
    GapCause, HowOwned, Input, Late, Limits, Mark, Next, Part, Position, REASON_MAX, RunId, TRACKS_MAX, UNFINISHED_MIN, UNPACKED_MIN,
    WANTED_MAX, WantedOwned,
};
use eventfull_time::Tick;
use exact_units::{Count, Fixed};
use shrink_wrap::traits::{DeserializeShrinkWrapOwned as _, SerializeShrinkWrapOwned as _};
use ww_tape::{ItemNum, TrackNum};

const RUN: RunId = RunId { record: [7; 16], nonce: 9 };

fn track(n: u32) -> TrackNum {
    TrackNum::new(n)
}

fn block(at: u32, len: u32, bytes: usize) -> FrameOwned {
    FrameOwned::Block(BlockPartOwned {
        track: track(3),
        first_item: ItemNum::new(12),
        at: Fixed::new(at),
        len: Fixed::new(len),
        bytes: vec![0xab; bytes],
    })
}

/// What the other side makes of `frame`: over the wire, then checked against small limits.
fn over_the_wire(frame: &FrameOwned) -> Result<(), Bad> {
    let limits = Limits {
        frame: Fixed::new(100),
        block: Fixed::new(1000),
        definition: Fixed::new(200),
        ..Limits::DEFAULT
    };
    let bytes = frame.to_ww_bytes_owned().expect("encodes");
    let read = FrameOwned::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(&read, frame);
    read.check(&limits)
}

#[test]
fn good_frames_pass() {
    let define = DefinePartOwned { at: Fixed::new(100), len: Fixed::new(200), bytes: vec![1; 100] };
    let gap = Gap {
        track: track(1),
        first_item: ItemNum::new(5),
        items: 3,
        cause: GapCause::MemoryLimit,
    };
    let failed = EndOwned {
        track: track(1),
        items: ItemNum::new(8),
        how: HowOwned::Failed("r".repeat(REASON_MAX)),
    };
    for frame in [
        block(0, 1000, 100),
        block(900, 1000, 100),
        FrameOwned::Define(define),
        FrameOwned::Gap(gap),
        FrameOwned::Mark(Mark { track: track(1), until: Tick(-4) }),
        FrameOwned::Late(Late { track: track(1), items: u64::MAX }),
        FrameOwned::End(failed),
    ] {
        assert_eq!(over_the_wire(&frame), Ok(()), "{frame:?}");
    }
}

#[test]
fn a_part_stays_within_its_frame_and_its_whole() {
    assert_eq!(over_the_wire(&block(0, 1000, 0)), Err(Bad::Empty(Part::Frame)));
    assert_eq!(
        over_the_wire(&block(0, 1000, 101)),
        Err(Bad::TooLarge { part: Part::Frame, len: 101, at_most: 100 })
    );
    assert_eq!(
        over_the_wire(&block(0, 1001, 100)),
        Err(Bad::TooLarge { part: Part::Block, len: 1001, at_most: 1000 })
    );
    assert_eq!(over_the_wire(&block(901, 1000, 100)), Err(Bad::PastEnd(Part::Block)));
    assert_eq!(over_the_wire(&block(u32::MAX, 1000, 100)), Err(Bad::PastEnd(Part::Block)));
    let define = DefinePartOwned { at: Fixed::new(0), len: Fixed::new(201), bytes: vec![1; 100] };
    let too_large = Bad::TooLarge { part: Part::Definition, len: 201, at_most: 200 };
    assert_eq!(over_the_wire(&FrameOwned::Define(define)), Err(too_large));
}

#[test]
fn a_gap_and_an_end_are_checked() {
    let gap = |first: u64, items| {
        FrameOwned::Gap(Gap {
            track: track(1),
            first_item: ItemNum::new(first),
            items,
            cause: GapCause::FellBehind,
        })
    };
    assert_eq!(over_the_wire(&gap(1, 0)), Ok(()), "of a bank: only the receiver knows the kind of the track");
    assert_eq!(over_the_wire(&gap(u64::MAX, 1)), Err(Bad::ItemsOverflow(track(1))));
    assert_eq!(over_the_wire(&gap(u64::MAX - 1, 1)), Ok(()), "up to the last number");
    let lost = |first: u64, cause| {
        let gap = Gap {
            track: track(1),
            first_item: ItemNum::new(first),
            items: 1,
            cause,
        };
        over_the_wire(&FrameOwned::Gap(gap))
    };
    for cause in [GapCause::SourceLost, GapCause::SourceLostUncounted] {
        assert_eq!(lost(u64::MAX - 2, cause), Ok(()));
        let full = Err(Bad::ItemsOverflow(track(1)));
        assert_eq!(lost(u64::MAX - 1, cause), full, "the next item of the source needs a number");
    }
    let end = EndOwned {
        track: track(1),
        items: ItemNum::new(8),
        how: HowOwned::Failed("r".repeat(REASON_MAX + 1)),
    };
    assert_eq!(
        over_the_wire(&FrameOwned::End(end)),
        Err(Bad::TooLarge { part: Part::Reason, len: 301, at_most: 300 })
    );
}

#[test]
fn what_this_version_does_not_know_is_refused() {
    let limits = Limits::DEFAULT;
    let gap = Gap {
        track: track(1),
        first_item: ItemNum::ZERO,
        items: 1,
        cause: GapCause::Unknown(99),
    };
    assert_eq!(FrameOwned::Gap(gap).check(&limits), Err(Bad::Unknown(Part::Gap)));
    let end = EndOwned {
        track: track(1),
        items: ItemNum::ZERO,
        how: HowOwned::Unknown(99),
    };
    assert_eq!(FrameOwned::End(end).check(&limits), Err(Bad::Unknown(Part::End)));
    assert_eq!(FrameOwned::Unknown(99).check(&limits), Err(Bad::Unknown(Part::Frame)));
}

#[test]
fn only_a_bank_was_not_recorded() {
    let gap = |items| {
        FrameOwned::Gap(Gap {
            track: track(1),
            first_item: ItemNum::ZERO,
            items,
            cause: GapCause::NotRecorded,
        })
    };
    assert_eq!(over_the_wire(&gap(0)), Ok(()));
    assert_eq!(over_the_wire(&gap(1)), Err(Bad::TooLarge { part: Part::Gap, len: 1, at_most: 0 }));
}

/// What the other side makes of an answer that wants `wanted`: a track, and signals of it.
fn answered(wanted: Vec<(u32, Vec<u32>)>) -> Result<(), Bad> {
    let wanted = wanted.into_iter().map(|(n, signals)| WantedOwned { track: track(n), signals });
    let answer = AttachedOwned { go_on: vec![], limits: Limits::DEFAULT, wanted: wanted.collect() };
    let bytes = answer.to_ww_bytes_owned().expect("encodes");
    AttachedOwned::from_ww_bytes_owned(&bytes).expect("decodes").check()
}

#[test]
fn the_signals_wanted_are_checked() {
    assert_eq!(answered(vec![(2, vec![0, 3, 9]), (1, vec![7])]), Ok(()));
    assert_eq!(answered(vec![(2, vec![1]), (2, vec![3])]), Err(Bad::Twice(track(2))));
    assert_eq!(answered(vec![(2, vec![3, 3])]), Err(Bad::SignalOrder { track: track(2), signal: 3 }));
    assert_eq!(answered(vec![(2, vec![3, 1])]), Err(Bad::SignalOrder { track: track(2), signal: 1 }));
    assert_eq!(answered(vec![(2, vec![])]), Err(Bad::Empty(Part::Wanted)), "a bank of which nothing is wanted");
    let most = u32::try_from(WANTED_MAX).expect("small");
    assert_eq!(answered(vec![(1, (0..most).collect())]), Ok(()));
    let too_many = Bad::TooLarge {
        part: Part::Wanted,
        len: u64::from(most) + 1,
        at_most: u64::from(most),
    };
    assert_eq!(answered(vec![(1, (0..most).collect()), (2, vec![0])]), Err(too_many), "of all banks together");
}

fn attach(inputs: impl Iterator<Item = u32>, go_on: impl Iterator<Item = u32>) -> Result<(), Bad> {
    let request = AttachOwned {
        number: 1,
        inputs: inputs
            .map(|n| Input {
                track: track(n),
                run: RUN,
                first_item: ItemNum::ZERO,
                by_module: false,
            })
            .collect(),
        output: RUN,
        go_on: go_on.map(|n| Next { track: track(n), item: ItemNum::new(4), known_to: None }).collect(),
        limits: Limits::DEFAULT,
        delay_max: eventfull_feed_api::DELAY_MAX,
    };
    let bytes = request.to_ww_bytes_owned().expect("encodes");
    AttachOwned::from_ww_bytes_owned(&bytes).expect("decodes").check()
}

#[test]
fn an_attach_names_each_track_once() {
    let none = || std::iter::empty();
    assert_eq!(attach([1, 2, 9].into_iter(), [1, 2].into_iter()), Ok(()));
    assert_eq!(attach([9, 2, 1].into_iter(), none()), Ok(()));
    assert_eq!(attach([9, 2, 9].into_iter(), none()), Err(Bad::Twice(track(9))));
    assert_eq!(attach(none(), [4, 4].into_iter()), Err(Bad::Twice(track(4))));
    let many = u32::try_from(TRACKS_MAX).expect("small") + 1;
    let too_many = Bad::TooLarge { part: Part::Tracks, len: 4097, at_most: 4096 };
    assert_eq!(attach(1..=many, none()), Err(too_many));
    let at = |n| Position {
        track: track(n),
        run: RUN,
        next_item: ItemNum::ZERO,
        known_to: None,
    };
    let answer = AttachedOwned {
        go_on: vec![at(2), at(1), at(1)],
        limits: Limits::DEFAULT,
        wanted: vec![],
    };
    let bytes = answer.to_ww_bytes_owned().expect("encodes");
    let answer = AttachedOwned::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(answer.check(), Err(Bad::Twice(track(1))));
}

#[test]
fn an_attach_with_limits_too_small_for_a_block_is_refused() {
    let request = |limits| AttachOwned {
        number: 1,
        inputs: vec![],
        output: RUN,
        go_on: vec![],
        limits,
        delay_max: eventfull_feed_api::DELAY_MAX,
    };
    let least = Limits {
        frame: FRAME_MIN,
        block: BLOCK_MIN,
        unfinished: UNFINISHED_MIN,
        unpacked: UNPACKED_MIN,
        tracks: Count::new(0),
        ..Limits::DEFAULT
    };
    assert_eq!(request(least).check(), Ok(()), "each at its least, and nothing wanted back");
    let below = |part, at_least: u64| Err(Bad::TooSmall { part, len: at_least - 1, at_least });
    for (limits, expected) in [
        (Limits { frame: Fixed::new(1023), ..least }, below(Part::Frame, 1024)),
        (Limits { block: Fixed::new(4095), ..least }, below(Part::Block, 4096)),
        (Limits { unfinished: Fixed::new(4095), ..least }, below(Part::Unfinished, 4096)),
        (Limits { unpacked: Fixed::new(65_535), ..least }, below(Part::Unpacked, 65_536)),
    ] {
        assert_eq!(request(limits).check(), expected, "what is asked for");
        assert_eq!(AttachedOwned { go_on: vec![], limits, wanted: vec![] }.check(), expected, "what is answered");
    }
}

#[test]
fn what_a_module_says_of_its_refusal_is_one_plain_line() {
    let why = |e: FeedErrorOwned| match e.shown() {
        FeedErrorOwned::Bad(text) | FeedErrorOwned::Refused(text) => text,
        other => panic!("another error: {other:?}"),
    };
    assert_eq!(why(FeedErrorOwned::Refused("no\u{202e}\u{1b}[2Jt\nnow".to_owned())), "no [2Jt now");
    let long = why(FeedErrorOwned::Bad("ø".repeat(REASON_MAX)));
    assert_eq!(long, "ø".repeat(REASON_MAX / 2), "cut between two characters");
}
