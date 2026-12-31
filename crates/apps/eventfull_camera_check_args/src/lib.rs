//! The command line of `eventfull-camera-check`: its commands ([Cmd]), the backend's choices, the leave to open a camera
//! and the parsers of its values. The binary's `Cli` flattens them with its version and colour flags.

use eventfull_camera_in::{Ask, FourCc};

/// The examples under the binary's help.
pub const EXAMPLES: &str = "Examples:
  eventfull-camera-check list                                        the cameras; opens none
  eventfull-camera-check formats --open-camera                       what the only camera offers; opens it, takes no picture
  eventfull-camera-check measure --open-camera --seconds 600         ten minutes at 1920x1080, 30 a second
  eventfull-camera-check set --open-camera \"power line\" \"50 Hz\"      sets a control; it stays set
  eventfull-camera-check measure --backend fake --seconds 10         the same on a made-up camera

Every command but list opens the camera: its light may go on, and another program may be kept from it. A real camera is opened only with --open-camera. No command keeps, shows or sends a picture.";

/// The backend a command runs on, and the leave to open a camera.
#[derive(clap::Args, Debug, Clone)]
pub struct BackendArg {
    /// The backend: v4l2 (the PC's cameras; Linux) or fake (a made-up webcam, for trying the tool).
    #[arg(long, global = true, default_value = "v4l2", value_parser = ["v4l2", "fake"])]
    pub backend: String,
    /// Lets the command open a real camera. Without it every command but list refuses; the fake one needs no leave.
    #[arg(long, global = true)]
    pub open_camera: bool,
}

/// The camera a command is about.
#[derive(clap::Args, Debug, Clone)]
pub struct CameraArg {
    /// The camera's id, or text its name contains (any case); the only camera when not given.
    #[arg(long, short)]
    pub camera: Option<String>,
}

/// The commands.
#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// The cameras with their ids, drivers, whether they may be opened and who has them open. Opens none.
    #[command(after_long_help = "Examples:\n  eventfull-camera-check list")]
    List,
    /// Every pixel format, size and rate of the camera, and its controls. Opens the camera and takes no picture.
    #[command(after_long_help = "Examples:\n  eventfull-camera-check formats --open-camera --camera C920")]
    Formats(CameraArg),
    /// Sets a control and prints what the driver made of it. Opens the camera and takes no picture; the control stays set.
    #[command(
        after_long_help = "Examples:\n  eventfull-camera-check set --open-camera \"auto exposure\" \"manual mode\"\n  eventfull-camera-check set --open-camera \"exposure time\" 10ms\n  eventfull-camera-check set --open-camera \"dynamic framerate\" off"
    )]
    Set(SetArgs),
    /// Runs the camera for a while and prints its rate, jitter, size and every frame lost, dropped, cut or damaged. The
    /// pictures are counted and thrown away: none is kept, shown or sent.
    #[command(
        after_long_help = "Examples:\n  eventfull-camera-check measure --open-camera --seconds 600\n  eventfull-camera-check measure --open-camera --pixels YUYV --size 640x480 --rate 30 --seconds 10"
    )]
    Measure(MeasureArgs),
}

/// What to set.
#[derive(clap::Args, Debug, Clone)]
pub struct SetArgs {
    #[command(flatten)]
    pub camera: CameraArg,
    /// The control: its number, or text its name contains (any case).
    pub control: String,
    /// What to set it to: a number, on or off, an entry of its list by number or name, a time as 10ms.
    #[arg(allow_negative_numbers = true)]
    pub setting: String,
}

/// What to measure.
#[derive(clap::Args, Debug, Clone)]
pub struct MeasureArgs {
    #[command(flatten)]
    pub camera: CameraArg,
    /// The pixel format, by its four characters; the camera must take it as it is.
    #[arg(long, default_value = "MJPG", value_parser = parse_pixels)]
    pub pixels: FourCc,
    /// The picture's size.
    #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
    pub size: [u32; 2],
    /// Frames a second; 0 takes what the camera is set to.
    #[arg(long, default_value_t = 30)]
    pub rate: u32,
    /// How long to run.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=3600))]
    pub seconds: u32, // spirit-level: allow(C0033) a command-line value, made a Duration at once
}

impl MeasureArgs {
    /// The format asked.
    pub fn ask(&self) -> Ask {
        let [width, height] = self.size;
        Ask::new(self.pixels, width, height, self.rate)
    }
}

/// `MJPG`; a shorter code is filled up with spaces, as the kernel has it.
fn parse_pixels(text: &str) -> Result<FourCc, String> {
    let mut code = [b' '; 4];
    let bytes = text.as_bytes();
    let room = code.get_mut(..bytes.len()).filter(|room| !room.is_empty() && text.is_ascii());
    room.ok_or_else(|| format!("{text:?} is not one to four characters, as MJPG or YUYV"))?
        .copy_from_slice(bytes);
    Ok(FourCc::new(code))
}

/// `1920x1080`.
fn parse_size(text: &str) -> Result<[u32; 2], String> {
    let sides = text.split_once('x').and_then(|(width, height)| Some([width.parse().ok()?, height.parse().ok()?]));
    sides.ok_or_else(|| format!("{text:?} is no size, as 1920x1080"))
}

#[cfg(test)]
mod tests {
    use eventfull_camera_in::FourCc;

    use super::{parse_pixels, parse_size};

    #[test]
    fn values_are_read_or_refused() {
        assert_eq!(parse_pixels("MJPG"), Ok(FourCc::MJPG));
        assert_eq!(parse_pixels("Y16"), Ok(FourCc::new(*b"Y16 ")));
        assert!(parse_pixels("").is_err() && parse_pixels("MJPEG").is_err() && parse_pixels("\u{e9}").is_err());
        assert_eq!(parse_size("640x480"), Ok([640, 480]));
        assert!(parse_size("640").is_err() && parse_size("640x-1").is_err());
    }
}
