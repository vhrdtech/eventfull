//! `eventfull-camera-check`: a camera input backend's cameras, formats and controls, and a stream measured, from the
//! command line. The work is `eventfull_camera_check`'s; this parses, picks the backend and prints.

use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use clap::{CommandFactory as _, Parser};
use eventfull_camera_check::show::{self, Tone};
use eventfull_camera_check::{choose, measure};
use eventfull_camera_check_args::{BackendArg, Cmd, EXAMPLES, MeasureArgs, SetArgs};
use eventfull_camera_in::{CameraInput, FakeCamera, FakeInput};

/// How often a measurement says how far it is.
const PROGRESS: Duration = Duration::from_secs(10);

/// Checks a camera input backend: the cameras it lists, what one offers, a control set, and a stream measured: its rate,
/// jitter and lost frames. It keeps, shows and sends no picture. All but `list` open the camera, a real one only with
/// --open-camera.
#[derive(Parser, Debug)]
#[command(name = "eventfull-camera-check", version = vc_build::version!(), after_help = EXAMPLES)]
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
                eprintln!("eventfull-camera-check: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Runs the command; false when a stream was not clean.
fn command(cli: &Cli) -> anyhow::Result<bool> {
    if cli.backend.backend == "fake" {
        return run(&FakeInput::new([FakeCamera::webcam()]), &cli.command);
    }
    anyhow::ensure!(
        matches!(cli.command, Cmd::List) || cli.backend.open_camera,
        "this opens a real camera: its light may go on, and it sees what is before it. Add --open-camera to allow it, or try --backend fake"
    );
    on_this_system(&cli.command)
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn on_this_system(command: &Cmd) -> anyhow::Result<bool> {
    run(&eventfull_camera_v4l2::V4l2Input::new(), command)
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn on_this_system(_: &Cmd) -> anyhow::Result<bool> {
    anyhow::bail!("the v4l2 backend runs on 64-bit Linux only; --backend fake makes a camera up")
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
fn run(input: &impl CameraInput, command: &Cmd) -> anyhow::Result<bool> {
    let cameras = input.cameras().context("listing the cameras")?;
    let id = |typed: &Option<String>| choose::camera(&cameras, typed.as_deref()).map(|listed| listed.camera.id.clone());
    match command {
        Cmd::List => print!("{}", show::cameras(&cameras, &paint)),
        Cmd::Formats(asked) => {
            let id = id(&asked.camera)?;
            print!("{}", show::probe(&input.probe(&id).with_context(|| format!("asking {id}"))?, &paint));
        }
        Cmd::Set(asked) => set(input, &id(&asked.camera.camera)?, asked)?,
        Cmd::Measure(asked) => return measured(input, &id(&asked.camera.camera)?, asked),
    }
    Ok(true)
}

/// Sets a control and prints it before and after.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn set(input: &impl CameraInput, id: &str, asked: &SetArgs) -> anyhow::Result<()> {
    let probe = input.probe(id).with_context(|| format!("asking {id}"))?;
    let control = choose::control(&probe.controls, &asked.control)?;
    let setting = choose::setting(control, &asked.setting)?;
    println!("before     {} = {}", control.value.name, control.value.setting);
    let now = input
        .set_control(id, control.value.id, &setting)
        .with_context(|| format!("setting {}", control.value.name))?;
    println!("after      {} = {}", now.name, now.setting);
    Ok(())
}

/// Measures a stream and prints how far it is, then the report; false when it was not clean.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn measured(input: &impl CameraInput, id: &str, asked: &MeasureArgs) -> anyhow::Result<bool> {
    let ask = asked.ask();
    println!("measuring  {id}, {ask}, {} s", asked.seconds);
    let length = Duration::from_secs(asked.seconds.into());
    let report = measure(input, id, ask, length, PROGRESS, |so_far| {
        println!("           {:.0} of {} s, {} frames", so_far.time.as_secs_f64(), asked.seconds, so_far.frames.get());
    });
    let report = report.with_context(|| format!("measuring {id}"))?;
    print!("{}", show::report(&report, &paint));
    Ok(report.clean())
}
