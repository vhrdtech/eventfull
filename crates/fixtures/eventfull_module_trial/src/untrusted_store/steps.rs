//! What the bytes choose: steps of a module's feed, and of those who read it.

/// Most steps that [decode] makes from one input.
pub const STEPS_MAX: usize = 96;

/// Most steps carried out for one input, those that a [Step::Repeat] brings back included.
pub const DONE_MAX: usize = 4096;

/// How many tracks, and how many clocks, a feed has numbers for: 1 and up.
pub const NUMBERS_MAX: u8 = 4;

/// Most items or samples that come at once.
pub const COUNT_MAX: u8 = 4;

/// Most steps that a [Step::Repeat] brings back.
pub const LAST_MAX: u8 = 4;

/// One step. A step that a receiver would not let through is left out: an item of a track that is not defined or has
/// ended, a number given twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Defines clock `number` of the feed.
    Clock { number: u8, whose: Whose, said: Said },
    /// Defines the map between two clocks of the feed, or puts another in its place: `to` is at `ahead` where `from` is
    /// at 0, and a tick nearer to 0 each time.
    Map {
        from: u8,
        to: u8,
        ahead: TickAt,
        segments: Segments,
    },
    /// Defines a track. Track 4 has the identity of the track of recording 1.
    Track { number: u8, clock: u8, kind: Kind, owner: Owner },
    /// Events that start at `at` and the ticks after it, or as early as their track allows.
    Events {
        track: u8,
        at: TickAt,
        count: u8,
        ends: Ends,
        payload: Payload,
    },
    /// Samples a tick apart, the first at `at` where their track allows it. They can go past the last tick.
    Samples { track: u8, at: TickAt, count: u8 },
    /// Changes of a signal of a bank, a tick apart, the first at `at` where the bank is not known past it.
    Levels { track: u8, at: TickAt, count: u8, lose: Loses },
    /// Items that do not come. Of a bank, time of which nothing is known.
    Gap { track: u8, items: Many, cause: Cause },
    /// A track is complete up to a time.
    Mark { track: u8, until: TickAt },
    /// So many items came too late.
    Late { track: u8, items: Many },
    /// A track ends.
    End { track: u8, how: End },
    /// The run of a track is over for the feed.
    Restart { track: u8 },
    /// The person hides a recording.
    Hide { recording: Recording },
    /// The reader of the live output reads what there is.
    Read,
    /// The reader of the live output goes on where it is with a new source.
    Break,
    /// The feed stops, the store is closed and opened again, and the module puts out another run. A store in memory goes
    /// on as it is.
    Reopen,
    /// The last steps before it, those that are no repeat, so many times again.
    Repeat { last: u8, times: u8 },
}

/// Whose key a clock has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// One of the module's own.
    Own,
    /// Another of the module's own.
    OtherOwn,
    /// That of device 1.
    Device1,
    /// That of device 2.
    Device2,
}

/// What a definition says of a clock with a known key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// What the recording says.
    Same,
    /// Another name.
    OtherLabel,
    /// Another rate.
    OtherRate,
}

/// Of which run a track says that its items are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// It names none.
    None,
    /// The module's run.
    Own,
    /// Recording 1, which is an input.
    Input1,
    /// Recording 2, which is an input.
    Input2,
    /// A run that the module was not given.
    Stranger,
}

/// The kind of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Events with an end and flags.
    Events,
    /// Samples, one a tick.
    Series,
    /// A bank of two digital signals.
    Bank,
}

/// What happens to the signal of a bank after its changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loses {
    /// It keeps its level.
    No,
    /// It is not known any more.
    Yes,
}

/// How large a map is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segments {
    /// One segment.
    One,
    /// 2048 segments of one line.
    Many,
}

/// Where events end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// Where they start.
    AtStart,
    /// 5 ticks later, the last tick at most.
    Soon,
    /// At the last tick.
    AtMax,
}

/// How long payloads are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// One byte.
    Byte,
    /// 32 KiB.
    Large,
}

/// Why items do not come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The reader was too slow.
    FellBehind,
    /// They were removed.
    Removed,
    /// They were damaged.
    Damaged,
}

/// How a track ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// All of it came.
    Finished,
    /// It was stopped.
    Cancelled,
    /// It failed.
    Failed,
}

/// One of the recordings of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recording {
    /// That of device 1.
    One,
    /// That of device 2, which has the map between the devices.
    Two,
}

/// How many items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Many {
    /// 1.
    One,
    /// 5.
    Five,
    /// Half of all numbers there are.
    Half,
    /// All but 4 of the numbers that are left.
    AllButFour,
    /// All numbers that are left.
    All,
}

/// A time, the ends of the range as likely as those between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickAt {
    /// The first tick.
    Min,
    /// The one after it.
    AfterMin,
    /// Tick -1.
    MinusOne,
    /// Ten times the number.
    Tens(u8),
    /// Tick 777 000, past everything that was recorded.
    Far,
    /// The tick before the last one.
    BeforeMax,
    /// The last tick.
    Max,
}

impl TickAt {
    /// The tick.
    #[must_use]
    pub fn tick(self) -> i64 {
        match self {
            Self::Min => i64::MIN,
            Self::AfterMin => i64::MIN + 1,
            Self::MinusOne => -1,
            Self::Tens(tens) => i64::from(tens) * 10,
            Self::Far => 777_000,
            Self::BeforeMax => i64::MAX - 1,
            Self::Max => i64::MAX,
        }
    }
}

const WHOSE: [Whose; 4] = [Whose::Own, Whose::OtherOwn, Whose::Device1, Whose::Device2];
const SAID: [Said; 3] = [Said::Same, Said::OtherLabel, Said::OtherRate];
const OWNERS: [Owner; 5] = [Owner::None, Owner::Own, Owner::Input1, Owner::Input2, Owner::Stranger];
const KINDS: [Kind; 3] = [Kind::Events, Kind::Series, Kind::Bank];
const LOSES: [Loses; 2] = [Loses::No, Loses::Yes];
const SEGMENTS: [Segments; 2] = [Segments::One, Segments::Many];
const ENDS: [Ends; 3] = [Ends::AtStart, Ends::Soon, Ends::AtMax];
const PAYLOADS: [Payload; 2] = [Payload::Byte, Payload::Large];
const CAUSES: [Cause; 3] = [Cause::FellBehind, Cause::Removed, Cause::Damaged];
const HOW: [End; 3] = [End::Finished, End::Cancelled, End::Failed];
const RECORDINGS: [Recording; 2] = [Recording::One, Recording::Two];
const MANY: [Many; 5] = [Many::One, Many::Five, Many::Half, Many::AllButFour, Many::All];

/// How many kinds of step there are.
const KINDS_OF_STEP: u8 = 16;

/// The steps that `bytes` say: one byte for the kind, then one for each choice, two for a time. Past the end a byte is 0.
#[must_use]
pub fn decode(bytes: &[u8]) -> Vec<Step> {
    let mut b = Bytes(bytes);
    let mut steps = Vec::new();
    while !b.0.is_empty() && steps.len() < STEPS_MAX {
        steps.push(step(&mut b));
    }
    steps
}

fn step(b: &mut Bytes<'_>) -> Step {
    match b.byte() % KINDS_OF_STEP {
        0 => Step::Clock {
            number: b.upto(NUMBERS_MAX),
            whose: b.one_of(&WHOSE),
            said: b.one_of(&SAID),
        },
        1 => Step::Map {
            from: b.upto(NUMBERS_MAX),
            to: b.upto(NUMBERS_MAX),
            ahead: b.tick(),
            segments: b.one_of(&SEGMENTS),
        },
        2 => Step::Track {
            number: b.upto(NUMBERS_MAX),
            clock: b.upto(NUMBERS_MAX),
            kind: b.one_of(&KINDS),
            owner: b.one_of(&OWNERS),
        },
        3 => Step::Events {
            track: b.upto(NUMBERS_MAX),
            at: b.tick(),
            count: b.upto(COUNT_MAX),
            ends: b.one_of(&ENDS),
            payload: b.one_of(&PAYLOADS),
        },
        4 => Step::Samples {
            track: b.upto(NUMBERS_MAX),
            at: b.tick(),
            count: b.upto(COUNT_MAX),
        },
        5 => Step::Gap {
            track: b.upto(NUMBERS_MAX),
            items: b.one_of(&MANY),
            cause: b.one_of(&CAUSES),
        },
        6 => Step::Mark { track: b.upto(NUMBERS_MAX), until: b.tick() },
        7 => Step::Late { track: b.upto(NUMBERS_MAX), items: b.one_of(&MANY) },
        8 => Step::End { track: b.upto(NUMBERS_MAX), how: b.one_of(&HOW) },
        9 => Step::Restart { track: b.upto(NUMBERS_MAX) },
        10 => Step::Hide { recording: b.one_of(&RECORDINGS) },
        11 => Step::Read,
        12 => Step::Break,
        13 => Step::Reopen,
        14 => Step::Repeat { last: b.upto(LAST_MAX), times: b.byte() },
        _ => Step::Levels {
            track: b.upto(NUMBERS_MAX),
            at: b.tick(),
            count: b.upto(COUNT_MAX),
            lose: b.one_of(&LOSES),
        },
    }
}

/// The bytes that [decode] makes `steps` of, for the seeds.
#[must_use]
pub fn encode(steps: &[Step]) -> Vec<u8> {
    let mut out = Vec::new();
    for step in steps {
        match *step {
            Step::Clock { number, whose, said } => out.extend([0, number - 1, place(&WHOSE, &whose), place(&SAID, &said)]),
            Step::Map { from, to, ahead, segments } => {
                let [at, tens] = tick_bytes(ahead);
                out.extend([1, from - 1, to - 1, at, tens, place(&SEGMENTS, &segments)]);
            }
            Step::Track { number, clock, kind, owner } => {
                out.extend([2, number - 1, clock - 1, place(&KINDS, &kind), place(&OWNERS, &owner)]);
            }
            Step::Events { track, at, count, ends, payload } => {
                let [at, tens] = tick_bytes(at);
                out.extend([3, track - 1, at, tens, count - 1, place(&ENDS, &ends), place(&PAYLOADS, &payload)]);
            }
            Step::Samples { track, at, count } => {
                let [at, tens] = tick_bytes(at);
                out.extend([4, track - 1, at, tens, count - 1]);
            }
            Step::Levels { track, at, count, lose } => {
                let [at, tens] = tick_bytes(at);
                out.extend([15, track - 1, at, tens, count - 1, place(&LOSES, &lose)]);
            }
            Step::Gap { track, items, cause } => out.extend([5, track - 1, place(&MANY, &items), place(&CAUSES, &cause)]),
            Step::Mark { track, until } => {
                let [at, tens] = tick_bytes(until);
                out.extend([6, track - 1, at, tens]);
            }
            Step::Late { track, items } => out.extend([7, track - 1, place(&MANY, &items)]),
            Step::End { track, how } => out.extend([8, track - 1, place(&HOW, &how)]),
            Step::Restart { track } => out.extend([9, track - 1]),
            Step::Hide { recording } => out.extend([10, place(&RECORDINGS, &recording)]),
            Step::Read => out.push(11),
            Step::Break => out.push(12),
            Step::Reopen => out.push(13),
            Step::Repeat { last, times } => out.extend([14, last - 1, times]),
        }
    }
    out
}

fn tick_bytes(at: TickAt) -> [u8; 2] {
    match at {
        TickAt::Min => [0, 0],
        TickAt::AfterMin => [1, 0],
        TickAt::MinusOne => [2, 0],
        TickAt::Tens(tens) => [3, tens],
        TickAt::Far => [4, 0],
        TickAt::BeforeMax => [5, 0],
        TickAt::Max => [6, 0],
    }
}

/// Where in `all` `one` stands.
fn place<T: PartialEq>(all: &[T], one: &T) -> u8 {
    let place = all.iter().position(|a| a == one).expect("the list has every variant");
    u8::try_from(place).expect("a few variants")
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        *first
    }

    /// 1 to `max`.
    fn upto(&mut self, max: u8) -> u8 {
        self.byte() % max + 1
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> T {
        let place = usize::from(self.byte()) % all.len();
        *all.get(place).expect("below the length")
    }

    fn tick(&mut self) -> TickAt {
        let (at, tens) = (self.byte(), self.byte());
        match at % 7 {
            0 => TickAt::Min,
            1 => TickAt::AfterMin,
            2 => TickAt::MinusOne,
            3 => TickAt::Tens(tens),
            4 => TickAt::Far,
            5 => TickAt::BeforeMax,
            _ => TickAt::Max,
        }
    }
}
