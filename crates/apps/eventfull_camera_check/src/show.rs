//! Cameras, formats, controls and reports as lines of text.

use std::fmt::Write as _;

use eventfull_camera_in::{
    Access, ControlOwned, ControlRangeOwned, EventOwned, IntervalRange, ListedOwned, OfferOwned, ProbeOwned, Side, StampClock, StampPoint,
    StopCauseOwned,
};
use exact_units::Nanos;

use crate::fit::{Fit, FloatNanos};
use crate::measure::Report;

/// What a piece of text says, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// As it should be.
    Good,
    /// To look at.
    Warn,
    /// Wrong.
    Bad,
    /// An id.
    Id,
    /// Beside the point.
    Dim,
}

/// Colours a text, or leaves it.
pub type Paint<'a> = &'a dyn Fn(Tone, &str) -> String;

/// The cameras, each with its id, driver, and who has it.
pub fn cameras(cameras: &[ListedOwned], paint: Paint<'_>) -> String {
    let mut out = String::new();
    if cameras.is_empty() {
        out.push_str("no camera\n");
    }
    for ListedOwned { camera, access, holders } in cameras {
        _ = writeln!(out, "{}", camera.name);
        _ = writeln!(out, "  id         {}", paint(Tone::Id, &camera.id));
        let driver = camera.driver.as_ref().map_or("not known", |driver| driver.name.as_str());
        _ = writeln!(out, "  driver     {driver}, at {}", camera.bus);
        let access = match access {
            Access::Allowed => paint(Tone::Good, "allowed"),
            Access::Denied => paint(Tone::Bad, "denied: the device file's permissions, or a privacy setting"),
            Access::Asks => "the system asks when it is opened".to_owned(),
            _ => paint(Tone::Warn, "not known"),
        };
        _ = writeln!(out, "  access     {access}");
        for holder in holders {
            _ = writeln!(out, "  open in    {}", paint(Tone::Warn, &holder.to_string()));
        }
    }
    out
}

/// `1920`, `160 to 640 by 16`.
fn side(side: &Side) -> String {
    let (min, max) = (side.min.get(), side.max.get());
    if min == max {
        min.to_string()
    } else {
        format!("{min} to {max} by {}", side.step.get())
    }
}

fn intervals(intervals: &[IntervalRange]) -> String {
    let shown = |range: &IntervalRange| {
        if range.min.same(range.max) {
            range.min.to_string()
        } else {
            format!("{} to {}", range.max, range.min)
        }
    };
    let shown: Vec<_> = intervals.iter().map(shown).collect();
    if shown.is_empty() {
        "a rate the driver does not tell".to_owned()
    } else {
        shown.join(", ")
    }
}

fn offer(offer: &OfferOwned) -> String {
    format!("{} {} x {}: {}", offer.pixels, side(&offer.width), side(&offer.height), intervals(&offer.intervals))
}

fn control(control: &ControlOwned, paint: Paint<'_>) -> String {
    let takes = match &control.range {
        ControlRangeOwned::Int { min, max, step } => format!("{min} to {max} by {step}"),
        ControlRangeOwned::Switch => "on or off".to_owned(),
        ControlRangeOwned::Choice { items } => {
            items.iter().map(|item| format!("{} ({})", item.name, item.index)).collect::<Vec<_>>().join(", ")
        }
        ControlRangeOwned::Time { min, max, .. } => format!("{} to {}", whole_millis(*min), whole_millis(*max)),
        ControlRangeOwned::Unknown(_) => "settings of a newer version".to_owned(),
    };
    let lock = control.locked.map(|lock| format!("; {}", paint(Tone::Dim, &lock.to_string()))).unwrap_or_default();
    let value = &control.value;
    format!(
        "{} {} = {}; {takes}{lock}",
        paint(Tone::Id, &format!("{:#010x}", value.id)),
        value.name,
        value.setting
    )
}

/// What a camera offers.
pub fn probe(probe: &ProbeOwned, paint: Paint<'_>) -> String {
    let mut out = String::new();
    let camera = &probe.camera;
    _ = writeln!(out, "{} ({})", camera.name, paint(Tone::Id, &camera.id));
    if let Some(driver) = &camera.driver {
        _ = writeln!(out, "driver     {} {}, at {}", driver.name, driver.version, camera.bus);
    }
    for one in &probe.offers {
        _ = writeln!(out, "format     {}", offer(one));
    }
    for one in &probe.controls {
        _ = writeln!(out, "control    {}", control(one, paint));
    }
    for note in &probe.left_out {
        _ = writeln!(out, "left out   {}", paint(Tone::Warn, note));
    }
    out
}

/// `time` in milliseconds, to the microsecond.
fn millis(time: FloatNanos) -> String {
    format!("{} ms", (time.get() / 1e3).round() / 1e3)
}

/// The same of whole nanoseconds.
fn whole_millis(time: Nanos<u64>) -> String {
    format!("{} ms", (time.get() as f64 / 1e3).round() / 1e3)
}

fn fit(fit: Option<&Fit>) -> String {
    match fit {
        None => "none".to_owned(),
        Some(fit) => format!("{:.4} a second, jitter {} rms, {} at most", fit.rate(), millis(fit.jitter), millis(fit.farthest)),
    }
}

/// A line for one of a stream's events.
fn event(event: &EventOwned) -> String {
    match event {
        EventOwned::RateChanged { asked, measured, dark } => {
            let why = if *dark { ": it is dark, and the camera may slow down" } else { "" };
            format!("the rate is {measured}, asked {asked}{why}")
        }
        EventOwned::Stalled { waited } => format!("no frame for {}", whole_millis(*waited)),
        EventOwned::ControlChanged { value } => format!("{} is now {}", value.name, value.setting),
        EventOwned::EventsLost { count } => format!("{} events found no room", count.get()),
        other => format!("{other:?}"),
    }
}

/// What a stream did.
pub fn report(report: &Report, paint: Paint<'_>) -> String {
    let mut out = String::new();
    let info = &report.info;
    let clock = match (info.clock, info.point) {
        (StampClock::Monotonic, StampPoint::FrameStart) => "the PC's monotonic clock, at a frame's first bytes",
        (StampClock::Monotonic, StampPoint::FrameEnd) => "the PC's monotonic clock, at a frame's last bytes",
        (StampClock::Monotonic, _) => "the PC's monotonic clock, at a moment the driver does not tell",
        _ => "none the driver tells: arrivals alone",
    };
    let seconds = report.time.as_secs_f64();
    _ = writeln!(out, "format     {}, {} buffers", info.format, info.buffers.get());
    _ = writeln!(out, "times      {clock}");
    _ = writeln!(out, "frames     {} in {seconds:.3} s", report.frames.get());
    if seconds > 0.0 {
        let hour = report.bytes.get() as f64 / seconds * 3600.0 / 1e9;
        _ = writeln!(out, "size       {} bytes, {hour:.1} GB an hour", report.bytes.get());
    }
    _ = writeln!(out, "rate       {}", fit(report.driver.as_ref()));
    _ = writeln!(out, "arrivals   {}", fit(report.arrival.as_ref()));
    if let Some([least, median, most]) = report.transfer {
        let [least, median, most] = [least, median, most].map(whole_millis);
        _ = writeln!(out, "transfer   {median} from the driver's time to the arrival, {least} to {most}");
    }
    let mut counted = |name: &str, count: u64| {
        let tone = if count == 0 { Tone::Dim } else { Tone::Bad };
        _ = writeln!(out, "{name:<10} {}", paint(tone, &count.to_string()));
    };
    counted("lost", report.lost.get());
    counted("gaps", report.unknown_gaps.get());
    counted("dropped", report.dropped.get());
    counted("refused", report.refused.get());
    counted("damaged", report.damaged.get());
    counted("cut", report.cut.get());
    counted("bad times", report.times_refused.get());
    for told in &report.told {
        _ = writeln!(out, "told       {}", paint(Tone::Warn, &event(told)));
    }
    let end = match &report.end {
        Some(StopCauseOwned::Caller) => "at its length".to_owned(),
        Some(StopCauseOwned::Unplugged) => "the camera went away".to_owned(),
        Some(StopCauseOwned::FormatChanged) => "the camera changed its picture's size".to_owned(),
        Some(StopCauseOwned::Failed { call, code }) => format!("{call} failed ({code})"),
        Some(StopCauseOwned::Unknown(_)) => "for a reason of a newer version".to_owned(),
        None => "no frame came for too long".to_owned(),
    };
    _ = writeln!(out, "ended      {end}");
    let result = if report.clean() {
        paint(Tone::Good, "clean")
    } else {
        paint(Tone::Bad, "not clean")
    };
    _ = writeln!(out, "result     {result}");
    out
}
