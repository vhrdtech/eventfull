//! The fuzz target's seeds, replayed; they are messages of the fake server, whole and cut.

use exact_units::{Micros, Secs};
use std::collections::BTreeMap;
use std::path::PathBuf;

use eventfull_pulse::fuzz::messages;
use eventfull_pulse::message::{Command, Recorder, VERSION, VERSION_MIN, request};
use eventfull_pulse::tag::{Properties, Spec, Writer};
use eventfull_pulse::{Header, write_recorder, write_source};

/// The seeds' folder.
fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("seeds")
}

/// Every seed by its name.
fn seeds() -> BTreeMap<String, Vec<u8>> {
    let newest = u8::try_from(VERSION - VERSION_MIN).expect("fits");
    let with = |write: &dyn Fn(&mut Writer)| {
        let mut to = Writer::default();
        write(&mut to);
        let mut seed = vec![newest];
        seed.extend(to.into_bytes());
        seed
    };
    let sources = with(&|to| {
        write_source(&eventfull_pulse::FakeServer::input(1, 0, 0), to);
        write_source(&eventfull_pulse::FakeServer::monitor(2, 0, 0), to);
    });
    let recorder = Recorder {
        source: Some(1),
        paused: true,
        properties: Properties(vec![("application.name".into(), "a".into())]),
    };
    let event = request(Command::SUBSCRIBE_EVENT, u32::MAX, |to| {
        to.u32(0x21).u32(4);
    });
    let stream = with(&|to| {
        to.u32(7).u32(1).u32(4_194_304).u32(3_840).spec(Spec { format: 5, channels: 2, rate: 48_000 });
    });
    let delay = with(&|to| {
        to.usec(Micros::new(0))
            .usec(Micros::new(5_000))
            .bool(true)
            .time(Secs::new(0), Micros::new(0))
            .time(Secs::new(0), Micros::new(0))
            .s64(0)
            .s64(0);
    });
    let mut header = vec![newest];
    header.extend(Header::write(12, None));
    let mut seeds = BTreeMap::from([
        ("cut_source".to_owned(), sources.iter().copied().take(sources.len() / 3).collect()),
        ("sources".to_owned(), sources),
        ("recorder".to_owned(), with(&|to| write_recorder(&recorder, to))),
        ("event".to_owned(), [vec![newest], event].concat()),
        ("stream".to_owned(), stream),
        ("delay".to_owned(), delay),
        ("header".to_owned(), header),
        // Four gigabytes announced for a property's value.
        (
            "long_property".to_owned(),
            vec![newest, b'P', b't', b'k', 0, b'L', 255, 255, 255, 255, b'x', 255, 255, 255, 255, 1],
        ),
    ]);
    seeds.insert("empty".to_owned(), Vec::new());
    seeds
}

#[test]
fn every_seed_reads_without_a_panic() {
    let mut replayed = 0;
    for entry in std::fs::read_dir(folder()).expect("the seeds' folder") {
        let bytes = std::fs::read(entry.expect("an entry").path()).expect("a seed");
        messages(&bytes);
        replayed += 1;
    }
    assert!(replayed >= seeds().len(), "{replayed} seeds");
}

#[test]
fn the_seeds_reach_each_message() {
    let seeds = seeds();
    let seen = |name: &str| messages(seeds.get(name).expect("a seed"));
    assert_eq!(seen("sources").sources, Some(2));
    assert_eq!(seen("recorder").recorders, Some(1));
    assert_eq!(seen("cut_source").sources, None);
    assert!(seen("event").kind);
    assert!(seen("stream").answer);
    assert!(seen("delay").answer);
    assert!(seen("header").header);
}

/// Writes the seeds made here into the folder; run by hand after a change of the messages.
#[test]
#[ignore = "writes the seeds into the repository"]
fn write_seeds() {
    std::fs::create_dir_all(folder()).expect("the folder");
    for (name, bytes) in seeds() {
        std::fs::write(folder().join(name), bytes).expect("writes");
    }
}
