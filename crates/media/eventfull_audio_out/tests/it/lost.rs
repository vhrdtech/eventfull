//! A real sound server whose only sink is removed while the player plays into it, and made again (TL-385): the playhead
//! goes on with the wall clock and the sound comes back.
//!
//! The server is PipeWire with WirePlumber, started by the test in a scratch folder: it opens no card of the PC and plays
//! nothing anybody hears. Skipped with a note where they are not installed.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_audio_out::{DeviceChoice, OutputSettings, opener};
use eventfull_player::{Extent, NoVideo, Player, PlayerInput, PlayerSettings};
use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream};
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::{Speed, SystemPlayClock};

/// Against a hang only: how long the server, the device and the sound may take to come.
const WAIT: Duration = Duration::from_secs(30);
/// How far the playhead may be from the wall clock, in seconds, after two sinks were lost: each holds it for the player's
/// `device_stall`, 0.2 s, never for the 2 s a silent device takes to count as lost.
const BEHIND_MAX_S: f64 = 1.0;
/// Set for the test's own second process, which plays on the server.
const SERVER: &str = "EVENTFULL_TEST_SOUND_SERVER";
const SINK: &str = "eventfull-test-sink";
const NAME: &str = "lost::a_sink_removed_and_made_again_gets_the_sound_back";

/// WirePlumber without the PC's own devices: only what the test makes is there.
const NO_DEVICES: &str = "wireplumber.profiles = {
  main = {
    hardware.audio = disabled
    hardware.bluetooth = disabled
    hardware.video-capture = disabled
    monitor.alsa = disabled
    monitor.alsa-midi = disabled
    monitor.bluez = disabled
    monitor.bluez-midi = disabled
    monitor.v4l2 = disabled
    monitor.libcamera = disabled
    support.logind = disabled
    support.reserve-device = disabled
    support.portal-permissionstore = disabled
  }
}
";

/// ALSA's default device through PipeWire's plugin.
const ALSA: &str = "</usr/share/alsa/alsa.conf>
pcm.!default { type pipewire playback_node \"-1\" capture_node \"-1\" hint { show on description \"PipeWire\" } }
ctl.!default { type pipewire }
";

/// Processes killed when the test ends, however it ends.
struct Daemons(Vec<Child>);

impl Drop for Daemons {
    fn drop(&mut self) {
        for child in &mut self.0 {
            // an error: it ended already
            child.kill().ok();
            child.wait().ok();
        }
    }
}

fn is_installed(program: &str) -> bool {
    let asked = Command::new(program).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status();
    asked.is_ok()
}

/// `program` on the server in `dir` and with no other: neither the person's server nor their settings.
fn command(program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.env("XDG_RUNTIME_DIR", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("ALSA_CONFIG_PATH", dir.join("asound.conf"))
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .env_remove("PIPEWIRE_REMOTE")
        .env_remove("PIPEWIRE_RUNTIME_DIR")
        .env(SERVER, dir);
    c
}

#[test]
fn a_sink_removed_and_made_again_gets_the_sound_back() {
    if let Some(dir) = std::env::var_os(SERVER) {
        for line in plays_over_a_lost_sink(Path::new(&dir)) {
            eprintln!("{line}");
        }
        return;
    }
    if let Some(missing) = ["pipewire", "wireplumber", "pw-cli"].into_iter().find(|p| !is_installed(p)) {
        eprintln!("skipped: {missing} missing");
        return;
    }
    let dir = tempfile::tempdir().expect("a scratch folder");
    let conf = dir.path().join("config/wireplumber/wireplumber.conf.d");
    std::fs::create_dir_all(&conf).expect("a folder");
    std::fs::write(conf.join("no-devices.conf"), NO_DEVICES).expect("written");
    std::fs::write(dir.path().join("asound.conf"), ALSA).expect("written");
    let mut daemons = Daemons(Vec::new());
    for program in ["pipewire", "wireplumber"] {
        let quiet = Stdio::null;
        daemons
            .0
            .push(command(program, dir.path()).stdout(quiet()).stderr(quiet()).spawn().expect("it starts"));
        let socket = dir.path().join("pipewire-0");
        until("the server's socket", || socket.exists());
    }
    // the sound server is found by the environment, which a process gets at its start
    let test = std::env::current_exe().expect("this test's binary");
    let done = command(test, dir.path()).args([NAME, "--exact", "--nocapture"]).status().expect("it runs");
    assert!(done.success(), "the player over a lost sink: {done}");
}

fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let started = Instant::now();
    while !is_so() {
        assert!(started.elapsed() < WAIT, "{what} did not come");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn pw_cli(dir: &Path, args: &[&str]) {
    let done = command("pw-cli", dir).args(args).stdout(Stdio::null()).status().expect("pw-cli runs");
    assert!(done.success(), "pw-cli {args:?}: {done}");
}

fn make_sink(dir: &Path) {
    let props = format!(
        "{{ factory.name = support.null-audio-sink node.name = {SINK} media.class = Audio/Sink object.linger = true audio.position = [ FL FR ] }}"
    );
    pw_cli(dir, &["create-node", "adapter", &props]);
}

/// Silence without an end at any rate and channels: the server plays it as any sound.
struct Quiet(AudioInfo);

struct QuietStream(SoundShape, Tick);

impl SoundStream for QuietStream {
    type Error = std::convert::Infallible;

    fn shape(&self) -> SoundShape {
        self.0
    }

    fn start(&self) -> Tick {
        self.1
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Self::Error> {
        out.fill(0.0);
        Ok(out.len())
    }
}

impl SoundRead for Quiet {
    type Error = std::convert::Infallible;
    type Stream<'r> = QuietStream;

    fn info(&self) -> &AudioInfo {
        &self.0
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<QuietStream, Self::Error> {
        Ok(QuietStream(shape, span.start()))
    }
}

/// Play watched a look every 5 ms.
struct Watched {
    player: Player,
    started: Instant,
    last: Tick,
    /// What changed, and when.
    log: Vec<String>,
}

impl Watched {
    /// Looks until `is_so`: the playhead never goes back and stays near the wall clock.
    fn until(&mut self, what: &str, mut is_so: impl FnMut(&Player) -> bool) {
        let from = Instant::now();
        let mut said = (self.player.on_sound_clock(), self.player.sound_fault().cloned());
        loop {
            self.player.update();
            let t = self.player.position();
            let wall_s = self.started.elapsed().as_secs_f64();
            assert!(t >= self.last, "the playhead never goes back");
            self.last = t;
            let behind_s = wall_s - t.0 as f64 / 1e9;
            assert!(
                behind_s.abs() < BEHIND_MAX_S,
                "{what}: the playhead is {behind_s:.3} s behind the wall clock: {:#?}",
                self.log
            );
            let now = (self.player.on_sound_clock(), self.player.sound_fault().cloned());
            if now != said {
                self.log
                    .push(format!("{wall_s:.3} s: on the sound clock {}, fault {:?}, {behind_s:.3} s behind", now.0, now.1));
                said = now;
            }
            if is_so(&self.player) {
                self.log.push(format!("{wall_s:.3} s: {what}, {behind_s:.3} s behind"));
                return;
            }
            assert!(from.elapsed() < WAIT, "{what} did not come: {:#?}", self.log);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Plays for `time`.
    fn plays(&mut self, what: &str, time: Duration) {
        let from = Instant::now();
        self.until(what, |_| from.elapsed() >= time);
    }

    /// The sound plays and has for a second: longer than a device takes to say what it holds.
    fn sounds(&mut self, what: &str) {
        let mut since = None;
        self.until(what, |p| {
            let plays = p.on_sound_clock() && p.sound_fault().is_none() && p.latency() > Duration::ZERO;
            let from = *since.get_or_insert_with(Instant::now);
            if !plays {
                since = None;
            }
            plays && from.elapsed() > Duration::from_secs(1)
        });
    }
}

/// Plays while the sink comes and goes: what the player said of it.
fn plays_over_a_lost_sink(dir: &Path) -> Vec<String> {
    let info = AudioInfo {
        rate: NonZeroU32::new(48_000).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
        length: None,
    };
    let mut player = Player::new(PlayerInput::<NoVideo, Quiet> {
        video: None,
        sound: Some(Quiet(info)),
        out: None,
        wall: Arc::new(SystemPlayClock::new()),
        clock: ClockKey(1),
        extent: Some(Arc::new(|| Extent {
            span: TickSpan::new(Tick(0), Tick(3_600_000_000_000)).expect("a span"),
            live: false,
        })),
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    player.reopen_with(opener(DeviceChoice::Default, OutputSettings::default())).expect("a thread");
    player.play(Speed::FORWARD);
    let mut play = Watched { player, started: Instant::now(), last: Tick(0), log: Vec::new() };
    play.plays("no sink yet", Duration::from_secs(3));
    for k in 1..=2 {
        make_sink(dir);
        play.sounds(&format!("sink {k} plays"));
        pw_cli(dir, &["destroy", SINK]);
        play.plays(&format!("sink {k} removed"), Duration::from_secs(5));
    }
    make_sink(dir);
    play.sounds("the last sink plays");
    play.log
}
