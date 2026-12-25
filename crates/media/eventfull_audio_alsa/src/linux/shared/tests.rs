//! Shared use against a scripted sound server and a card made of files: no card is opened.

use std::fs;
use std::time::Duration;

use eventfull_audio_in::{AudioInput, CaptureStream, Captured, EventOwned, Mode, Period, RefusalOwned, SessionState, StopCauseOwned};
use eventfull_pulse::message::{Command, Recorder, Source, VOLUME_NORM};
use eventfull_pulse::tag::Properties;
use eventfull_pulse::{Answer, Client, Cookie, FakeServer};
use exact_units::Nanos;
use tempfile::TempDir;

use super::{Desktop, Served, served};
use crate::linux::card::{self, Found};
use crate::linux::input::{AlsaInput, Settings};
use crate::linux::{AlsaStream, probe, reserve::Asker};
use crate::procfs::Proc;
use crate::sysfs::Sys;

const ID: &str = "hw:CARD=Example,DEV=0";
/// The card's index: past any card of a real system, whose mixer is then not read.
const CARD: u32 = 93;
const PATIENCE: Duration = Duration::from_secs(60);
/// Bytes of a stereo frame of 32-bit floats.
const FRAME: usize = 8;

/// One card with a capture device, and the input that sees only it.
struct Bench {
    root: TempDir,
    input: AlsaInput,
}

fn bench(desktop: Desktop) -> Bench {
    let root = tempfile::tempdir().expect("a scratch folder");
    let pcm = root.path().join(format!("asound/card{CARD}/pcm0c/sub0"));
    fs::create_dir_all(&pcm).expect("a scratch folder");
    fs::write(pcm.join("status"), "closed\n").expect("a scratch file");
    let cards = format!("{CARD} [Example        ]: USB-Audio - Example Input\n                      Example Input at usb-1, high speed\n");
    fs::write(root.path().join("asound/cards"), cards).expect("a scratch file");
    let settings = Settings {
        proc: Proc::at(root.path()),
        sys: Sys::at(root.path()),
        asker: Asker { application: "a test".to_owned(), priority: 0 },
        desktop,
    };
    Bench { root, input: AlsaInput { settings } }
}

fn desktop(server: &FakeServer) -> Desktop {
    let server = server.clone();
    Desktop::new(move |application| Client::over(server.connect(), &Cookie::none(), application).map(Some))
}

fn served_by(server: &FakeServer) -> Bench {
    bench(desktop(server))
}

fn input(index: u32) -> Source {
    FakeServer::input(index, CARD, 0)
}

fn set(source: &mut Source, key: &str, value: &str) {
    source.properties.0.retain(|(name, _)| name != key);
    source.properties.0.push((key.to_owned(), value.to_owned()));
}

impl Bench {
    fn found(&self) -> Found {
        card::find(&self.input.settings.proc, ID).expect("the card is there")
    }

    fn served(&self) -> Served {
        served(&self.input.settings).expect("the server answers")
    }

    fn open(&self) -> AlsaStream {
        self.input.open_shared(ID, Period::Default).expect("opens")
    }
}

/// What a stream gave: its next block's position and bytes, or its next event.
#[derive(Debug, PartialEq)]
enum Got {
    Block(u64, Vec<u8>),
    Event(EventOwned),
}

fn next(stream: &mut AlsaStream) -> Got {
    loop {
        match stream.next(PATIENCE).expect("reads") {
            Some(Captured::Block(block)) => return Got::Block(block.position.get(), block.samples.to_vec()),
            // A test's server sends samples when told: the wait between them is not what a test is about.
            Some(Captured::Event(EventOwned::Stalled { .. })) | None => {}
            Some(Captured::Event(event)) => return Got::Event(event),
        }
    }
}

fn stopped(stream: &mut AlsaStream) -> StopCauseOwned {
    loop {
        if let Got::Event(EventOwned::Stopped { cause }) = next(stream) {
            return cause;
        }
    }
}

#[test]
fn an_endpoint_offers_shared_use_at_the_servers_format() {
    let server = FakeServer::new(vec![
        FakeServer::monitor(1, CARD, 0),
        input(2),
        FakeServer::input(3, CARD, 1),
        FakeServer::input(4, 5, 0),
    ]);
    let bench = served_by(&server);
    let endpoints = bench.input.endpoints().expect("lists");
    let [endpoint] = endpoints.as_slice() else {
        panic!("one card: {endpoints:?}")
    };
    assert!(endpoint.offers(Mode::Exclusive));
    assert!(endpoint.quiet_to_open());
    let shared = endpoint.shared().expect("offered");
    assert_eq!(shared.engine, "PulseAudio (on a fake)");
    assert_eq!((shared.format.rate.get(), shared.format.channels.get()), (48_000, 2));
    assert_eq!(bench.served().source(&bench.found()).map(|source| source.index), Some(2));
}

#[test]
fn what_a_card_plays_is_never_its_input() {
    let bench = served_by(&FakeServer::new(vec![FakeServer::monitor(1, CARD, 0)]));
    assert_eq!(bench.served().offer(&bench.found()), None);
}

#[test]
fn a_bluetooth_headset_is_not_quiet_to_open() {
    for (key, value) in [("device.bus", "bluetooth"), ("device.api", "bluez5")] {
        let mut headset = input(1);
        set(&mut headset, key, value);
        let bench = served_by(&FakeServer::new(vec![headset]));
        assert!(!bench.input.endpoints().expect("lists").remove(0).quiet_to_open(), "{key}");
    }
}

#[test]
fn of_several_sources_the_default_goes_first_then_the_one_in_use() {
    let server = FakeServer::new(vec![FakeServer::input(1, 5, 0), input(2), input(3)]);
    let bench = served_by(&server);
    let index = || bench.served().source(&bench.found()).map(|source| source.index);
    assert_eq!(index(), Some(2));
    server.set_recorders(vec![Recorder {
        source: Some(3),
        paused: false,
        properties: Properties::default(),
    }]);
    assert_eq!(index(), Some(3));
}

#[test]
fn without_a_server_only_exclusive_use_is_offered() {
    let bench = bench(Desktop::new(|_| Ok(None)));
    let endpoint = bench.input.endpoints().expect("lists").remove(0);
    assert!(endpoint.offers(Mode::Exclusive));
    assert!(!endpoint.offers(Mode::Shared));
    let Err(RefusalOwned::Unsupported { what }) = bench.input.open_shared(ID, Period::Default) else {
        panic!("refused")
    };
    assert!(what.contains("no sound server"), "{what}");
}

#[test]
fn who_records_and_the_servers_levels_are_read() {
    let mut quiet = input(2);
    quiet.volumes = vec![VOLUME_NORM / 2; 2];
    let server = FakeServer::new(vec![quiet]);
    let properties = [("application.name", "a call"), ("application.process.id", "77")];
    let properties = Properties(properties.map(|(key, value)| (key.to_owned(), value.to_owned())).to_vec());
    server.set_recorders(vec![
        Recorder { source: Some(2), paused: false, properties },
        Recorder { source: None, paused: false, properties: Properties::default() },
        // One of the server's own filters.
        Recorder {
            source: Some(2),
            paused: false,
            properties: Properties::default(),
        },
    ]);
    let bench = served_by(&server);
    let clients = bench.served().clients(&bench.found());
    let [call] = clients.as_slice() else {
        panic!("one program records from the card: {clients:?}")
    };
    assert_eq!((call.process, call.name.as_str(), call.state), (77, "a call", SessionState::Active));
    let levels = bench.served().levels(&bench.found()).expect("read");
    assert!((levels.gain.get() + 18.06).abs() < 0.01);
}

#[test]
fn a_stream_gives_the_samples_in_order_from_position_zero() {
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let mut stream = bench.open();
    let info = stream.info().clone();
    assert_eq!(
        (info.mode, info.backend.as_str(), info.period),
        (Mode::Shared, "sound server shared", Nanos::new(20_000_000))
    );
    stream.start().expect("starts");
    server.samples(&[1; 960 * FRAME]);
    // More than one period at once comes in parts.
    server.samples(&[2; 1_000 * FRAME]);
    assert!(matches!(next(&mut stream), Got::Event(EventOwned::Started { .. })));
    assert_eq!(next(&mut stream), Got::Block(0, vec![1; 960 * FRAME]));
    assert_eq!(next(&mut stream), Got::Block(960, vec![2; 960 * FRAME]));
    assert_eq!(next(&mut stream), Got::Block(1_920, vec![2; 40 * FRAME]));
    stream.stop().expect("stops");
    assert_eq!(stopped(&mut stream), StopCauseOwned::Caller);
}

#[test]
fn a_change_of_the_servers_gain_is_told() {
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let mut stream = bench.open();
    stream.start().expect("starts");
    assert!(matches!(next(&mut stream), Got::Event(EventOwned::Started { .. })));
    server.change(2, |source| source.mute = true);
    let Got::Event(EventOwned::StateChanged { volume, mute }) = next(&mut stream) else {
        panic!("told")
    };
    assert!(mute);
    assert!(volume.master.get().abs() < 1e-3);
}

#[test]
fn a_source_that_vanishes_ends_the_stream() {
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let mut stream = bench.open();
    stream.start().expect("starts");
    server.remove(2);
    assert_eq!(
        stopped(&mut stream),
        StopCauseOwned::Invalidated { code: 0 },
        "the card is there: another program took it"
    );
    let Err(RefusalOwned::Unsupported { what }) = bench.input.open_shared(ID, Period::Default) else {
        panic!("refused")
    };
    assert!(what.contains("does not have the device now"), "{what}");

    server.add(input(8));
    let mut stream = bench.open();
    stream.start().expect("starts");
    fs::write(bench.root.path().join("asound/cards"), "--- no soundcards ---\n").expect("a scratch file");
    server.remove(8);
    assert_eq!(stopped(&mut stream), StopCauseOwned::DeviceGone, "the card was unplugged");
}

#[test]
fn a_server_that_goes_away_ends_the_stream() {
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let mut stream = bench.open();
    stream.start().expect("starts");
    server.hang_up();
    assert_eq!(stopped(&mut stream), StopCauseOwned::Invalidated { code: 0 });
}

#[test]
fn a_hostile_server_ends_the_stream_as_failed() {
    let half_a_frame = [0; FRAME / 2];
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let mut stream = bench.open();
    stream.start().expect("starts");
    server.samples(&half_a_frame);
    assert!(matches!(stopped(&mut stream), StopCauseOwned::Failed { .. }));

    let mut stream = bench.open();
    stream.start().expect("starts");
    server.raw(&[0xFF; 20]);
    assert!(matches!(stopped(&mut stream), StopCauseOwned::Failed { .. }));
}

#[test]
fn a_start_the_server_refuses_is_told_to_the_caller() {
    let server = FakeServer::new(vec![input(2)]);
    server.answer(Command::CORK_RECORD_STREAM, Answer::Refused(15));
    let mut stream = served_by(&server).open();
    assert!(stream.start().is_err());
}

#[test]
fn a_period_the_server_cannot_keep_is_refused() {
    let bench = served_by(&FakeServer::new(vec![input(2)]));
    let asked = Nanos::new(1_000_000);
    let refused = bench.input.open_shared(ID, Period::Asked { period: asked }).err();
    assert!(matches!(refused, Some(RefusalOwned::PeriodRefused { .. })), "{refused:?}");
}

#[test]
fn an_input_without_a_card_is_an_endpoint_for_shared_use_alone() {
    let mut filtered = input(7);
    filtered.properties.0.retain(|(key, _)| !key.starts_with("alsa.") && !key.starts_with("api.alsa."));
    filtered.mute = true;
    let id = format!("pulse:{}", filtered.name);
    let mut played = filtered.clone();
    (played.index, played.monitor_of) = (8, Some(8));
    let server = FakeServer::new(vec![input(2), filtered, played]);
    let bench = served_by(&server);
    let endpoints = bench.input.endpoints().expect("lists");
    let [card, cardless] = endpoints.as_slice() else {
        panic!("a card and an input without one: {endpoints:?}")
    };
    assert_eq!((card.id.as_str(), cardless.id.as_str()), (ID, id.as_str()));
    assert!(!cardless.offers(Mode::Exclusive));
    assert!(cardless.quiet_to_open());

    let probe = bench.input.probe(&id).expect("probes");
    assert_eq!(probe.formats, [] as [eventfull_audio_in::Format; 0]);
    let state = bench.input.state(&id).expect("reads");
    assert!(state.engine.expect("told").mute, "muted in the system's settings");
    let format = cardless.shared().expect("shared").format;
    assert!(matches!(
        bench.input.open(&id, format, Period::Default).err(),
        Some(RefusalOwned::Unsupported { .. })
    ));

    let mut stream = bench.input.open_shared(&id, Period::Default).expect("opens");
    stream.start().expect("starts");
    server.remove(7);
    assert_eq!(stopped(&mut stream), StopCauseOwned::DeviceGone);
    assert!(matches!(bench.input.state(&id).err(), Some(RefusalOwned::NoSuchEndpoint { .. })));
}

#[test]
fn a_card_only_the_server_and_this_program_have_open_is_idle() {
    let server = FakeServer::new(vec![input(2)]);
    let bench = served_by(&server);
    let is_idle = |recorders| {
        server.set_recorders(recorders);
        probe::is_idle(&bench.input.settings, &bench.found(), &bench.served())
    };
    let named = |process: u32| {
        let names = [
            ("application.name", "A call".to_owned()),
            ("application.process.id", process.to_string()),
        ];
        let properties = Properties(names.map(|(key, value)| (key.to_owned(), value)).to_vec());
        Recorder { source: Some(2), paused: false, properties }
    };
    assert!(is_idle(Vec::new()));
    assert!(is_idle(vec![named(std::process::id())]), "this program's own shared stream");
    assert!(!is_idle(vec![named(1)]), "a call");
    let filter = Recorder {
        source: Some(2),
        paused: false,
        properties: Properties::default(),
    };
    assert!(!is_idle(vec![filter]), "a call may listen behind it");
}
