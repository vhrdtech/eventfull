//! Endpoints, probes, state, recordings and files as text, coloured through the caller's painter.

use std::collections::BTreeMap;
use std::fmt;

use eventfull_audio_in::{
    ClockOwned, Consent, EndpointOwned, Format, Level, LiveOwned, Mode, Presence, ProbeCause, ProbeOwned, SILENCE_DBFS, SameDeviceOwned,
    SampleKind, SessionOwned, SessionState, SourceOwned, StateOwned, StopCauseOwned, VolumeOwned,
};

use eventfull_core::RunId;
use eventfull_time::ClockMap;
use exact_units::Nanos;

use crate::follow::Followed;
use crate::listen::{Listened, Part};
use crate::live::Watched;
use crate::record::Report;
use crate::stats::Stats;
use eventfull_audio_record::{ClockEstimate, TRUSTED_PPM};

/// Appends one line.
fn put(out: &mut String, line: fmt::Arguments<'_>) {
    out.push_str(&line.to_string());
    out.push('\n');
}

/// What a piece of text says, for the caller to colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// As it should be.
    Good,
    /// Worth a look.
    Warn,
    /// Wrong.
    Bad,
    /// An id.
    Id,
    /// Less important.
    Dim,
}

/// Colours a piece of text by its tone; `plain` leaves it as it is.
pub type Paint<'a> = &'a dyn Fn(Tone, &str) -> String;

/// A painter that leaves text as it is.
pub fn plain(_: Tone, text: &str) -> String {
    text.to_owned()
}

fn presence(p: Presence) -> &'static str {
    match p {
        Presence::Active => "active",
        Presence::Disabled => "disabled",
        Presence::NotPresent => "not present",
        Presence::Unplugged => "unplugged",
        Presence::Unknown(_) => "unknown",
    }
}

fn device_line(e: &EndpointOwned) -> String {
    let mut parts = vec![e.device.clone()];
    if let Some(usb) = &e.usb {
        parts.push(usb.to_string());
    }
    if let Some(d) = &e.driver {
        let name = if d.description.is_empty() {
            "driver"
        } else {
            d.description.as_str()
        };
        parts.push(format!("{name} (service {}, {} {})", d.service, d.provider, d.version));
    }
    parts.join("  ")
}

/// Why `e` is not the system's own sound card, when it is not.
fn remote_line(out: &mut String, e: &EndpointOwned, paint: Paint<'_>) {
    if let Some(remote) = &e.remote {
        put(out, format_args!("    {}", paint(Tone::Warn, &remote.to_string())));
    }
}

/// How the system shares `e`, when it does.
fn modes_line(out: &mut String, e: &EndpointOwned, paint: Paint<'_>) {
    let Some(shared) = e.shared() else { return };
    put(out, format_args!("    shared by {}: {}", shared.engine, shared.format));
    if shared.switches_profile {
        put(out, format_args!("    {}", paint(Tone::Warn, "opening it switches the headset's profile")));
    }
}

/// Every endpoint, one per line with its device underneath: the default marked `*`.
pub fn endpoints(list: &[EndpointOwned], paint: Paint<'_>) -> String {
    let mut out = String::new();
    if list.is_empty() {
        out.push_str("no capture endpoints\n");
    }
    for e in list {
        let tone = if e.presence == Presence::Active { Tone::Good } else { Tone::Dim };
        let mark = if e.default { "*" } else { " " };
        put(
            &mut out,
            format_args!("{mark} {}  {}  {}", e.name, paint(tone, presence(e.presence)), paint(Tone::Id, &e.id)),
        );
        put(&mut out, format_args!("    {}", device_line(e)));
        remote_line(&mut out, e, paint);
        modes_line(&mut out, e, paint);
    }
    out
}

fn khz(rate: u32) -> String {
    let khz = format!("{:.1}", f64::from(rate) / 1000.0);
    khz.strip_suffix(".0").map_or_else(|| khz.clone(), str::to_owned)
}

/// The formats grouped by shape, each with its rates: `2 ch int 24/32 mask 0x3: 44.1 48 88.2 96 176.4 192 kHz`.
pub fn format_groups(formats: &[Format]) -> Vec<String> {
    let mut groups: BTreeMap<(u16, bool, u8, u8, u32), Vec<u32>> = BTreeMap::new();
    for f in formats {
        let key = (f.channels.get(), f.kind == SampleKind::Float, f.valid.get(), f.container.get(), f.mask.bits);
        groups.entry(key).or_default().push(f.rate.get());
    }
    groups
        .into_iter()
        .map(|((channels, float, valid, container, mask), mut rates)| {
            rates.sort_unstable();
            let rates: Vec<String> = rates.into_iter().map(khz).collect();
            let kind = if float { "float" } else { "int" };
            format!("{channels} ch {kind} {valid}/{container} mask {mask:#x}: {} kHz", rates.join(" "))
        })
        .collect()
}

fn ms(nanos: Nanos<u64>) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a duration printed to microseconds")]
    let ms = nanos.get() as f64 / 1e6;
    format!("{ms:.3} ms")
}

/// A probe: the endpoint, every format the device takes grouped by shape, and what the endpoint offers besides.
pub fn probe(p: &ProbeOwned, paint: Paint<'_>) -> String {
    let mut out = String::new();
    endpoint(&mut out, &p.endpoint, paint);
    put(&mut out, format_args!("backend    {}", p.backend));
    let tone = if p.formats.is_empty() { Tone::Bad } else { Tone::Good };
    let summary = format!("{} accepted of {} asked", p.formats.len(), p.asked.get());
    put(&mut out, format_args!("formats    {}", paint(tone, &summary)));
    for group in format_groups(&p.formats) {
        put(&mut out, format_args!("  {group}"));
    }
    for d in &p.declared {
        let kind = match d.kind {
            Some(SampleKind::Float) => "float",
            Some(SampleKind::Int) => "int",
            Some(SampleKind::Unknown(_)) | None => "any kind",
        };
        let (min, max) = (d.bits_min.get(), d.bits_max.get());
        let (lo, hi) = (d.rate_min.get(), d.rate_max.get());
        put(
            &mut out,
            format_args!("declared   up to {} ch, {min} to {max} bits, {lo} to {hi} Hz, {kind}", d.channels_max.get()),
        );
    }
    let format = |f: Option<Format>| f.map_or_else(|| "unreadable".to_owned(), |f| f.to_string());
    put(
        &mut out,
        format_args!("device fmt {} (the system's setting for shared use)", format(p.device_format)),
    );
    put(&mut out, format_args!("mix format {} (the shared engine's)", format(p.mix_format)));
    put(
        &mut out,
        format_args!("periods    default {}, shortest {}", ms(p.periods.default), ms(p.periods.min)),
    );
    put(
        &mut out,
        format_args!(
            "channels   {}",
            if p.channel_names.is_empty() {
                "unnamed".to_owned()
            } else {
                p.channel_names.join(", ")
            }
        ),
    );
    let volume = p.controls.volume.as_ref().map_or_else(
        || "none".to_owned(),
        |v| {
            let stage = if v.hardware { "in hardware" } else { "in software" };
            format!("{} to {} dB, step {} dB, {} ch, {stage}", v.min.get(), v.max.get(), v.step.get(), v.channels.get())
        },
    );
    put(&mut out, format_args!("volume     {volume}"));
    put(&mut out, format_args!("mute       {}", if p.controls.mute { "offered" } else { "none" }));
    let off = match p.effects.off {
        Some(true) => "turned off",
        Some(false) => "on",
        None => "not stated",
    };
    put(&mut out, format_args!("effects    {off}, {} properties", p.effects.properties.len()));
    for e in &p.effects.properties {
        put(&mut out, format_args!("  {}: {}", e.property, e.value));
    }
    same_device(&mut out, &p.same_device, paint);
    let clock = match &p.clock {
        ClockOwned::Unreadable { why } => format!("unreadable: {why}"),
        ClockOwned::Source { name, locked } => {
            let lock = match locked {
                Some(true) => "locked",
                Some(false) => "not locked",
                None => "lock not stated",
            };
            format!("{name}, {lock}")
        }
        ClockOwned::Unknown(_) => "a clock of a newer wire revision".to_owned(),
    };
    put(&mut out, format_args!("clock      {clock}"));
    for q in &p.quirks {
        put(&mut out, format_args!("quirk      {}", paint(Tone::Warn, &q.what)));
    }
    for line in &p.left_out {
        put(&mut out, format_args!("left out   {}", paint(Tone::Dim, line)));
    }
    out
}

/// The other endpoints of the same device, each with who holds it.
fn same_device(out: &mut String, others: &[SameDeviceOwned], paint: Paint<'_>) {
    for other in others {
        let tone = if other.held() { Tone::Warn } else { Tone::Dim };
        put(
            out,
            format_args!("same device  {}  {}", paint(tone, &other.to_string()), paint(Tone::Id, &other.id)),
        );
    }
    if others.iter().any(SameDeviceOwned::streaming) {
        put(
            out,
            format_args!("  {}", paint(Tone::Warn, "while it is in use, the device may take only that rate")),
        );
    }
}

/// The gain stage's volume and mute.
fn gains(out: &mut String, volume: Option<&VolumeOwned>, mute: Option<bool>, paint: Paint<'_>) {
    let volume = volume.map_or_else(
        || "none".to_owned(),
        |v| {
            let channels: Vec<String> = v.channels.iter().map(|c| format!("{} dB", c.get())).collect();
            format!("{} dB (slider {:.2}); channels {}", v.master.get(), v.scalar.get(), channels.join(", "))
        },
    );
    put(out, format_args!("volume     {volume}"));
    let mute = match mute {
        Some(true) => paint(Tone::Warn, "muted"),
        Some(false) => "not muted".to_owned(),
        None => "none".to_owned(),
    };
    put(out, format_args!("mute       {mute}"));
}

/// An endpoint and its device.
fn endpoint(out: &mut String, e: &EndpointOwned, paint: Paint<'_>) {
    put(out, format_args!("endpoint   {}  {}", e.name, paint(Tone::Id, &e.id)));
    put(out, format_args!("device     {}", device_line(e)));
    remote_line(out, e, paint);
    modes_line(out, e, paint);
}

/// A run's id in hex.
pub fn run_id(run: RunId, paint: Paint<'_>) -> String {
    paint(Tone::Id, &format!("{:032x}-{:016x}", u128::from_be_bytes(run.record), run.nonce))
}

/// Where a recorded run came from: what its source holds that the report does not.
pub fn source(s: &SourceOwned, paint: Paint<'_>) -> String {
    let mut out = String::new();
    endpoint(&mut out, &s.endpoint, paint);
    put(&mut out, format_args!("backend    {}", s.stream.backend));
    let mode = match s.stream.mode {
        Mode::Shared => paint(Tone::Warn, "shared: the system may have resampled the samples, so they are not exact"),
        mode => mode.to_string(),
    };
    put(&mut out, format_args!("mode       {mode}"));
    gains(&mut out, s.volume.as_ref(), s.mute, paint);
    put(&mut out, format_args!("note       {}", if s.note.is_empty() { "none" } else { &s.note }));
    out
}

/// The programs of a list, one per line.
fn sessions(out: &mut String, title: &str, sessions: &[SessionOwned], paint: Paint<'_>) {
    put(out, format_args!("{title}   {}", sessions.len()));
    for session in sessions {
        let state = match session.state {
            SessionState::Active => paint(Tone::Warn, "streaming"),
            SessionState::Inactive => "open".to_owned(),
            SessionState::Expired | SessionState::Unknown(_) => "ended".to_owned(),
        };
        let name = if session.name.is_empty() { "(no name)" } else { &session.name };
        put(out, format_args!("  process {}  {name}  {state}", session.process));
    }
}

/// An endpoint's state.
pub fn state(s: &StateOwned, paint: Paint<'_>) -> String {
    let mut out = String::new();
    put(&mut out, format_args!("presence   {}", presence(s.presence)));
    gains(&mut out, s.volume.as_ref(), s.mute, paint);
    let consent = match s.consent {
        Consent::Allowed => paint(Tone::Good, "allowed"),
        Consent::Denied => paint(Tone::Bad, "denied"),
        Consent::Unreadable | Consent::Unknown(_) => "unreadable".to_owned(),
    };
    put(&mut out, format_args!("consent    {consent}"));
    let reserved = s
        .reserved
        .as_ref()
        .map_or_else(|| "nobody".to_owned(), |holder| paint(Tone::Warn, &holder.to_string()));
    put(&mut out, format_args!("reserved   {reserved}"));
    sessions(&mut out, "sessions", &s.sessions, paint);
    if !s.clients.is_empty() {
        sessions(&mut out, "clients ", &s.clients, paint);
    }
    if let Some(engine) = &s.engine {
        let mute = if engine.mute {
            paint(Tone::Warn, "muted")
        } else {
            "not muted".to_owned()
        };
        put(&mut out, format_args!("engine     {} dB, {mute}", engine.gain.get()));
    }
    same_device(&mut out, &s.same_device, paint);
    out
}

fn dbfs(peak: f64) -> String {
    if peak > 0.0 {
        format!("{:.1} dBFS", 20.0 * peak.log10())
    } else {
        "silence".to_owned()
    }
}

/// What samples hold: hash, peaks, padding.
pub fn samples(stats: &Stats, paint: Paint<'_>) -> String {
    let peaks: Vec<String> = stats.peaks().iter().map(|&p| dbfs(p)).collect();
    let padding = stats.padding_nonzero();
    let padding = paint(if padding == 0 { Tone::Good } else { Tone::Bad }, &padding.to_string());
    format!(
        "hash {:#018x}, {} bytes; peaks {}; padding bits not zero in {padding} samples",
        stats.hash(),
        stats.bytes(),
        peaks.join(", ")
    )
}

fn count(n: u64, paint: Paint<'_>) -> String {
    paint(if n == 0 { Tone::Good } else { Tone::Bad }, &n.to_string())
}

/// Where the positions start and the times that show it.
fn start(out: &mut String, r: &Report) {
    let offset = match (r.start_offset, r.first_position) {
        (Some(offset), _) => format!("offset {} frames: positions and host times are each block's end, nothing is missing", offset.get()),
        (None, Some(0)) => "at position 0".to_owned(),
        (None, Some(at)) => format!("at position {at}, the frames before it lost"),
        (None, None) => "no block came".to_owned(),
    };
    put(out, format_args!("start      {offset}"));
    let first = r.first_read.map_or_else(|| "unknown".to_owned(), ms);
    if let Some((least, most)) = r.read_after {
        put(
            out,
            format_args!(
                "  first block read {first} after the start; blocks read {} to {} after their host time",
                ms(least),
                ms(most)
            ),
        );
    }
}

/// The device's rate by the host's clock, and how far to trust it.
#[expect(clippy::cast_precision_loss, reason = "a duration printed to seconds")]
fn clock(out: &mut String, clock: &ClockEstimate, paint: Paint<'_>) {
    let tone = if clock.trusted() { Tone::Good } else { Tone::Warn };
    let ppm = paint(tone, &format!("{:+.1} ppm, within {:.1}", clock.ppm, clock.ppm_error));
    put(out, format_args!("clock      {:.3} Hz by the host clock ({ppm})", clock.rate));
    put(
        out,
        format_args!(
            "  fitted to every block, residual {} rms; within {TRUSTED_PPM:.0} ppm takes a run of {:.0} s",
            ms(clock.residual),
            (clock.trusted_after.get() as f64 / 1e9).ceil()
        ),
    );
}

/// A recording's map from the device's clock to the host's, a line a segment, or why it has none.
#[expect(clippy::cast_precision_loss, reason = "a slope and a tick printed to a few digits")]
pub fn host_map(map: Result<&ClockMap, String>, paint: Paint<'_>) -> String {
    let mut out = String::new();
    let map = match map {
        Ok(map) => map,
        Err(why) => {
            put(&mut out, format_args!("host map   {}", paint(Tone::Warn, &format!("none: {why}"))));
            return out;
        }
    };
    let segments = map.segments();
    put(&mut out, format_args!("host map   {} segment(s) to the host clock", segments.len()));
    for s in segments {
        let (num, den) = s.slope().parts();
        let ppm = (den as f64 / num as f64 - 1.0) * 1e6;
        let within = if s.error() < 1_000 {
            format!("{} ns", s.error())
        } else {
            ms(Nanos::new(s.error()))
        };
        put(
            &mut out,
            format_args!(
                "  from {:.3} s: {ppm:+.1} ppm, starts at host {:.6} s, every block within {within}",
                s.a0().0 as f64 / 1e9,
                s.b0().0 as f64 / 1e9,
            ),
        );
    }
    out
}

/// A recording's report.
pub fn report(r: &Report, paint: Paint<'_>) -> String {
    let mut out = String::new();
    let i = &r.info;
    let realtime = if i.realtime {
        paint(Tone::Good, "MMCSS Pro Audio")
    } else {
        paint(Tone::Warn, "normal priority")
    };
    put(
        &mut out,
        format_args!("stream     {}, period {}, buffer {} frames, {realtime}", i.format, ms(i.period), i.buffer.get()),
    );
    let first = r.first_position.map_or_else(|| "none".to_owned(), |p| p.to_string());
    let frames = paint(if r.frames == r.asked { Tone::Good } else { Tone::Bad }, &r.frames.get().to_string());
    put(
        &mut out,
        format_args!(
            "frames     {frames} of {} in {} blocks; first device position {first}",
            r.asked.get(),
            r.blocks.get()
        ),
    );
    start(&mut out, r);
    put(
        &mut out,
        format_args!(
            "gaps       {} ({} frames lost); {} blocks flagged",
            count(r.discontinuities.get(), paint),
            r.lost.get(),
            r.flagged.get()
        ),
    );
    put(
        &mut out,
        format_args!("overruns   {} ({} frames)", count(r.overruns.get(), paint), r.overrun_frames.get()),
    );
    put(
        &mut out,
        format_args!("stalls     {}; longest time between blocks {}", r.stalls.get(), ms(r.longest_gap)),
    );
    put(
        &mut out,
        format_args!("flags      {} silent, {} timestamp errors", r.silent.get(), r.timestamp_errors.get()),
    );
    put(
        &mut out,
        format_args!("padding    {} samples stored without bits set below their valid ones", count(r.padded.get(), paint)),
    );
    put(
        &mut out,
        format_args!(
            "events     {} volume or mute changes, {} lost",
            r.state_changes.get(),
            count(r.events_lost.get(), paint)
        ),
    );
    if let Some(estimate) = r.clock() {
        clock(&mut out, &estimate, paint);
    }
    put(&mut out, format_args!("samples    {}", samples(&r.stats, paint)));
    let stop = match &r.stop {
        None => paint(Tone::Warn, "no stop event within the wait"),
        Some(StopCauseOwned::Caller) => "by the caller".to_owned(),
        Some(StopCauseOwned::DeviceGone) => paint(Tone::Bad, "the device went away"),
        Some(StopCauseOwned::Invalidated { code }) => paint(Tone::Bad, &format!("the system took the stream away ({code:#010x})")),
        Some(StopCauseOwned::Failed { call, code }) => paint(Tone::Bad, &format!("{call} failed ({code:#010x})")),
        Some(StopCauseOwned::Unknown(_)) => "a cause of a newer wire revision".to_owned(),
    };
    put(&mut out, format_args!("stopped    {stop}"));
    for e in &r.noted {
        put(&mut out, format_args!("  {}", paint(Tone::Dim, &format!("{e:?}"))));
    }
    put(
        &mut out,
        format_args!(
            "result     {}",
            if r.clean() {
                paint(Tone::Good, "clean")
            } else {
                paint(Tone::Bad, "not clean")
            }
        ),
    );
    out
}

/// A WAV file read back.
pub fn wav(format: &Format, stats: &Stats, paint: Paint<'_>) -> String {
    let frames = stats.bytes() / format.frame_bytes().max(1) as u64;
    format!("format     {format}\nframes     {frames}\nsamples    {}\n", samples(stats, paint))
}

/// One line of an endpoint followed: a change the system told, or a probe taken.
pub fn followed(followed: &Followed, paint: Paint<'_>) -> String {
    match followed {
        Followed::Changed { kind, after } => {
            format!("{:>7.1} s  {}  {kind}\n", after.as_secs_f64(), paint(Tone::Warn, "told   "))
        }
        Followed::Probed(probed) => {
            let why = match probed.cause {
                ProbeCause::First => "the first".to_owned(),
                ProbeCause::Asked => "asked".to_owned(),
                ProbeCause::Changed { kind } => format!("again: {kind}"),
                ProbeCause::Unknown(_) => "for a reason this build does not know".to_owned(),
            };
            format!("probed     {} {why}\n", paint(Tone::Id, &format!("#{}", probed.count.get())))
        }
    }
}

/// One step of a check of listening: who has the device, the readings, what to do and what was checked.
pub fn listened(step: &Listened, paint: Paint<'_>) -> String {
    match step {
        Listened::Users(users) if users.is_empty() => "in use     by no other program\n".to_owned(),
        Listened::Users(users) => {
            let names: Vec<String> = users.iter().map(|user| format!("{user} (process {})", user.process)).collect();
            format!("in use     {}\n", paint(Tone::Warn, &names.join(", ")))
        }
        Listened::Opened(info) => format!("stream     {}, period {:.2} ms\n", info.format, info.period.get() as f64 / 1e6),
        Listened::Part(part) => {
            let text = match part {
                Part::Listening => "listening, nothing recorded",
                Part::Recording => "recording from the same stream",
                Part::ListeningOn => "the recording stopped, listening on",
                Part::Unplug => "UNPLUG THE DEVICE NOW; this waits until it is gone",
                Part::Leaving => "the listener left",
            };
            format!("{}\n", paint(Tone::Id, &format!("-- {text}")))
        }
        Listened::Live(live) => live_line(live, paint),
        Listened::Checked(checked) => {
            let mark = if checked.passed {
                paint(Tone::Good, "pass")
            } else {
                paint(Tone::Bad, "FAIL")
            };
            format!("{mark}       {}: {}\n", checked.what, checked.found)
        }
    }
}

/// A level in dBFS to a tenth, `-inf` for silence.
fn level_text(level: Level) -> String {
    if level.get() <= SILENCE_DBFS {
        "-inf".to_owned()
    } else {
        format!("{:.1}", level.get())
    }
}

/// One line of a stream watched: the time, each channel's peak, RMS and held peak, the clock fit and what went wrong.
#[expect(clippy::cast_precision_loss, reason = "seconds printed to a tenth")]
pub fn live_line(live: &LiveOwned, paint: Paint<'_>) -> String {
    let c = &live.counters;
    let rate = f64::from(c.info.format.rate.get().max(1));
    let at = c.position.map_or(0.0, |p| p.get() as f64 / rate);
    let mut parts = vec![format!("{at:6.1} s")];
    if let Some(levels) = &live.levels {
        for (i, l) in levels.channels.iter().enumerate() {
            let full = if l.full_scale.get() > 0 {
                paint(Tone::Bad, &format!(" {} at full scale", l.full_scale.get()))
            } else {
                String::new()
            };
            parts.push(format!(
                "ch{} {} / {} held {}{full}",
                i + 1,
                level_text(l.peak),
                level_text(l.rms),
                level_text(l.held)
            ));
        }
    }
    parts.push(live.clock.map_or_else(
        || "clock -".to_owned(),
        |fit| {
            let tone = if fit.trusted { Tone::Good } else { Tone::Dim };
            paint(tone, &format!("clock {:+.1} ±{:.1} ppm", fit.ppm.get(), fit.ppm_error.get()))
        },
    ));
    let trouble = c.gaps.get() + c.overruns.get() + c.stalls.get() + c.events_lost.get();
    parts.push(paint(
        if trouble == 0 { Tone::Good } else { Tone::Bad },
        &format!("gaps {} overruns {} stalls {}", c.gaps.get(), c.overruns.get(), c.stalls.get()),
    ));
    if let Some(queued) = c.queued {
        parts.push(format!("queued {}", queued.get()));
    }
    let mut out = parts.join("  ");
    out.push('\n');
    out
}

/// What a watch did to the device and how the clock and counters ended.
pub fn watched(w: &Watched, paint: Paint<'_>) -> String {
    let mut out = String::new();
    for change in &w.changes {
        let at = change.at.map_or_else(|| "at the end".to_owned(), |at| format!("at frame {}", at.get()));
        let how = match &change.refused {
            None => paint(Tone::Good, "done"),
            Some(refusal) => paint(Tone::Bad, &format!("refused: {refusal}")),
        };
        put(&mut out, format_args!("set        {} {at}: {how}", change.what));
    }
    put(&mut out, format_args!("before     {}", controls_line(&w.before)));
    put(&mut out, format_args!("after      {}", controls_line(&w.after)));
    let restored = if w.restored() {
        paint(Tone::Good, "gain and mute as before")
    } else {
        paint(Tone::Bad, "gain or mute NOT as before")
    };
    put(&mut out, format_args!("restored   {restored}"));
    if let Some(reading) = &w.clock {
        let since = reading
            .trusted_since
            .map_or_else(|| "not yet trusted".to_owned(), |since| format!("trusted from {:.0} s", since.get() as f64 / 1e9));
        put(&mut out, format_args!("clock fit  {} points kept, {since}", reading.history.len()));
    }
    if let Some(live) = &w.live {
        let c = &live.counters;
        put(
            &mut out,
            format_args!(
                "counters   {} blocks, {} frames; gaps {} ({} flagged, {} frames lost), overruns {}, stalls {}, gain or mute changes {}, events lost {}, padding marks {}, silent {}, timestamp errors {}",
                c.blocks.get(),
                c.frames.get(),
                c.gaps.get(),
                c.gaps_flagged.get(),
                c.frames_lost.get(),
                c.overruns.get(),
                c.stalls.get(),
                c.state_changes.get(),
                c.events_lost.get(),
                c.padding_marks.get(),
                c.silent_blocks.get(),
                c.timestamp_errors.get()
            ),
        );
    }
    out
}

/// The gains and mute of a state, on one line.
pub fn controls_line(s: &StateOwned) -> String {
    let gain = s.volume.as_ref().map_or_else(
        || "no gain stage".to_owned(),
        |v| {
            let channels: Vec<String> = v.channels.iter().map(|g| format!("{} dB", g.get())).collect();
            format!("master {} dB, channels {}", v.master.get(), channels.join(", "))
        },
    );
    let mute = match s.mute {
        Some(true) => "muted",
        Some(false) => "not muted",
        None => "no mute",
    };
    format!("{gain}; {mute}")
}
