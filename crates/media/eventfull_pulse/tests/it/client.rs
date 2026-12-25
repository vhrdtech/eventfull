//! The client over a socket pair: what it reads of a server, its record stream, and servers that misbehave.

use std::time::Duration;

use eventfull_pulse::message::{Command, Event, Record, Recorder, VOLUME_NORM};
use eventfull_pulse::tag::Properties;
use eventfull_pulse::{Answer, Client, Cookie, Error, FakeServer, Header, Incoming};

const PATIENCE: Duration = Duration::from_secs(60);

fn connect(server: &FakeServer) -> Result<Client, Error> {
    Client::over(server.connect(), &Cookie::none(), "a test")
}

fn server() -> FakeServer {
    FakeServer::new(vec![FakeServer::input(4, 1, 0), FakeServer::monitor(5, 1, 0)])
}

fn record(source: u32) -> Record {
    Record {
        source,
        rate: 48_000,
        map: vec![1, 2],
        fragment: 3_840,
        name: "test".to_owned(),
    }
}

/// The next thing that is not an answer.
fn next(client: &mut Client) -> Result<Told, Error> {
    loop {
        match client.next(PATIENCE)? {
            Some(Incoming::Event(event)) => return Ok(Told::Event(event)),
            Some(Incoming::Samples { bytes, .. }) => return Ok(Told::Samples(bytes.to_vec())),
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Told {
    Event(Event),
    Samples(Vec<u8>),
}

#[test]
fn reads_the_server_its_sources_and_who_records() {
    let server = server();
    let properties = [("application.name", "a call"), ("application.process.id", "77")];
    let properties = Properties(properties.map(|(key, value)| (key.to_owned(), value.to_owned())).to_vec());
    server.set_recorders(vec![Recorder { source: Some(4), paused: false, properties }]);
    let mut client = connect(&server).expect("connects");
    let about = client.server().expect("answers");
    assert_eq!(about.title(), "PulseAudio (on a fake)");
    assert_eq!(client.sources().expect("answers"), [FakeServer::input(4, 1, 0), FakeServer::monitor(5, 1, 0)]);
    let recorders = client.recorders().expect("answers");
    let [recorder] = recorders.as_slice() else {
        panic!("one program records: {recorders:?}")
    };
    assert_eq!((recorder.program(), recorder.process(), recorder.source), ("a call", Some(77), Some(4)));
}

#[test]
fn records_what_the_source_gives_once_started() {
    let server = server();
    let mut client = connect(&server).expect("connects");
    let stream = client.record(&record(4)).expect("records");
    assert_eq!((stream.spec, stream.fragment), (record(4).spec(), 3_840));
    server.samples(&[1; 8]);
    client.run(stream.channel).expect("asks");
    server.wait_for(Command::CORK_RECORD_STREAM);
    server.samples(&[2; 8]);
    assert_eq!(next(&mut client).expect("reads"), Told::Samples(vec![2; 8]), "nothing comes of a paused stream");
}

#[test]
fn tells_a_source_that_changes_and_one_that_vanishes() {
    let server = server();
    let mut client = connect(&server).expect("connects");
    client.subscribe().expect("subscribes");
    let stream = client.record(&record(4)).expect("records");
    server.change(4, |source| source.volumes = vec![VOLUME_NORM / 2; 2]);
    assert_eq!(next(&mut client).expect("reads"), Told::Event(Event::SourceChanged { index: 4 }));
    server.remove(4);
    assert_eq!(next(&mut client).expect("reads"), Told::Event(Event::SourceGone { index: 4 }));
    assert_eq!(next(&mut client).expect("reads"), Told::Event(Event::StreamKilled { channel: stream.channel }));
    let gone = client.record(&record(4)).expect_err("no such source");
    assert!(gone.is_gone(), "{gone}");
}

#[test]
fn an_event_during_a_call_is_kept() {
    let server = server();
    let mut client = connect(&server).expect("connects");
    server.change(4, |source| source.mute = true);
    client.server().expect("answers");
    assert_eq!(next(&mut client).expect("reads"), Told::Event(Event::SourceChanged { index: 4 }));
}

#[test]
fn a_server_that_goes_away_ends_the_connection() {
    let server = server();
    let mut client = connect(&server).expect("connects");
    server.hang_up();
    assert!(matches!(client.next(PATIENCE), Err(Error::Closed)));
    server.answer(Command::GET_SOURCE_INFO_LIST, Answer::HangUp);
    let mut client = connect(&server).expect("connects");
    assert!(matches!(client.sources(), Err(Error::Closed)));
}

#[test]
fn a_refusal_names_itself() {
    let server = server();
    server.answer(Command::AUTH, Answer::Refused(1));
    let refused = connect(&server).expect_err("refused");
    assert!(refused.is_denied(), "{refused}");
}

#[test]
fn hostile_messages_end_the_connection() {
    let mut endless = Header::write(0, None);
    endless[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut in_shared_memory = Header::write(4, None);
    in_shared_memory[16] = 0x80;
    let mut of_nothing = Header::write(1, None).to_vec();
    of_nothing.push(b'?');
    for hostile in [endless.to_vec(), in_shared_memory.to_vec(), of_nothing] {
        let server = server();
        server.answer(Command::GET_SERVER_INFO, Answer::Raw(hostile.clone()));
        let mut client = connect(&server).expect("connects");
        assert!(matches!(client.server(), Err(Error::Malformed { .. })), "{hostile:?}");
    }
}

#[test]
fn a_message_in_pieces_is_read_whole() {
    let server = server();
    let mut client = connect(&server).expect("connects");
    let mut message = Header::write(4, Some(3)).to_vec();
    message.extend([1, 2, 3, 4]);
    let (first, rest) = message.split_at(9);
    server.raw(first);
    assert_eq!(client.next(Duration::from_millis(1)).expect("waits"), None);
    server.raw(rest);
    assert_eq!(next(&mut client).expect("reads"), Told::Samples(vec![1, 2, 3, 4]));
}
