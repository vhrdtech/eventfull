//! The command line of `eventfull-audio-check`: its commands ([Cmd]), the backend's choices and the parsers of its
//! values. The binary's `Cli` flattens them with its version and colour flags. Only the binary links clap.

use std::path::PathBuf;

use eventfull_audio_check::FormatAsk;
use eventfull_audio_in::Period;
use exact_units::Nanos;

/// The examples under the binary's help.
pub const EXAMPLES: &str = "Examples:
  eventfull-audio-check list                                          capture endpoints, the default marked *
  eventfull-audio-check probe --endpoint UMC                          every format the device takes
  eventfull-audio-check state --endpoint UMC                          volume, mute, consent, who holds it
  eventfull-audio-check record --endpoint UMC --rate 96000 --seconds 10 --out r96.wav
  eventfull-audio-check wav r96.wav                                   the file's format, frames and hash
  eventfull-audio-check record --rate 96000 --out takes.wwt --note \"gain at 12 o'clock\"
  eventfull-audio-check run takes.wwt                                 the same report, from the recorded run alone
  eventfull-audio-check live --rate 96000 --seconds 30 --try-gain -6  levels and clock each second, gain put back";

/// The backend a command runs on.
#[derive(clap::Args, Debug, Clone)]
pub struct BackendArg {
    /// The backend: wasapi (Windows), alsa (a card's hw: device, and the sound server for shared use; Linux) or fake (a simulated UMC202HD,
    /// for trying the tool); this system's own by default. Reading a file needs none.
    #[arg(long, global = true, default_value = BACKEND_DEFAULT, value_parser = ["wasapi", "alsa", "fake"])]
    pub backend: String,
}

/// The backend of this system.
const BACKEND_DEFAULT: &str = if cfg!(target_os = "linux") { "alsa" } else { "wasapi" };

/// The endpoint a command is about.
#[derive(clap::Args, Debug, Clone)]
pub struct EndpointArg {
    /// The endpoint's id, or text its name or device name contains (any case); the default capture endpoint when not
    /// given.
    #[arg(long, short)]
    pub endpoint: Option<String>,
}

/// The commands.
#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// One that asks a device.
    #[command(flatten)]
    Device(DeviceCmd),
    /// One that reads a file.
    #[command(flatten)]
    File(FileCmd),
}

/// Commands that ask a device, through the backend.
#[derive(clap::Subcommand, Debug)]
pub enum DeviceCmd {
    /// Capture endpoints with their devices, USB ids and drivers; the default is marked *.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check list")]
    List,
    /// Every format the device takes in exclusive mode, asked one by one, and what the endpoint offers besides.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check probe\n  eventfull-audio-check probe --endpoint UMC")]
    Probe(EndpointArg),
    /// Volume per channel, mute, consent, and the processes that hold sessions on the endpoint.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check state --endpoint UMC")]
    State(EndpointArg),
    /// Records into a WAV file or a project's run exactly as the device delivers: no conversion, no filling; then
    /// reports.
    #[command(
        after_long_help = "Examples:\n  eventfull-audio-check record --endpoint UMC --rate 96000 --seconds 10 --out r96.wav\n  eventfull-audio-check record --rate 192000 --bits 24/32 --period min --seconds 10 --out r192.wav\n  eventfull-audio-check record --rate 96000 --seconds 300 --out takes.wwt --note \"line in, gain at 12 o'clock\""
    )]
    Record(RecordArgs),
    /// Runs a stream without keeping it and prints, each second, every channel's peak, RMS and held peak in dBFS, the
    /// device clock against the host's and what went wrong; then the counters. With --try-gain or --try-mute it changes
    /// the device halfway and puts its gain and mute back at the end.
    #[command(
        after_long_help = "Examples:\n  eventfull-audio-check live --endpoint UMC --rate 96000 --seconds 30\n  eventfull-audio-check live --rate 96000 --seconds 20 --try-gain -6 --try-mute"
    )]
    Live(LiveArgs),
    /// Listens beside other programs, at the format the system's sound engine runs the endpoint at, and prints each
    /// second's levels and clock as `live` does. It takes the device from nobody and changes nothing.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check shared --endpoint UMC --seconds 10")]
    Shared(SharedArgs),
    /// Checks listening: levels with nothing recorded, a recording that joins the stream without opening the device
    /// again, the listener that hears on after it, and the stream closed after the last listener or by an unplug. Keeps
    /// no sound; prints pass or FAIL for each.
    #[command(
        after_long_help = "Examples:\n  eventfull-audio-check listen --endpoint UMC --rate 48000 --seconds 5\n  eventfull-audio-check listen --endpoint UMC --rate 48000 --seconds 5 --unplug"
    )]
    Listen(ListenArgs),
    /// Sets the device's own gain, master or one channel, and prints it before and after. It stays set.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check gain --endpoint UMC 0\n  eventfull-audio-check gain --channel 2 -- -6")]
    Gain(GainArgs),
    /// Follows the endpoint as the system changes it: prints each change the system tells (plugged, a property, the
    /// device, programs on the same device's output) and each probe taken again once a burst settled. Changes nothing.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check follow --endpoint UMC --seconds 60")]
    Follow(FollowArgs),
    /// Mutes or unmutes the device and prints it before and after. It stays set.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check mute --endpoint UMC off")]
    Mute(MuteArgs),
}

/// Commands that read a file a recording made, with no backend.
#[derive(clap::Subcommand, Debug)]
pub enum FileCmd {
    /// A WAV file's format, frames, hash, peaks and padding bits, to compare with a recording's report.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check wav r96.wav")]
    Wav {
        /// The file.
        #[arg(value_hint = clap::ValueHint::FilePath)]
        file: PathBuf,
    },
    /// The recordings in a project: where each came from, and its report made again from what the run holds.
    #[command(after_long_help = "Examples:\n  eventfull-audio-check run takes.wwt")]
    Run {
        /// The project (.wwt).
        #[arg(value_hint = clap::ValueHint::FilePath)]
        file: PathBuf,
    },
}

/// The format and period a stream asks.
#[derive(clap::Args, Debug, Clone)]
pub struct StreamArgs {
    #[command(flatten)]
    pub endpoint: EndpointArg,
    /// Frames a second; the device must take it as it is.
    #[arg(long)]
    pub rate: u32,
    /// Channels; the most the device takes at the rate when not given.
    #[arg(long)]
    pub channels: Option<u16>,
    /// Valid bits over container bits, as 24/32; the most the device takes when not given.
    #[arg(long, value_parser = parse_bits)]
    pub bits: Option<(u8, u8)>,
    /// Float samples rather than integers.
    #[arg(long)]
    pub float: bool,
    /// The device period: default, min, or a length such as 2ms or 1500us.
    #[arg(long, default_value = "default", value_parser = parse_period)]
    pub period: Period,
    /// How long to run.
    #[arg(long, default_value_t = 10)]
    pub seconds: u32, // spirit-level: allow(C0033) a command-line value, turned into frames at the rate
}

impl StreamArgs {
    /// The format asked.
    pub fn ask(&self) -> FormatAsk {
        FormatAsk {
            rate: Some(self.rate),
            channels: self.channels,
            bits: self.bits,
            float: self.float.then_some(true),
        }
    }

    /// Frames to capture: seconds at the rate.
    pub fn frames(&self) -> u64 {
        u64::from(self.seconds) * u64::from(self.rate)
    }
}

/// What a recording asks.
#[derive(clap::Args, Debug, Clone)]
pub struct RecordArgs {
    #[command(flatten)]
    pub stream: StreamArgs,
    /// Where to: a WAV file to write, or a project (.wwt) to add a run to, made when it is not there. A run also keeps
    /// the source, every block's times and every event.
    #[arg(long, short, value_hint = clap::ValueHint::FilePath)]
    pub out: PathBuf,
    /// Kept with a run: the physical settings, such as the input used, the gain knob and the switches.
    #[arg(long)]
    pub note: Option<String>,
}

impl RecordArgs {
    /// Whether it goes into a project's run rather than a WAV file.
    pub fn into_run(&self) -> bool {
        self.out.extension().is_some_and(|e| e.eq_ignore_ascii_case("wwt"))
    }
}

/// What a watch asks.
#[derive(clap::Args, Debug, Clone)]
pub struct LiveArgs {
    #[command(flatten)]
    pub stream: StreamArgs,
    /// Sets the device's master gain to this many dB halfway, to see the levels follow; put back at the end.
    #[arg(long, allow_negative_numbers = true)]
    pub try_gain: Option<f32>, // spirit-level: allow(C0033) a command-line value, made a Gain at once
    /// Mutes the device halfway; put back at the end.
    #[arg(long)]
    pub try_mute: bool,
}

/// What listening beside other programs asks.
#[derive(clap::Args, Debug, Clone)]
pub struct SharedArgs {
    #[command(flatten)]
    pub endpoint: EndpointArg,
    /// How long to listen.
    #[arg(long, default_value_t = 10)]
    pub seconds: u32, // spirit-level: allow(C0033) a command-line value, turned into frames at the engine's rate
}

/// What a check of listening asks.
#[derive(clap::Args, Debug, Clone)]
pub struct ListenArgs {
    /// The stream; each part (listening, recording, listening again) runs this many seconds.
    #[command(flatten)]
    pub stream: StreamArgs,
    /// Takes the device from another program that uses it; refused by name without it.
    #[arg(long)]
    pub take_over: bool,
    /// Ends by unplugging: says when to pull the card and waits until it is gone.
    #[arg(long)]
    pub unplug: bool,
}

/// What a follow asks.
#[derive(clap::Args, Debug, Clone)]
pub struct FollowArgs {
    #[command(flatten)]
    pub endpoint: EndpointArg,
    /// How long to follow.
    #[arg(long, default_value_t = 30)]
    pub seconds: u32, // spirit-level: allow(C0033) a command-line value, made a Duration at once
}

/// A gain to set.
#[derive(clap::Args, Debug, Clone)]
pub struct GainArgs {
    #[command(flatten)]
    pub endpoint: EndpointArg,
    /// The gain in dB against unity, within the range `probe` shows.
    #[arg(allow_negative_numbers = true)]
    pub db: f32, // spirit-level: allow(C0033) a command-line value, made a Gain at once
    /// One channel's gain, counted from 1; the master gain when not given.
    #[arg(long)]
    pub channel: Option<u16>,
}

/// A mute to set.
#[derive(clap::Args, Debug, Clone)]
pub struct MuteArgs {
    #[command(flatten)]
    pub endpoint: EndpointArg,
    /// on or off.
    #[arg(value_parser = ["on", "off"])]
    pub mute: String,
}

/// `24/32` as valid bits and container bits.
///
/// # Errors
///
/// A message naming the form.
pub fn parse_bits(text: &str) -> Result<(u8, u8), String> {
    let wrong = || format!("{text:?} is not valid bits over container bits, such as 24/32");
    let (valid, container) = text.split_once('/').ok_or_else(wrong)?;
    Ok((
        valid.trim().parse().map_err(|e| format!("{}: {e}", wrong()))?,
        container.trim().parse().map_err(|e| format!("{}: {e}", wrong()))?,
    ))
}

/// `default`, `min`, or a length in ms or us.
///
/// # Errors
///
/// A message naming the forms.
pub fn parse_period(text: &str) -> Result<Period, String> {
    let wrong = || format!("{text:?} is not default, min or a length such as 2ms or 1500us");
    let nanos = |number: &str, scale: u64| -> Result<u64, String> {
        let number: u64 = number.trim().parse().map_err(|e| format!("{}: {e}", wrong()))?;
        number.checked_mul(scale).filter(|&n| n > 0).ok_or_else(wrong)
    };
    match text {
        "default" => Ok(Period::Default),
        "min" => Ok(Period::Minimum),
        _ => {
            let period = if let Some(ms) = text.strip_suffix("ms") {
                nanos(ms, 1_000_000)?
            } else if let Some(us) = text.strip_suffix("us") {
                nanos(us, 1_000)?
            } else {
                return Err(wrong());
            };
            Ok(Period::Asked { period: Nanos::new(period) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_and_periods_parse() {
        assert_eq!(parse_bits("24/32"), Ok((24, 32)));
        assert!(parse_bits("24").is_err());
        assert_eq!(parse_period("min"), Ok(Period::Minimum));
        assert_eq!(parse_period("2ms"), Ok(Period::Asked { period: Nanos::new(2_000_000) }));
        assert_eq!(parse_period("1500us"), Ok(Period::Asked { period: Nanos::new(1_500_000) }));
        assert!(parse_period("0ms").is_err());
        assert!(parse_period("3").is_err());
    }
}
