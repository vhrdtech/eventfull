//! `eventfull-audio-check`: an audio input backend's endpoints, probes, state and recordings, from the command line.
//! The work is `eventfull_audio_check`'s; this parses, picks the backend and prints.

use std::fs::File;
use std::io::BufWriter;
use std::ops::ControlFlow;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use clap::{CommandFactory as _, Parser};
use eventfull_audio_check::show::{self, Tone};
use eventfull_audio_check::{
    Listen, ListenEnd, Report, Stats, Take, Watch, choose_endpoint, choose_format, follow, listen, parse, record, record_run, replay, watch,
};
use eventfull_audio_check_args::{
    BackendArg, Cmd, DeviceCmd, EXAMPLES, FileCmd, FollowArgs, GainArgs, ListenArgs, LiveArgs, MuteArgs, RecordArgs, SharedArgs,
};
use eventfull_audio_in::{AudioInput, EndpointOwned, FakeInput, FakePace, Format, Gain, Mode, Period};
use eventfull_audio_record::Recording;
use eventfull_core::{Actor, ActorId};
use eventfull_store::{Follow, ProjectOptions, Store, StoreOptions};
use exact_units::{Count, Index};

/// Checks an audio input backend: its endpoints, the formats a device takes, its state, and a recording written to
/// WAV or a project's run exactly as the device delivered it, with a report of every gap, overrun and stall; levels and
/// the device clock live. Nothing on the system is changed unless asked:
/// `gain` and `mute` set the device; `live --try-gain` and `--try-mute` change it for a while and put it back.
#[derive(Parser, Debug)]
#[command(name = "eventfull-audio-check", version = vc_build::version!(), after_help = EXAMPLES)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
    #[command(flatten)]
    backend: BackendArg,
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(Cli::command);
    let cli = vc_ui::parse::<Cli>();
    match command(&cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            #[expect(clippy::print_stderr, reason = "the binary's one error line")]
            {
                eprintln!("eventfull-audio-check: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Runs the command; false when a recording was not clean.
fn command(cli: &Cli) -> anyhow::Result<bool> {
    match &cli.command {
        Cmd::Device(asked) => on_backend(&cli.backend.backend, asked),
        Cmd::File(FileCmd::Wav { file }) => show_wav(file).map(|()| true),
        Cmd::File(FileCmd::Run { file }) => show_runs(file).map(|()| true),
    }
}

/// Runs the command on the backend named.
fn on_backend(backend: &str, command: &DeviceCmd) -> anyhow::Result<bool> {
    match backend {
        "fake" => {
            let card = eventfull_audio_in::FakeEndpoint::umc202hd();
            // listening goes on until told, so its blocks come as a card's do
            let listens = matches!(command, DeviceCmd::Listen(_));
            run(&FakeInput::new(if listens { card.paced(FakePace::Real) } else { card }), command)
        }
        #[cfg(windows)]
        "wasapi" => run(&eventfull_audio_wasapi::WasapiInput::new(), command),
        #[cfg(not(windows))]
        "wasapi" => anyhow::bail!("the wasapi backend runs on Windows only; --backend fake simulates a device"),
        #[cfg(target_os = "linux")]
        "alsa" => run(&eventfull_audio_alsa::AlsaInput::new(), command),
        #[cfg(not(target_os = "linux"))]
        "alsa" => anyhow::bail!("the alsa backend runs on Linux only; --backend fake simulates a device"),
        other => anyhow::bail!("no backend {other:?}"),
    }
}

fn paint(tone: Tone, text: &str) -> String {
    let style = match tone {
        Tone::Good => vc_ui::OK,
        Tone::Warn => vc_ui::WARN,
        Tone::Bad => vc_ui::ERR,
        Tone::Id => vc_ui::ID,
        Tone::Dim => vc_ui::DIM,
    };
    vc_ui::Paint::stdout().paint(style, text)
}

fn run<I>(input: &I, command: &DeviceCmd) -> anyhow::Result<bool>
where
    I: AudioInput + Clone + Send + Sync + 'static,
    I::Stream: Send + 'static,
{
    let asked = match command {
        DeviceCmd::List => return show_endpoints(input).map(|()| true),
        DeviceCmd::Probe(e) | DeviceCmd::State(e) => e,
        DeviceCmd::Record(args) => &args.stream.endpoint,
        DeviceCmd::Live(args) => &args.stream.endpoint,
        DeviceCmd::Shared(args) => &args.endpoint,
        DeviceCmd::Listen(args) => &args.stream.endpoint,
        DeviceCmd::Gain(args) => &args.endpoint,
        DeviceCmd::Mute(args) => &args.endpoint,
        DeviceCmd::Follow(args) => &args.endpoint,
    };
    let endpoints = input.endpoints().context("listing the capture endpoints")?;
    let endpoint = choose_endpoint(&endpoints, asked.endpoint.as_deref())?;
    let id = endpoint.id.clone();
    let done = match command {
        // listed above, before an endpoint was chosen
        DeviceCmd::List => Ok(()),
        DeviceCmd::Probe(_) => show_probe(input, &id),
        DeviceCmd::State(_) => show_state(input, &id),
        DeviceCmd::Record(args) => return record_to(input, &id, args),
        DeviceCmd::Live(args) => return live(input, &id, args),
        DeviceCmd::Shared(args) => return listen_shared(input, &endpoint, args),
        DeviceCmd::Listen(args) => return listen_to(input, &id, args),
        DeviceCmd::Gain(args) => set_gain(input, &id, args),
        DeviceCmd::Mute(args) => set_mute(input, &id, args),
        DeviceCmd::Follow(args) => follow_endpoint(input, &id, args),
    };
    done.map(|()| true)
}

/// Prints the capture endpoints.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_endpoints<I: AudioInput>(input: &I) -> anyhow::Result<()> {
    print!("{}", show::endpoints(&input.endpoints().context("listing the capture endpoints")?, &paint));
    Ok(())
}

/// Prints the formats the device takes and what the endpoint offers.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_probe<I: AudioInput>(input: &I, id: &str) -> anyhow::Result<()> {
    print!("{}", show::probe(&input.probe(id).with_context(|| format!("probing {id}"))?, &paint));
    Ok(())
}

/// Prints the device's state.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_state<I: AudioInput>(input: &I, id: &str) -> anyhow::Result<()> {
    print!("{}", show::state(&input.state(id).with_context(|| format!("reading the state of {id}"))?, &paint));
    Ok(())
}

#[expect(clippy::print_stdout, reason = "the binary's output")]
fn record_to<I: AudioInput>(input: &I, id: &str, args: &RecordArgs) -> anyhow::Result<bool> {
    let probe = input.probe(id).with_context(|| format!("probing {id}"))?;
    let format = choose_format(&probe, args.stream.ask())?;
    anyhow::ensure!(
        args.note.is_none() || args.into_run(),
        "a WAV file keeps no note: record into a project (--out FILE.wwt)"
    );
    println!(
        "recording  {} of {id}, {format}, {} s, into {}",
        probe.endpoint.name,
        args.stream.seconds,
        args.out.display()
    );
    let report = if args.into_run() {
        record_into(input, id, format, args)?
    } else {
        let file = File::create(&args.out).with_context(|| format!("creating {}", args.out.display()))?;
        record(input, id, format, args.stream.period, args.stream.frames(), BufWriter::new(file))
            .with_context(|| format!("recording {id}"))?
            .0
    };
    print!("{}", show::report(&report, &paint));
    Ok(report.clean())
}

/// Watches a stream live; false when it was not clean or the device's gain and mute are not as before.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn live<I: AudioInput>(input: &I, id: &str, args: &LiveArgs) -> anyhow::Result<bool> {
    let probe = input.probe(id).with_context(|| format!("probing {id}"))?;
    let format = choose_format(&probe, args.stream.ask())?;
    let try_gain = args
        .try_gain
        .map(|db| Gain::try_new(db).map_err(|e| anyhow::anyhow!("{db} dB is not a gain: {e:?}")))
        .transpose()?;
    println!("watching   {} of {id}, {format}, {} s", probe.endpoint.name, args.stream.seconds);
    let asked = Watch {
        id,
        format,
        mode: Mode::Exclusive,
        period: args.stream.period,
        frames: Count::new(args.stream.frames()),
        every: Count::new(u64::from(args.stream.rate)),
        try_gain,
        try_mute: args.try_mute,
    };
    show_watched(input, &asked)
}

/// Listens to the endpoint beside other programs; false when it was not clean.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn listen_shared<I: AudioInput>(input: &I, endpoint: &EndpointOwned, args: &SharedArgs) -> anyhow::Result<bool> {
    let shared = endpoint.shared().with_context(|| format!("the system does not share {} now", endpoint.name))?;
    let rate = u64::from(shared.format.rate.get());
    println!(
        "listening  to {} beside other programs, {}, through {}, {} s",
        endpoint.name, shared.format, shared.engine, args.seconds
    );
    let asked = Watch {
        id: &endpoint.id,
        format: shared.format,
        mode: Mode::Shared,
        period: Period::Default,
        frames: Count::new(u64::from(args.seconds) * rate),
        every: Count::new(rate),
        try_gain: None,
        try_mute: false,
    };
    show_watched(input, &asked)
}

/// Watches as `asked` and prints it; false when it was not clean or the device's gain and mute are not as before.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_watched<I: AudioInput>(input: &I, asked: &Watch<'_>) -> anyhow::Result<bool> {
    let id = asked.id;
    let watched = watch(input, asked, |live| print!("{}", show::live_line(live, &paint))).with_context(|| format!("watching {id}"))?;
    print!("{}", show::watched(&watched, &paint));
    let clean = watched.live.as_ref().is_some_and(|live| {
        let c = &live.counters;
        c.gaps.get() == 0 && c.overruns.get() == 0 && c.events_lost.get() == 0
    });
    Ok(clean && watched.restored() && watched.changes.iter().all(|change| change.refused.is_none()))
}

/// Checks listening and prints each step; false when a check failed.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn listen_to<I>(input: &I, id: &str, args: &ListenArgs) -> anyhow::Result<bool>
where
    I: AudioInput<Stream: Send> + Clone + Send + Sync + 'static,
{
    let probe = input.probe(id).with_context(|| format!("probing {id}"))?;
    let format = choose_format(&probe, args.stream.ask())?;
    println!("listening  to {} of {id}, {format}, {} s a part", probe.endpoint.name, args.stream.seconds);
    let end = if args.unplug { ListenEnd::Unplug } else { ListenEnd::Leave };
    let asked = Listen {
        id,
        format,
        period: args.stream.period,
        frames: Count::new(args.stream.frames()),
        take_over: args.take_over,
        end,
    };
    let passed = listen(&Arc::new(input.clone()), &asked, |step| print!("{}", show::listened(step, &paint)))
        .with_context(|| format!("listening to {id}"))?;
    let result = if passed {
        paint(Tone::Good, "every check passed")
    } else {
        paint(Tone::Bad, "a check FAILED")
    };
    println!("result     {result}");
    Ok(passed)
}

/// Follows the endpoint and prints each change told and each probe taken.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn follow_endpoint<I>(input: &I, id: &str, args: &FollowArgs) -> anyhow::Result<()>
where
    I: AudioInput + Clone + Send + Sync + 'static,
    I::Stream: Send + 'static,
{
    println!("following  {id}, {} s", args.seconds);
    follow(&Arc::new(input.clone()), id, Duration::from_secs(u64::from(args.seconds)), |followed| {
        print!("{}", show::followed(&followed, &paint));
        ControlFlow::Continue(())
    })
    .with_context(|| format!("following {id}"))
}

/// Sets the device's gain and prints it before and after.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn set_gain<I: AudioInput>(input: &I, id: &str, args: &GainArgs) -> anyhow::Result<()> {
    let gain = Gain::try_new(args.db).map_err(|e| anyhow::anyhow!("{} dB is not a gain: {e:?}", args.db))?;
    let channel = args
        .channel
        .map(|channel| channel.checked_sub(1).map(Index::new).context("channels count from 1"))
        .transpose()?;
    let before = input.state(id).with_context(|| format!("reading the state of {id}"))?;
    println!("before     {}", show::controls_line(&before));
    input.set_gain(id, gain, channel).with_context(|| format!("setting the gain of {id}"))?;
    println!(
        "after      {}",
        show::controls_line(&input.state(id).with_context(|| format!("reading the state of {id}"))?)
    );
    Ok(())
}

/// Mutes or unmutes the device and prints it before and after.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn set_mute<I: AudioInput>(input: &I, id: &str, args: &MuteArgs) -> anyhow::Result<()> {
    let before = input.state(id).with_context(|| format!("reading the state of {id}"))?;
    println!("before     {}", show::controls_line(&before));
    input.set_mute(id, args.mute == "on").with_context(|| format!("setting the mute of {id}"))?;
    println!(
        "after      {}",
        show::controls_line(&input.state(id).with_context(|| format!("reading the state of {id}"))?)
    );
    Ok(())
}

/// How the tool opens a project: it names itself as the machine in the project's log, and no person.
fn store_options() -> StoreOptions {
    let actor = Actor { id: ActorId(0), session: 0 };
    StoreOptions::new(ProjectOptions::new(actor, env!("CARGO_BIN_NAME")))
}

/// Records into a run of the project asked for.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn record_into<I: AudioInput>(input: &I, id: &str, format: Format, args: &RecordArgs) -> anyhow::Result<Report> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).context("the clock stands before 1970")?;
    let take = Take {
        id,
        format,
        period: args.stream.period,
        frames: Count::new(args.stream.frames()),
        note: args.note.as_deref().unwrap_or_default(),
        epoch: u64::try_from(since.as_nanos()).context("the clock stands past 2554")?,
    };
    let store = Store::open(&args.out, store_options()).with_context(|| format!("opening {}", args.out.display()))?;
    let (report, finished) = record_run(input, &take, &store).with_context(|| format!("recording {id}"))?;
    store.close().with_context(|| format!("closing {}", args.out.display()))?;
    println!("run        {}", show::run_id(finished.run, &paint));
    print!("{}", show::host_map(finished.host_map.as_ref().map_err(ToString::to_string), &paint));
    Ok(report)
}

/// Prints what the WAV file holds.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_wav(file: &Path) -> anyhow::Result<()> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let wav = parse(&bytes).with_context(|| format!("reading {} as WAV", file.display()))?;
    let mut stats = Stats::new(&wav.format);
    stats.add(wav.data);
    print!("{}", show::wav(&wav.format, &stats, &paint));
    Ok(())
}

/// Prints every recording of the project at `file`, each from what its run holds.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn show_runs(file: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(file.exists(), "no project at {}", file.display());
    let store = Store::open_read(file, store_options(), Follow::OnRefresh).with_context(|| format!("opening {}", file.display()))?;
    let runs = Recording::list(&store)?;
    anyhow::ensure!(!runs.is_empty(), "no recording in {}", file.display());
    for run in runs {
        let recording = Recording::open(&store, run).with_context(|| format!("opening run {}", show::run_id(run, &show::plain)))?;
        let report = replay(&recording).with_context(|| format!("reading run {}", show::run_id(run, &show::plain)))?;
        println!("run        {}", show::run_id(run, &paint));
        let map = recording.host_map().ok_or_else(|| "the run holds none".to_owned());
        print!(
            "{}{}{}",
            show::source(recording.source(), &paint),
            show::host_map(map, &paint),
            show::report(&report, &paint)
        );
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod choices_tests {
    use clap::CommandFactory as _;
    use std::path::{Path, PathBuf};

    #[test]
    fn usage_errors_list_the_choices() {
        // CARGO_BIN_EXE_* is set for integration tests only, which also make cargo build the binary
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
            || {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .find(|dir| dir.join("Cargo.lock").is_file())
                    .expect("the workspace root")
                    .join("target")
            },
            PathBuf::from,
        );
        let bin = target.join("debug").join("eventfull-audio-check");
        vc_test::missing_choices_listed(&bin, &super::Cli::command());
    }
}
