//! `eventfull-audio-check`: an audio input backend's endpoints, probes, state and recordings, from the command line.
//! The work is `eventfull_audio_check`'s; this parses, picks the backend and prints.

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;

use anyhow::Context as _;
use clap::{CommandFactory as _, Parser};
use eventfull_audio_check::show::{self, Tone};
use eventfull_audio_check::{Stats, choose_endpoint, choose_format, parse, record};
use eventfull_audio_check_args::{BackendArg, Cmd, EXAMPLES, RecordArgs};
use eventfull_audio_in::{AudioInput, FakeInput};

/// Checks an audio input backend: its endpoints, the formats a device takes, its state, and a recording written to
/// WAV exactly as the device delivered it, with a report of every gap, overrun and stall. Nothing on the system is
/// changed.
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
    match backend(&cli) {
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

/// Runs the command on the backend asked; false when a recording was not clean.
fn backend(cli: &Cli) -> anyhow::Result<bool> {
    match cli.backend.backend.as_str() {
        "fake" => run(&FakeInput::new(eventfull_audio_in::FakeEndpoint::umc202hd()), &cli.command),
        #[cfg(windows)]
        "wasapi" => run(&eventfull_audio_wasapi::WasapiInput::new(), &cli.command),
        #[cfg(not(windows))]
        "wasapi" => anyhow::bail!("the wasapi backend runs on Windows only; --backend fake simulates a device"),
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

#[expect(clippy::print_stdout, reason = "the binary's output")]
fn run<I: AudioInput>(input: &I, command: &Cmd) -> anyhow::Result<bool> {
    let endpoint = |asked: Option<&str>| -> anyhow::Result<String> {
        let endpoints = input.endpoints().context("listing the capture endpoints")?;
        Ok(choose_endpoint(&endpoints, asked)?.id)
    };
    match command {
        Cmd::List => print!("{}", show::endpoints(&input.endpoints().context("listing the capture endpoints")?, &paint)),
        Cmd::Probe(e) => {
            let id = endpoint(e.endpoint.as_deref())?;
            print!("{}", show::probe(&input.probe(&id).with_context(|| format!("probing {id}"))?, &paint));
        }
        Cmd::State(e) => {
            let id = endpoint(e.endpoint.as_deref())?;
            print!("{}", show::state(&input.state(&id).with_context(|| format!("reading the state of {id}"))?, &paint));
        }
        Cmd::Record(args) => return record_to(input, &endpoint(args.endpoint.endpoint.as_deref())?, args),
        Cmd::Wav { file } => {
            let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            let wav = parse(&bytes).with_context(|| format!("reading {} as WAV", file.display()))?;
            let mut stats = Stats::new(&wav.format);
            stats.add(wav.data);
            print!("{}", show::wav(&wav.format, &stats, &paint));
        }
    }
    Ok(true)
}

#[expect(clippy::print_stdout, reason = "the binary's output")]
fn record_to<I: AudioInput>(input: &I, id: &str, args: &RecordArgs) -> anyhow::Result<bool> {
    let probe = input.probe(id).with_context(|| format!("probing {id}"))?;
    let format = choose_format(&probe.formats, args.ask())?;
    println!("recording  {} of {id}, {format}, into {}", probe.endpoint.name, args.out.display());
    let file = File::create(&args.out).with_context(|| format!("creating {}", args.out.display()))?;
    let (report, _) =
        record(input, id, format, args.period, args.frames(), BufWriter::new(file)).with_context(|| format!("recording {id}"))?;
    print!("{}", show::report(&report, &paint));
    Ok(report.clean())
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
