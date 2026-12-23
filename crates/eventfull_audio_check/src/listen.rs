//! Listening checked on a device: levels with nothing recorded, a recording that joins the stream without a reopen, the
//! listener that hears on after it, and how listening ends.

use std::future::poll_fn;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_audio_in::{
    Activity, AudioInput, AudioInputServer, CaptureStream, Captured, EventOwned, Format, LISTEN_LINGER, Listener, LiveOwned, Period,
    RefusalOwned, StopCauseOwned, StreamInfoOwned, UserOwned,
};
use exact_units::Count;
use exact_units::units::Sample;
use futures_lite::future::block_on;
use shrink_wrap::SerializeShrinkWrapOwned;
use wire_weaver::CallContext;
use wire_weaver::by_path::{ByPath, PathOp};

/// Longest wait for a block of the recording before the stream is asked again.
const WAIT: Duration = Duration::from_millis(100);

/// The format's place in `AudioInputApi`.
const FORMAT: u32 = 4;

/// What a check of listening asks.
#[derive(Debug, Clone, Copy)]
pub struct Listen<'a> {
    /// The endpoint.
    pub id: &'a str,
    /// The format of the listeners' stream and the recording.
    pub format: Format,
    /// The period of the listeners' stream.
    pub period: Period,
    /// Frames of each part: listening, recording, listening again.
    pub frames: Count<Sample, u64>,
    /// Takes the device from another program that uses it.
    pub take_over: bool,
    /// How it ends.
    pub end: ListenEnd,
}

/// How a check of listening ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenEnd {
    /// The listener leaves and the stream closes after the linger.
    Leave,
    /// The person unplugs the device; the check waits until they do.
    Unplug,
}

/// What a check of listening saw or did, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Listened {
    /// The other programs with the device before it opened.
    Users(Vec<UserOwned>),
    /// The stream opened.
    Opened(StreamInfoOwned),
    /// A part starts.
    Part(Part),
    /// The listener's readings, about once a second.
    Live(Box<LiveOwned>),
    /// Something checked.
    Checked(Checked),
}

/// A part of the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Levels with nothing recorded.
    Listening,
    /// A recording joins.
    Recording,
    /// The recording stopped; the listener hears on.
    ListeningOn,
    /// The person is to unplug the device now.
    Unplug,
    /// The listener left.
    Leaving,
}

/// Something checked, with what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// What must hold.
    pub what: &'static str,
    /// What was found.
    pub found: String,
    /// Whether it holds.
    pub passed: bool,
}

struct Run<F> {
    seen: F,
    /// Whether every check so far passed.
    passed: bool,
}

impl<F: FnMut(&Listened)> Run<F> {
    fn check(&mut self, what: &'static str, passed: bool, found: String) {
        self.passed &= passed;
        (self.seen)(&Listened::Checked(Checked { what, found, passed }));
    }

    /// Reads the listener until `enough` or its end, told about once a second of the stream; the last readings, and
    /// whether the stream ended.
    fn hear(&mut self, listener: &mut Listener, enough: impl Fn(&LiveOwned) -> bool) -> (Option<LiveOwned>, bool) {
        let second = u64::from(listener.info().format.rate.get());
        let mut last: Option<LiveOwned> = None;
        let mut told = None;
        while let Some(live) = block_on(poll_fn(|cx| listener.poll_live(cx))) {
            let at = live.counters.frames.get() / second.max(1);
            if live.levels.is_some() && told != Some(at) {
                told = Some(at);
                (self.seen)(&Listened::Live(Box::new(live.clone())));
            }
            let done = enough(&live);
            last = Some(live);
            if done {
                return (last, false);
            }
        }
        (last, true)
    }
}

fn position(live: Option<&LiveOwned>) -> u64 {
    live.and_then(|live| live.counters.position).map_or(0, |position| position.get())
}

/// Checks listening on endpoint `asked.id`, telling `seen` each step; true when every check passed.
///
/// # Errors
///
/// The refusal of the listeners' stream or of the recording.
pub fn listen<I>(input: &Arc<I>, asked: &Listen<'_>, seen: impl FnMut(&Listened)) -> Result<bool, RefusalOwned>
where
    I: AudioInput<Stream: Send> + Send + Sync + 'static,
{
    let server = AudioInputServer::new(Arc::clone(input), asked.id);
    let mut run = Run { seen, passed: true };
    let frames = asked.frames.get();

    (run.seen)(&Listened::Users(server.in_use()?));
    let mut listener = server.listen(asked.format, asked.period, asked.take_over)?;
    (run.seen)(&Listened::Opened(listener.info().clone()));
    (run.seen)(&Listened::Part(Part::Listening));
    let (heard, ended) = run.hear(&mut listener, |live| live.counters.frames.get() >= frames);
    let levels = heard.as_ref().is_some_and(|live| live.levels.is_some());
    let activity = server.activity();
    run.check(
        "levels come with nothing recorded",
        levels && !ended && activity == Activity::Listening,
        format!("{activity:?}, position {}", position(heard.as_ref())),
    );

    (run.seen)(&Listened::Part(Part::Recording));
    let before = position(heard.as_ref());
    let recorded = record(&server, asked)?;
    let first = recorded.first.unwrap_or(0);
    run.check(
        "the recording joins the running stream, the device not reopened",
        recorded.joined && first > before,
        format!("its first block is at position {first}, the stream was past {before}"),
    );
    run.check(
        "the recording has no gap",
        recorded.frames >= frames && recorded.lost == 0,
        format!("{} frames, {} gaps, overruns or lost events", recorded.frames, recorded.lost),
    );

    (run.seen)(&Listened::Part(Part::ListeningOn));
    let activity = server.activity();
    let (heard, ended) = run.hear(&mut listener, |live| live.counters.frames.get() >= frames);
    let now = position(heard.as_ref());
    run.check(
        "the listener hears on after the recording stopped",
        !ended && activity == Activity::Listening && now > recorded.end,
        format!("{activity:?}, position {now} after the recording's last {}", recorded.end),
    );

    match asked.end {
        ListenEnd::Unplug => {
            (run.seen)(&Listened::Part(Part::Unplug));
            let (heard, _ended) = run.hear(&mut listener, |_| false);
            let cause = heard.and_then(|live| live.counters.stopped);
            let gone = matches!(cause, Some(StopCauseOwned::DeviceGone));
            run.check("the unplugged device ends listening", gone, format!("stopped: {cause:?}"));
            let activity = server.activity();
            run.check("the stream is closed", activity == Activity::Closed, format!("{activity:?}"));
        }
        ListenEnd::Leave => {
            (run.seen)(&Listened::Part(Part::Leaving));
            let left = Instant::now();
            drop(listener);
            let mut told = None;
            while block_on(poll_fn(|cx| server.metering().poll_activity(&mut told, cx))) != Activity::Closed {}
            let after = left.elapsed();
            run.check(
                "the stream closes after the last listener",
                after >= LISTEN_LINGER,
                format!("{:.1} s later, no sooner than {} s", after.as_secs_f64(), LISTEN_LINGER.as_secs()),
            );
        }
    }
    Ok(run.passed)
}

/// What the recording got.
#[derive(Default)]
struct Recorded {
    /// Whether it was told where in a running stream it starts.
    joined: bool,
    /// The position of its first block.
    first: Option<u64>,
    /// The position after its last block.
    end: u64,
    frames: u64,
    /// Gaps, overruns and lost events.
    lost: u64,
}

fn record<I>(server: &AudioInputServer<I>, asked: &Listen<'_>) -> Result<Recorded, RefusalOwned>
where
    I: AudioInput<Stream: Send> + Send + Sync + 'static,
{
    choose(server, asked.format)?;
    let mut stream = server.open()?;
    stream.start()?;
    let mut got = Recorded::default();
    let mut stopping = false;
    loop {
        match stream.next(WAIT)? {
            None => {}
            Some(Captured::Block(block)) => {
                got.first.get_or_insert(block.position.get());
                got.end = block.position.get() + u64::from(block.frames.get());
                got.frames += u64::from(block.frames.get());
            }
            Some(Captured::Event(event)) => match event {
                EventOwned::StartOffset { .. } => got.joined = true,
                EventOwned::Discontinuity { .. } | EventOwned::Overrun { .. } | EventOwned::EventsLost { .. } => got.lost += 1,
                EventOwned::Stopped { .. } => return Ok(got),
                _ => {}
            },
        }
        if !stopping && got.frames >= asked.frames.get() {
            stopping = true;
            stream.stop()?;
        }
    }
}

/// Sets the recording's format as a client does.
fn choose<I>(server: &AudioInputServer<I>, format: Format) -> Result<(), RefusalOwned>
where
    I: AudioInput<Stream: Send> + Send + Sync + 'static,
{
    let failed = |text: String| RefusalOwned::Backend { call: "setting the format".to_owned(), code: 0, text };
    let bytes = Some(format).to_ww_bytes_owned().map_err(|e| failed(format!("{e:?}")))?;
    block_on(server.request(&CallContext::local(), &[FORMAT], PathOp::Write(bytes))).map_err(|e| failed(format!("{e:?}")))?;
    Ok(())
}
