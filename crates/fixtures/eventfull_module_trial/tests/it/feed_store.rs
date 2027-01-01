//! What a module's feed can do to a store with recordings: every seed of the fuzz target `feed-store`, as its steps
//! (FEED-9).
//!
//! A seed is named after the finding of the security review that it holds. Not here: a file of another store with a foreign list
//! of numbers, which no feed can bring.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eventfull_module_trial::untrusted_store::{
    Cause, End, Ends, Kind, Loses, Many, Owner, Payload, Recording, Said, Segments, Step, TickAt, Whose, decode, encode, run,
};
use eventfull_store::StoreOptions;
use eventfull_store::check::{Verdict, check};

/// What the sink does with a seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sink {
    /// It takes everything.
    Takes,
    /// It refuses something, by name.
    Refuses,
}

struct Seed {
    name: &'static str,
    sink: Sink,
    steps: Vec<Step>,
}

fn seed(name: &'static str, sink: Sink, steps: Vec<Step>) -> Seed {
    Seed { name, sink, steps }
}

fn own_clock(number: u8) -> Step {
    clock(number, Whose::Own)
}

fn clock(number: u8, whose: Whose) -> Step {
    Step::Clock { number, whose, said: Said::Same }
}

fn map(to: u8, ahead: TickAt) -> Step {
    Step::Map { from: 1, to, ahead, segments: Segments::One }
}

/// Track `number` on clock 1, of the module's own run.
fn track(number: u8, kind: Kind) -> Step {
    Step::Track { number, clock: 1, kind, owner: Owner::None }
}

fn events(track: u8, at: TickAt, count: u8) -> Step {
    Step::Events { track, at, count, ends: Ends::AtStart, payload: Payload::Byte }
}

fn gap(items: Many) -> Step {
    Step::Gap { track: 1, items, cause: Cause::FellBehind }
}

fn end(track: u8) -> Step {
    Step::End { track, how: End::Finished }
}

/// The seeds of the findings about maps, owners, numbers and marks. Each fails on the store before the fixes where its comment
/// does not say otherwise.
fn findings_of_tracks() -> Vec<Seed> {
    use Sink::{Refuses, Takes};

    let device_clocks = [own_clock(1), clock(2, Whose::Device1), clock(3, Whose::Device2)];
    let detour = [map(2, TickAt::Tens(0)), map(3, TickAt::Far)];
    let output = [track(1, Kind::Events), events(1, TickAt::Tens(1), 1)];
    let hide = Step::Hide { recording: Recording::Two };
    let again = [Step::Reopen, own_clock(1)];
    let hidden = [[hide].as_slice(), &device_clocks, &detour, &output, &again, &output].concat();
    vec![
        // a clock of the module between the devices is a way around the map that was recorded
        seed("s1-map-around-a-recording", Takes, [device_clocks.as_slice(), &detour, &output].concat()),
        // with the recording of the map hidden, the module's maps would join the devices alone
        seed("s1-map-of-a-hidden-recording", Takes, hidden),
        // refused before the fixes too: the sink takes no owner that is no input
        seed(
            "s2-owner-is-a-stranger",
            Refuses,
            vec![
                own_clock(1),
                Step::Track { number: 1, clock: 1, kind: Kind::Events, owner: Owner::Stranger },
                events(1, TickAt::Tens(1), 1),
            ],
        ),
        // a source made after the gap numbered the items otherwise than the one before it
        seed(
            "s3-new-source-after-a-gap",
            Takes,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                Step::Break,
                events(1, TickAt::Tens(1), 1),
                Step::Read,
                gap(Many::Five),
                events(1, TickAt::Tens(2), 2),
                Step::Read,
                Step::Break,
                events(1, TickAt::Tens(3), 1),
                Step::Read,
            ],
        ),
        // the mark of track 1 was said of its clock, and so of track 2
        seed(
            "s4-mark-before-a-later-track",
            Takes,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                Step::Mark { track: 1, until: TickAt::Tens(100) },
                track(2, Kind::Events),
                Step::Break,
                Step::Read,
                events(2, TickAt::Tens(1), 2),
                Step::Read,
            ],
        ),
        seed(
            "s5-maps-replaced-without-end",
            Refuses,
            vec![
                own_clock(1),
                clock(2, Whose::OtherOwn),
                Step::Map { from: 1, to: 2, ahead: TickAt::Tens(0), segments: Segments::Many },
                Step::Repeat { last: 1, times: 255 },
                Step::Repeat { last: 1, times: 255 },
                Step::Repeat { last: 1, times: 255 },
                Step::Repeat { last: 1, times: 255 },
            ],
        ),
        // passes before the fixes too: the result was right, only the work grew with the square of the gaps
        seed(
            "s6-gaps-one-by-one",
            Takes,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                Step::Break,
                gap(Many::One),
                events(1, TickAt::Tens(1), 1),
                Step::Read,
                Step::Repeat { last: 3, times: 255 },
            ],
        ),
    ]
}

/// The seeds of the other findings: values at the end of their range, clocks of devices, and what a run says of itself. Each fails on
/// the store before the fixes.
fn findings_of_values() -> Vec<Seed> {
    use Sink::{Refuses, Takes};

    vec![
        // the end after the last tick overflowed in the timeline
        seed(
            "s8-event-at-the-last-tick",
            Takes,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                events(1, TickAt::Tens(1), 1),
                events(1, TickAt::Max, 1),
                end(1),
            ],
        ),
        seed(
            "s9-device-clock-at-another-rate",
            Refuses,
            vec![
                Step::Clock { number: 1, whose: Whose::Device1, said: Said::OtherRate },
                track(1, Kind::Events),
            ],
        ),
        seed(
            "s9-device-clock-with-another-name",
            Refuses,
            vec![
                Step::Clock { number: 1, whose: Whose::Device2, said: Said::OtherLabel },
                track(1, Kind::Events),
            ],
        ),
        seed(
            "s10-gap-in-a-finished-run",
            Takes,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                events(1, TickAt::Tens(1), 1),
                gap(Many::Five),
                events(1, TickAt::Tens(2), 1),
                end(1),
            ],
        ),
        seed(
            "s11-output-without-end",
            Refuses,
            vec![
                own_clock(1),
                track(1, Kind::Events),
                Step::Events {
                    track: 1,
                    at: TickAt::Tens(1),
                    count: 4,
                    ends: Ends::AtStart,
                    payload: Payload::Large,
                },
                Step::Repeat { last: 1, times: 255 },
            ],
        ),
        // was taken, and then the run could not be closed
        seed(
            "s12-samples-past-the-last-tick",
            Refuses,
            vec![
                own_clock(1),
                track(1, Kind::Series),
                Step::Samples { track: 1, at: TickAt::Max, count: 2 },
            ],
        ),
    ]
}

/// The seed of a finding of the target itself: a run without a clock of its own under a key was copied with the definition that
/// another run gave the key, and the project of the copy refused it. It fails on the store before each run owned its clocks.
fn finding_of_a_copy() -> Seed {
    let other = |said| Step::Clock { number: 3, whose: Whose::OtherOwn, said };
    let steps = vec![
        own_clock(1),
        other(Said::Same),
        map(3, TickAt::Tens(1)),
        Step::Reopen,
        own_clock(1),
        track(3, Kind::Series),
        other(Said::OtherLabel),
        Step::Reopen,
        own_clock(1),
        track(1, Kind::Events),
    ];
    seed("copy-with-the-clock-of-another-run", Sink::Takes, steps)
}

/// The seeds that are no finding: an honest feed of everything, so a run of the target begins with one, and a feed that this
/// harness once took for a loss.
fn honest() -> Vec<Seed> {
    let steps = vec![
        own_clock(1),
        clock(2, Whose::Device1),
        map(2, TickAt::Tens(3)),
        track(1, Kind::Events),
        track(2, Kind::Series),
        Step::Track { number: 4, clock: 2, kind: Kind::Events, owner: Owner::Input1 },
        Step::Break,
        events(1, TickAt::Tens(1), 3),
        Step::Samples { track: 2, at: TickAt::Tens(1), count: 4 },
        Step::Samples { track: 2, at: TickAt::Tens(1), count: 4 },
        events(4, TickAt::Tens(2), 4),
        Step::Read,
        Step::Late { track: 1, items: Many::Five },
        Step::Mark { track: 1, until: TickAt::Tens(9) },
        Step::Samples { track: 2, at: TickAt::Far, count: 2 },
        Step::Break,
        events(1, TickAt::Tens(9), 2),
        end(1),
        end(2),
        end(4),
        Step::Read,
        Step::Reopen,
        own_clock(1),
        track(1, Kind::Events),
        events(1, TickAt::Min, 1),
        end(1),
    ];
    // both gaps wait for the item after them
    let two_causes = vec![
        own_clock(1),
        track(1, Kind::Events),
        Step::Gap { track: 1, items: Many::One, cause: Cause::Damaged },
        Step::Gap { track: 1, items: Many::One, cause: Cause::FellBehind },
    ];
    vec![
        seed("honest", Sink::Takes, steps),
        seed("two-causes-at-the-end", Sink::Takes, two_causes),
    ]
}

fn levels(at: TickAt, count: u8, lose: Loses) -> Step {
    Step::Levels { track: 1, at, count, lose }
}

/// Banks of digital signals, honest, at the ends of the time there is and where a feed goes on.
fn banks() -> Vec<Seed> {
    let begin = [own_clock(1), track(1, Kind::Bank)];
    let gone = Step::Gap { track: 1, items: Many::One, cause: Cause::FellBehind };
    let mark = |until| Step::Mark { track: 1, until };
    let all = [
        levels(TickAt::Tens(1), 3, Loses::No),
        Step::Read,
        mark(TickAt::Tens(5)),
        levels(TickAt::Tens(7), 2, Loses::Yes),
        Step::Break,
        gone,
        Step::Read,
        levels(TickAt::Tens(20), 4, Loses::No),
        Step::Break,
        levels(TickAt::Tens(21), 1, Loses::No),
        end(1),
    ];
    let ends_of_time = [
        levels(TickAt::Min, 2, Loses::No),
        Step::Read,
        levels(TickAt::BeforeMax, 4, Loses::Yes),
        mark(TickAt::Max),
        end(1),
    ];
    let gap_at_the_end = [levels(TickAt::Tens(1), 1, Loses::No), gone, Step::Break, mark(TickAt::Far), end(1)];
    let many = [levels(TickAt::Min, 4, Loses::No), Step::Repeat { last: 1, times: 64 }, Step::Reopen];
    let many_again = [begin.as_slice(), &[levels(TickAt::Tens(1), 1, Loses::No)]].concat();
    let mark_first = [mark(TickAt::Tens(1)), levels(TickAt::Tens(2), 2, Loses::No), end(1)];
    vec![
        seed("bank-mark-first", Sink::Takes, [begin.as_slice(), &mark_first].concat()),
        seed("bank", Sink::Takes, [begin.as_slice(), &all].concat()),
        seed("bank-ends-of-time", Sink::Takes, [begin.as_slice(), &ends_of_time].concat()),
        seed("bank-gap-at-the-end", Sink::Takes, [begin.as_slice(), &gap_at_the_end].concat()),
        seed("bank-many-blocks", Sink::Takes, [begin.as_slice(), &many, &many_again].concat()),
    ]
}

fn seeds() -> Vec<Seed> {
    findings_of_tracks()
        .into_iter()
        .chain(banks())
        .chain(findings_of_values())
        .chain([finding_of_a_copy()])
        .chain(honest())
        .collect()
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-store")
}

fn check_sink(seed: &Seed, refused: &[String]) {
    let did = if refused.is_empty() { Sink::Takes } else { Sink::Refuses };
    assert_eq!(did, seed.sink, "{}: the sink refused {refused:?}", seed.name);
}

/// The files that the fuzz target begins with are the steps above, and no other file is there.
#[test]
fn seeds_are_their_steps() {
    let mut names = BTreeSet::new();
    for seed in seeds() {
        let bytes = std::fs::read(folder().join(seed.name)).unwrap_or_else(|e| panic!("{}: {e}", seed.name));
        assert_eq!(decode(&bytes), seed.steps, "the steps of {}", seed.name);
        assert_eq!(encode(&seed.steps), bytes, "the bytes of {}", seed.name);
        names.insert(seed.name.to_owned());
    }
    let files = std::fs::read_dir(folder()).expect("the folder of the seeds");
    let files: BTreeSet<String> = files.map(|f| f.expect("a seed").file_name().into_string().expect("a plain name")).collect();
    assert_eq!(files, names, "each seed has its steps in this file");
}

#[test]
fn seeds_do_no_harm_in_memory() {
    for seed in seeds() {
        println!("{}", seed.name);
        check_sink(&seed, &run(&seed.steps, None));
    }
}

/// In a file the store is closed and opened again where a seed says so, and the file is whole after it.
#[test]
fn seeds_do_no_harm_in_a_file() {
    for seed in seeds() {
        println!("{}", seed.name);
        let folder = tempfile::tempdir().expect("a folder");
        check_sink(&seed, &run(&seed.steps, Some(folder.path())));
        let file = folder.path().join("project.wwt");
        let found = check(&file, &StoreOptions::deterministic()).expect("the project file reads");
        assert_eq!(found.verdict(), Verdict::Whole, "{}: the file after it", seed.name);
    }
}
