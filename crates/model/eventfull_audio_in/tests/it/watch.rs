use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_audio_in::{
    AudioInputServer, ChangeKind, Container, Due, FakeEndpoint, FakeInput, Format, NoticeOwned, ProbeCause, Probed, SETTLE, Settle,
    UMC202HD_ID,
};
use futures_lite::future::block_on;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathAnswer, PathOp};

/// The item id of `AudioInputApi`'s `probed`.
const PROBED: u32 = 14;
/// The item id of `AudioInputApi`'s `format`.
const FORMAT: u32 = 4;

/// Longest a test waits for the follow thread: far past [SETTLE] and any load.
const WAIT_MAX: Duration = Duration::from_secs(60);

#[test]
fn a_burst_settles_into_one_probe_after_its_last_change() {
    let start = Instant::now();
    let mut settle = Settle::default();
    assert_eq!(settle.due(start, false), Due::Idle);

    settle.told(ChangeKind::State, start);
    settle.told(ChangeKind::Property, start + SETTLE / 2);
    assert_eq!(settle.due(start + SETTLE, false), Due::Wait(SETTLE / 2), "quiet only since the last change");
    assert_eq!(
        settle.due(start + SETTLE * 2, false),
        Due::Probe(ChangeKind::Property),
        "the last kind of the burst"
    );
    assert_eq!(settle.due(start + SETTLE * 3, false), Due::Idle, "a probe forgets the burst");
}

#[test]
fn an_open_stream_holds_the_probe_until_it_closes() {
    let start = Instant::now();
    let mut settle = Settle::default();
    settle.told(ChangeKind::OutputSessions, start);

    assert_eq!(settle.due(start + SETTLE, true), Due::Open(ChangeKind::OutputSessions));
    assert!(settle.pending(), "kept while the stream is open");
    assert_eq!(settle.due(start + SETTLE * 9, false), Due::Probe(ChangeKind::OutputSessions));
}

/// Waits until `done` holds, at most [WAIT_MAX].
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT_MAX;
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not within {WAIT_MAX:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn probed(server: &AudioInputServer<FakeInput>) -> Option<Probed> {
    let PathAnswer::Bytes(bytes) = block_on(server.request(&CallContext::local(), &[PROBED], PathOp::Call(Vec::new()))).expect("answers")
    else {
        panic!("probed answers bytes");
    };
    Result::<Option<Probed>, eventfull_audio_in::RefusalOwned>::from_ww_bytes_owned(&bytes)
        .expect("decodes")
        .expect("answered")
}

#[test]
fn a_change_the_system_tells_probes_again_and_says_why() {
    let input = Arc::new(FakeInput::new(FakeEndpoint::umc202hd()));
    let server = AudioInputServer::new(Arc::clone(&input), UMC202HD_ID);
    assert_eq!(probed(&server), None, "nothing probed yet");
    server.probe().expect("probes");
    let first = probed(&server).expect("probed");
    assert_eq!((first.cause, first.count.get()), (ProbeCause::First, 1));

    let following = server.follow().expect("the fake tells changes");
    input.tell_change("another endpoint", ChangeKind::State);
    input.tell_change(UMC202HD_ID, ChangeKind::Device);
    until("probed again", || probed(&server).is_some_and(|p| p.count.get() == 2));
    let again = probed(&server).expect("probed");
    assert_eq!(again.cause, ProbeCause::Changed { kind: ChangeKind::Device });
    assert!(again.taken >= first.taken);
    assert_eq!(input.probes(), 2, "the other endpoint's change asked nothing");

    drop(following);
    assert_eq!(input.watches(), 0, "dropped, it watches no more");
}

#[test]
fn a_change_while_a_stream_is_open_is_a_notice_and_probes_after_it_closes() {
    let input = Arc::new(FakeInput::new(FakeEndpoint::umc202hd()));
    let server = AudioInputServer::new(Arc::clone(&input), UMC202HD_ID);
    let format = Some(Format::int(48_000, 2, Container::bounded(32), 24).with_mask(0x3));
    let bytes = format.to_ww_bytes_owned().expect("encodes");
    block_on(server.request(&CallContext::local(), &[FORMAT], PathOp::Write(bytes))).expect("written");
    server.probe().expect("probes");
    let _following = server.follow().expect("the fake tells changes");
    let stream = server.open().expect("opens");

    input.tell_change(UMC202HD_ID, ChangeKind::OutputSessions);
    let changed = NoticeOwned::Changed { kind: ChangeKind::OutputSessions };
    until("told as a notice", || server.notices().expect("notices").contains(&changed));
    assert_eq!(input.probes(), 1, "no probe while the stream is open");

    drop(stream);
    until("probed once closed", || input.probes() == 2);
    let notices = server.notices().expect("notices");
    assert_eq!(notices.iter().filter(|notice| **notice == changed).count(), 1, "told once: {notices:?}");
}
