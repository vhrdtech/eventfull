//! What `/proc` tells about a card's PCM devices: who has each substream open, whether it runs, its rate.
//!
//! The kernel writes these files for every card; reading them opens no device, so a card held by a sound server can
//! still be told about.

use std::fs;
use std::path::{Path, PathBuf};

use exact_units::Bytes;

/// Most bytes read of one file under `/proc`: each is a few hundred.
const READ_MAX: Bytes<u64> = Bytes::new(64 * 1024);

/// Most substreams read of one PCM device.
const SUBSTREAMS_MAX: usize = 64;

/// Most PCM devices read of one card.
const PCMS_MAX: usize = 256;

/// Most cards read: ALSA's own limit is 32, 256 with a kernel option.
const CARDS_MAX: usize = 256;

/// A card as `/proc/asound/cards` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Card {
    /// Its index, which changes with the order cards appear in.
    pub(crate) index: u32,
    /// Its id (`Generic_1`, `U192k`), which stays across boots and plugs.
    pub(crate) id: String,
    /// Its driver's name for itself (`HDA-Intel`, `USB-Audio`).
    pub(crate) driver: String,
    /// Its short name (`HD-Audio Generic`, `UMC202HD 192k`).
    pub(crate) name: String,
}

/// Whether a PCM device plays or captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stream {
    /// It plays (`pcm0p`).
    Playback,
    /// It captures (`pcm0c`).
    Capture,
}

impl Stream {
    fn letter(self) -> char {
        match self {
            Self::Playback => 'p',
            Self::Capture => 'c',
        }
    }
}

/// An open substream as its `status` file tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Substream {
    /// The process that opened it.
    pub(crate) owner: u32,
    /// Whether it runs (`RUNNING`, also `DRAINING`); open and stopped otherwise.
    pub(crate) running: bool,
}

/// `/proc`, or a copy of its files under another root in tests.
#[derive(Debug, Clone)]
pub(crate) struct Proc {
    root: PathBuf,
}

impl Proc {
    /// The system's `/proc`.
    pub(crate) fn system() -> Self {
        Self::at(Path::new("/proc"))
    }

    /// The files under `root`, laid out as `/proc`.
    pub(crate) fn at(root: &Path) -> Self {
        Self { root: root.to_owned() }
    }

    /// The cards present, in index order.
    pub(crate) fn cards(&self) -> Vec<Card> {
        read(&self.root.join("asound/cards")).map(|text| cards(&text)).unwrap_or_default()
    }

    /// The card with id `id`.
    pub(crate) fn card(&self, id: &str) -> Option<Card> {
        self.cards().into_iter().find(|card| card.id == id)
    }

    fn pcm_dir(&self, card: u32, device: u32, stream: Stream) -> PathBuf {
        self.root.join(format!("asound/card{card}/pcm{device}{}", stream.letter()))
    }

    /// The card's PCM devices, in order.
    pub(crate) fn pcms(&self, card: u32) -> Vec<(u32, Stream)> {
        let Ok(entries) = fs::read_dir(self.root.join(format!("asound/card{card}"))) else {
            return Vec::new();
        };
        let mut found: Vec<(u32, Stream)> = entries
            .filter_map(Result::ok)
            .take(PCMS_MAX)
            .filter_map(|entry| pcm_name(entry.file_name().to_str()?))
            .collect();
        found.sort_unstable();
        found
    }

    /// The open substreams of a PCM device.
    pub(crate) fn substreams(&self, card: u32, device: u32, stream: Stream) -> Vec<Substream> {
        let Ok(entries) = fs::read_dir(self.pcm_dir(card, device, stream)) else {
            return Vec::new();
        };
        let mut subs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.starts_with("sub")))
            .take(SUBSTREAMS_MAX)
            .map(|entry| entry.path())
            .collect();
        subs.sort_unstable();
        let open = subs.iter().filter_map(|sub| status(&read(&sub.join("status"))?));
        open.map(|sub| Substream { owner: self.process_of(sub.owner), ..sub }).collect()
    }

    /// The process of `thread`; `thread` itself once it is gone. ALSA names the thread that opened a substream.
    fn process_of(&self, thread: u32) -> u32 {
        let told = read(&self.root.join(format!("{thread}/status")));
        told.and_then(|text| field(&text, "Tgid")?.parse().ok()).unwrap_or(thread)
    }

    /// The rate an open substream of a PCM device runs at; `None` when none is set up.
    pub(crate) fn rate(&self, card: u32, device: u32, stream: Stream) -> Option<u32> {
        (0..SUBSTREAMS_MAX)
            .map_while(|sub| read(&self.pcm_dir(card, device, stream).join(format!("sub{sub}/hw_params"))))
            .find_map(|text| rate(&text))
    }

    /// A PCM device's name, as its driver gives it.
    pub(crate) fn pcm_name(&self, card: u32, device: u32, stream: Stream) -> Option<String> {
        field(&read(&self.pcm_dir(card, device, stream).join("info"))?, "name").map(str::to_owned)
    }

    /// A process's name; empty when it is gone.
    pub(crate) fn comm(&self, process: u32) -> String {
        read(&self.root.join(format!("{process}/comm")))
            .map(|name| name.trim_end().to_owned())
            .unwrap_or_default()
    }

    /// The kernel's release (`6.12.4-arch1-1`); empty when unreadable.
    pub(crate) fn kernel_release(&self) -> String {
        read(&self.root.join("sys/kernel/osrelease"))
            .map(|release| release.trim().to_owned())
            .unwrap_or_default()
    }
}

/// A file's text, at most [READ_MAX] bytes of it.
fn read(path: &Path) -> Option<String> {
    eventfull_sysfs::text(path, READ_MAX)
}

/// The cards in `/proc/asound/cards`: ` 1 [Generic_1      ]: HDA-Intel - HD-Audio Generic`, each followed by a line of
/// its long name.
fn cards(text: &str) -> Vec<Card> {
    text.lines().filter_map(card).take(CARDS_MAX).collect()
}

fn card(line: &str) -> Option<Card> {
    let (index, rest) = line.trim_start().split_once(' ')?;
    let index = index.parse().ok()?;
    let rest = rest.strip_prefix('[')?;
    let (id, rest) = rest.split_once(']')?;
    let (driver, name) = rest.strip_prefix(':')?.split_once(" - ")?;
    Some(Card {
        index,
        id: id.trim().to_owned(),
        driver: driver.trim().to_owned(),
        name: name.trim().to_owned(),
    })
}

/// The device and stream of a directory named `pcm3c`.
fn pcm_name(name: &str) -> Option<(u32, Stream)> {
    let rest = name.strip_prefix("pcm")?;
    let (digits, letter) = rest.split_at_checked(rest.len().checked_sub(1)?)?;
    let stream = match letter {
        "p" => Stream::Playback,
        "c" => Stream::Capture,
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, stream))
}

/// The value of `key: value` among `text`'s lines, without the spaces around it.
fn field<'t>(text: &'t str, key: &str) -> Option<&'t str> {
    text.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        (k.trim() == key).then(|| v.trim())
    })
}

/// An open substream from its `status` text, its owner the thread that opened it; `None` for `closed`.
fn status(text: &str) -> Option<Substream> {
    let state = field(text, "state")?;
    let owner = field(text, "owner_pid")?.parse().ok()?;
    Some(Substream { owner, running: matches!(state, "RUNNING" | "DRAINING") })
}

/// The rate in a `hw_params` text, `rate: 48000 (48000/1)`; `None` for `closed` or `no setup`.
fn rate(text: &str) -> Option<u32> {
    field(text, "rate")?.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Card, Proc, Stream, Substream, cards, pcm_name, rate, status};

    const RUNNING: &str = "state: RUNNING\nowner_pid   : 1966\ntrigger_time: 5.1\ntstamp      : 0.0\ndelay       : 64\navail       : 64\navail_max   : 128\n-----\nhw_ptr      : 1024\nappl_ptr    : 960\n";

    #[test]
    fn reads_cards() {
        let text = " 0 [Generic        ]: HDA-Intel - HD-Audio Generic\n                      HD-Audio Generic at 0xdc488000 irq 131\n 1 [U192k          ]: USB-Audio - UMC202HD 192k\n                      BEHRINGER UMC202HD 192k at usb-0000:00:14.0-1, high speed\n";
        assert_eq!(
            cards(text),
            vec![
                Card {
                    index: 0,
                    id: "Generic".to_owned(),
                    driver: "HDA-Intel".to_owned(),
                    name: "HD-Audio Generic".to_owned()
                },
                Card {
                    index: 1,
                    id: "U192k".to_owned(),
                    driver: "USB-Audio".to_owned(),
                    name: "UMC202HD 192k".to_owned()
                },
            ]
        );
        assert_eq!(cards("--- no soundcards ---\n"), Vec::new());
    }

    #[test]
    fn reads_status() {
        assert_eq!(status(RUNNING), Some(Substream { owner: 1966, running: true }));
        assert_eq!(status("state: PREPARED\nowner_pid   : 7\n"), Some(Substream { owner: 7, running: false }));
        assert_eq!(status("closed\n"), None);
    }

    #[test]
    fn reads_rate() {
        let params = "access: MMAP_INTERLEAVED\nformat: S32_LE\nsubformat: STD\nchannels: 2\nrate: 48000 (48000/1)\nperiod_size: 1024\n";
        assert_eq!(rate(params), Some(48_000));
        assert_eq!(rate("closed\n"), None);
        assert_eq!(rate("no setup\n"), None);
    }

    #[test]
    fn reads_pcm_names() {
        assert_eq!(pcm_name("pcm0c"), Some((0, Stream::Capture)));
        assert_eq!(pcm_name("pcm12p"), Some((12, Stream::Playback)));
        for other in ["pcm", "pcmc", "pcm0", "pcm0x", "codec#0", "id", "pcm-1c"] {
            assert_eq!(pcm_name(other), None, "{other}");
        }
    }

    /// ALSA names the thread that opened a substream; a thread that is gone stands for itself.
    #[test]
    fn a_substreams_owner_is_the_process_of_its_thread() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let sub = root.path().join("asound/card1/pcm0c/sub0");
        fs::create_dir_all(&sub).expect("a scratch folder");
        fs::write(sub.join("status"), RUNNING).expect("a scratch file");
        let proc = Proc::at(root.path());
        assert_eq!(proc.substreams(1, 0, Stream::Capture), [Substream { owner: 1966, running: true }]);

        fs::create_dir_all(root.path().join("1966")).expect("a scratch folder");
        fs::write(root.path().join("1966/status"), "Name:\tcapture\nTgid:\t1900\nPid:\t1966\n").expect("a scratch file");
        assert_eq!(proc.substreams(1, 0, Stream::Capture), [Substream { owner: 1900, running: true }]);
    }

    #[test]
    fn reads_a_card() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let card = root.path().join("asound/card1");
        for (dir, sub, status, params) in [
            ("pcm0c", "sub0", "closed\n", "closed\n"),
            ("pcm0p", "sub0", RUNNING, "rate: 44100 (44100/1)\n"),
            ("pcm0p", "sub1", "state: SETUP\nowner_pid   : 42\n", "rate: 44100 (44100/1)\n"),
        ] {
            let path = card.join(dir).join(sub);
            fs::create_dir_all(&path).expect("a scratch folder");
            fs::write(path.join("status"), status).expect("a scratch file");
            fs::write(path.join("hw_params"), params).expect("a scratch file");
        }
        fs::write(card.join("pcm0c/info"), "card: 1\ndevice: 0\nid: ALC269VC Analog\nname: ALC269VC Analog\n").expect("a scratch file");
        fs::create_dir_all(root.path().join("1966")).expect("a scratch folder");
        fs::write(root.path().join("1966/comm"), "wireplumber\n").expect("a scratch file");
        let proc = Proc::at(root.path());
        assert_eq!(proc.pcms(1), vec![(0, Stream::Playback), (0, Stream::Capture)]);
        assert_eq!(proc.substreams(1, 0, Stream::Capture), Vec::new());
        assert_eq!(
            proc.substreams(1, 0, Stream::Playback),
            vec![Substream { owner: 1966, running: true }, Substream { owner: 42, running: false }]
        );
        assert_eq!(proc.rate(1, 0, Stream::Playback), Some(44_100));
        assert_eq!(proc.rate(1, 0, Stream::Capture), None);
        assert_eq!(proc.pcm_name(1, 0, Stream::Capture).as_deref(), Some("ALC269VC Analog"));
        assert_eq!(proc.comm(1966), "wireplumber");
        assert_eq!(proc.comm(1), "");
        assert_eq!(proc.pcms(2), Vec::new());
    }
}
