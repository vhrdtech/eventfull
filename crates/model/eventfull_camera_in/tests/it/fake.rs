//! The fake camera in every state it can be in.

use std::time::Duration;

use eventfull_camera_in::{
    Ask, CameraInput, CameraStream, Captured, ControlSettingOwned, EXPOSURE_ID, EventOwned, FakeCamera, FakeInput, FakePace, FakeStep,
    FakeStream, Format, FourCc, FrameMark, HolderOwned, MAY_SLOW_ID, Reading, RefusalOwned, StopCauseOwned, read_picture,
};
use eventfull_image::decode_picture;
use exact_units::{Count, Index, Nanos};

const ID: &str = FakeCamera::WEBCAM_ID;
const HD: Ask = Ask::new(FourCc::MJPG, 1920, 1080, 30);
const RAW: Ask = Ask::new(FourCc::YUYV, 640, 480, 30);
const MS: u64 = 1_000_000;

struct Taken {
    marks: Vec<FrameMark>,
    readings: Vec<Option<Reading>>,
    events: Vec<EventOwned>,
}

/// Takes from `stream` until it has `frames` frames, stopped, or has nothing.
fn take(stream: &mut FakeStream, frames: usize) -> Taken {
    let format = stream.info().format;
    let mut taken = Taken { marks: Vec::new(), readings: Vec::new(), events: Vec::new() };
    while taken.marks.len() < frames {
        match stream.next(Duration::ZERO).expect("not past its end") {
            None => break,
            Some(Captured::Frame { mark, bytes }) => {
                taken.marks.push(mark);
                taken.readings.push(read_picture(&format, bytes));
            }
            Some(Captured::Event(event)) => {
                let last = matches!(event, EventOwned::Stopped { .. });
                taken.events.push(event);
                if last {
                    break;
                }
            }
        }
    }
    taken
}

fn run(camera: FakeCamera, ask: Ask, frames: usize) -> Taken {
    let mut stream = FakeInput::new([camera]).open(ID, ask).expect("opens");
    stream.start().expect("starts");
    take(&mut stream, frames)
}

/// The events after the start.
fn told(taken: &Taken) -> &[EventOwned] {
    let (first, rest) = taken.events.split_first().expect("a start");
    assert_eq!(first, &EventOwned::Started { at: FakeCamera::START });
    rest
}

#[test]
fn frames_carry_their_number_time_and_arrival() {
    let taken = run(FakeCamera::webcam(), HD, 5);
    let numbers: Vec<_> = taken.marks.iter().map(|mark| mark.number.get()).collect();
    assert_eq!(numbers, [0, 1, 2, 3, 4]);
    let shown: Vec<_> = taken.readings.iter().flatten().map(|reading| reading.counter.get()).collect();
    assert_eq!(shown, [0, 1, 2, 3, 4]);
    for pair in taken.marks.windows(2) {
        let step = pair[1].time().get() - pair[0].time().get();
        assert_eq!(step, 33_333_333);
        assert_eq!(pair[0].arrival.get() - pair[0].time().get(), 5 * MS);
    }
    assert_eq!(told(&taken), []);
}

#[test]
fn a_decoder_sees_the_counter_and_the_lamp() {
    let start = FakeCamera::START.get();
    let camera = FakeCamera::webcam()
        .delayed(Nanos::new(0))
        .with_flash(Nanos::new(start), Nanos::new(start + 1_234 * 33_333_333 + 40 * MS))
        .with_step(0, FakeStep::Lose(Count::new(1_234)));
    let mut stream = FakeInput::new([camera]).open(ID, HD).expect("opens");
    stream.start().expect("starts");
    let mut seen = Vec::new();
    while seen.len() < 3 {
        let Some(Captured::Frame { bytes, .. }) = stream.next(Duration::ZERO).expect("runs") else {
            continue;
        };
        let picture = decode_picture(bytes).expect("a whole JPEG");
        assert_eq!((picture.width(), picture.height()), (1920, 1080));
        let plane = picture.planes().first().expect("gray has one");
        let luma = |x: u32, y: u32| plane.data[y as usize * plane.stride as usize + x as usize];
        seen.push(Reading::of_luma(Count::new(1920), Count::new(1080), luma));
    }
    let reading = |counter, lit| Reading { counter: Index::new(counter), lit };
    assert_eq!(seen, [reading(1_234, true), reading(1_235, true), reading(1_236, false)]);
}

#[test]
fn a_flash_shows_after_the_camera_s_delay() {
    let start = FakeCamera::START.get();
    let on = start + 500 * MS;
    for delay in [0, 63 * MS, 200 * MS] {
        for ask in [HD, RAW] {
            let camera = FakeCamera::webcam()
                .delayed(Nanos::new(delay))
                .with_flash(Nanos::new(on), Nanos::new(on + 100 * MS));
            let taken = run(camera, ask, 40);
            let mut lit = taken.marks.iter().zip(&taken.readings).filter(|(_, seen)| seen.is_some_and(|seen| seen.lit));
            let (first, _) = lit.next().expect("the flash shows");
            let late = first.time().get() - on;
            assert!((delay..delay + 34 * MS).contains(&late), "{late} ns after the flash, not {delay}");
            assert_eq!(lit.count(), 2, "100 ms are three frames");
        }
    }
}

#[test]
fn a_busy_a_denied_and_a_missing_camera_say_so() {
    let input = FakeInput::new([
        FakeCamera::webcam().used_by(4711, "a browser"),
        FakeCamera::webcam().named("fake:shut", "Shut").denied(),
        FakeCamera::webcam().named("fake:crowded", "Crowded").crowded(),
    ]);
    let holder = HolderOwned { process: 4711, name: "a browser".to_owned() };
    assert_eq!(input.open(ID, HD).err(), Some(RefusalOwned::Busy { holders: vec![holder.clone()] }));
    assert!(input.probe(ID).is_ok(), "a busy camera can be asked");
    assert_eq!(input.open("fake:shut", HD).err(), Some(RefusalOwned::Denied));
    assert_eq!(input.probe("fake:shut").err(), Some(RefusalOwned::Denied));
    assert_eq!(input.open("fake:none", HD).err(), Some(RefusalOwned::NoSuchCamera { id: "fake:none".to_owned() }));
    assert_eq!(input.open("fake:crowded", HD).expect("opens").start(), Err(RefusalOwned::NoBandwidth));
    let listed = input.cameras().expect("lists");
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].holders, [holder]);
    input.set_holder(ID, None);
    assert!(input.open(ID, HD).is_ok());
}

#[test]
fn a_camera_is_open_once_and_free_after_the_stream_is_dropped() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let stream = input.open(ID, HD).expect("opens");
    assert!(input.is_open(ID));
    assert!(matches!(input.open(ID, HD).err(), Some(RefusalOwned::Busy { .. })));
    drop(stream);
    assert!(!input.is_open(ID));
    assert!(input.open(ID, HD).is_ok());
}

#[test]
fn a_format_not_offered_is_refused_with_what_is() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let asked = Ask::new(FourCc::MJPG, 1920, 1080, 60);
    let Some(RefusalOwned::FormatRefused { asked: again, offers, .. }) = input.open(ID, asked).err() else {
        panic!("60 a second is not offered at this size");
    };
    assert_eq!(again, asked);
    assert_eq!(offers, input.probe(ID).expect("probes").offers);
}

#[test]
fn an_unplugged_camera_ends_its_stream_and_comes_back() {
    let input = FakeInput::new([FakeCamera::webcam().paced(FakePace::Stepped)]);
    let mut stream = input.open(ID, HD).expect("opens");
    stream.start().expect("starts");
    input.release(ID, 2);
    assert_eq!(take(&mut stream, 5).marks.len(), 2, "only what was let out");
    input.unplug(ID);
    let end = take(&mut stream, 1);
    assert_eq!(end.events, [EventOwned::Stopped { cause: StopCauseOwned::Unplugged }]);
    assert!(matches!(stream.next(Duration::ZERO), Err(RefusalOwned::WrongState { .. })));
    assert_eq!(input.cameras().expect("lists"), []);
    drop(stream);
    input.plug(ID);
    assert!(input.open(ID, HD).is_ok());
}

#[test]
fn a_reader_that_waits_wakes_when_the_camera_goes() {
    let input = FakeInput::new([FakeCamera::webcam().paced(FakePace::Stepped)]);
    let mut stream = input.open(ID, HD).expect("opens");
    stream.start().expect("starts");
    assert!(matches!(stream.next(Duration::ZERO), Ok(Some(Captured::Event(EventOwned::Started { .. })))));
    let unplug = std::thread::spawn({
        let input = input.clone();
        move || input.unplug(ID)
    });
    let stopped = EventOwned::Stopped { cause: StopCauseOwned::Unplugged };
    assert_eq!(stream.next(Duration::MAX), Ok(Some(Captured::Event(stopped))));
    unplug.join().expect("unplugs");
}

#[test]
fn lost_dropped_and_too_long_frames_are_counted() {
    let camera = FakeCamera::webcam()
        .with_step(1, FakeStep::Lose(Count::new(3)))
        .with_step(2, FakeStep::Drop(Count::new(2)))
        .with_step(5, FakeStep::Huge)
        .with_step(7, FakeStep::CountAgain);
    let taken = run(camera, HD, 5);
    let numbers: Vec<_> = taken.marks.iter().map(|mark| mark.number.get()).collect();
    assert_eq!(numbers, [0, 4, 7, 9, 10]);
    let [
        EventOwned::Lost { at: lost, frames: Some(three) },
        EventOwned::Dropped { at: dropped, frames: two },
        refused,
        again,
    ] = told(&taken)
    else {
        panic!("four events: {:?}", taken.events);
    };
    assert_eq!((lost.get(), three.get()), (4, 3));
    assert_eq!((dropped.get(), two.get()), (5, 2));
    assert!(matches!(refused, EventOwned::Refused { at, .. } if at.get() == 8), "{refused:?}");
    assert_eq!(again, &EventOwned::Lost { at: Index::new(10), frames: None });
}

#[test]
fn a_cut_a_damaged_and_a_badly_stamped_frame_are_kept_and_marked() {
    for ask in [HD, RAW] {
        let camera = FakeCamera::webcam()
            .with_step(1, FakeStep::Cut)
            .with_step(2, FakeStep::Damage)
            .with_step(3, FakeStep::StampAhead)
            .with_step(4, FakeStep::NoStamp);
        let taken = run(camera, ask, 6);
        let flags: Vec<_> = taken
            .marks
            .iter()
            .map(|mark| (mark.flags.cut, mark.flags.damaged, mark.flags.time_refused))
            .collect();
        let whole = (false, false, false);
        assert_eq!(
            flags,
            [
                whole,
                (true, false, false),
                (false, true, false),
                (false, false, true),
                whole,
                whole
            ]
        );
        let stamped: Vec<_> = taken.marks.iter().map(|mark| mark.driver_time.is_some()).collect();
        assert_eq!(stamped, [true, true, true, false, false, true]);
        assert_eq!(told(&taken), []);
    }
}

#[test]
fn the_dark_lowers_the_rate_only_when_the_camera_may() {
    let dim = FakeCamera::webcam().with_step(30, FakeStep::Darken).with_step(130, FakeStep::Brighten);
    let taken = run(dim.clone(), HD, 230);
    let changes: Vec<_> = told(&taken)
        .iter()
        .map(|event| match event {
            EventOwned::RateChanged { measured, dark, .. } => (measured.frames_a_second().round(), *dark),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!((changes.first(), changes.last()), (Some(&(15.0, true)), Some(&(30.0, false))), "{changes:?}");

    let input = FakeInput::new([dim]);
    input.set_control(ID, MAY_SLOW_ID, &ControlSettingOwned::Switch { on: false }).expect("sets");
    let mut stream = input.open(ID, HD).expect("opens");
    stream.start().expect("starts");
    assert_eq!(told(&take(&mut stream, 230)), []);
}

#[test]
fn a_control_set_while_it_streams_is_told() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let mut stream = input.open(ID, HD).expect("opens");
    stream.start().expect("starts");
    take(&mut stream, 1);
    let time = ControlSettingOwned::Time { time: Nanos::new(20 * MS) };
    let refused = input.set_control(ID, EXPOSURE_ID, &time);
    assert!(
        matches!(refused, Err(RefusalOwned::ControlRefused { id: EXPOSURE_ID, .. })),
        "the camera picks it: {refused:?}"
    );
    let probe = input.probe(ID).expect("probes");
    let auto = probe.controls.first().expect("auto exposure comes first").value.id;
    input.set_control(ID, auto, &ControlSettingOwned::Switch { on: false }).expect("sets");
    let value = input.set_control(ID, EXPOSURE_ID, &time).expect("sets it now");
    assert_eq!(value.setting, time);
    let events = take(&mut stream, 1).events;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1], EventOwned::ControlChanged { value });
}

#[test]
fn a_stream_ends_for_every_cause() {
    let ends = |step| {
        let taken = run(FakeCamera::webcam().with_step(2, step), HD, 10);
        assert_eq!(taken.marks.len(), 2);
        told(&taken).last().cloned()
    };
    let stopped = |cause| Some(EventOwned::Stopped { cause });
    assert_eq!(ends(FakeStep::Unplug), stopped(StopCauseOwned::Unplugged));
    assert_eq!(ends(FakeStep::Reshape), stopped(StopCauseOwned::FormatChanged));
    assert_eq!(ends(FakeStep::Fail(5)), stopped(StopCauseOwned::Failed { call: "a fake call".to_owned(), code: 5 }));

    let mut stream = FakeInput::new([FakeCamera::webcam()]).open(ID, HD).expect("opens");
    stream.start().expect("starts");
    assert!(matches!(stream.start(), Err(RefusalOwned::WrongState { .. })));
    stream.stop().expect("stops");
    assert_eq!(told(&take(&mut stream, 1)), [EventOwned::Stopped { cause: StopCauseOwned::Caller }]);
}

#[test]
fn a_stall_is_told_with_its_length() {
    let taken = run(FakeCamera::webcam().with_step(3, FakeStep::Stall(Nanos::new(2_000 * MS))), HD, 5);
    assert_eq!(told(&taken).first(), Some(&EventOwned::Stalled { waited: Nanos::new(2_000 * MS) }));
}

#[test]
fn a_raw_format_has_a_stride_and_a_coded_one_none() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let stride = |ask| -> Format { input.open(ID, ask).expect("opens").info().format };
    assert_eq!(stride(RAW).stride.map(exact_units::Bytes::get), Some(1280));
    assert_eq!(stride(HD).stride, None);
}
