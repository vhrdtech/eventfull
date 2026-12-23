//! A host's entries in the lane menus (TL-317) of the store page "Lane menu": the settings of the job that computed the
//! spectrogram, and the analyses each lane can start. A setting picked holds from the next frame on; an analysis starts
//! nothing here.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_timeline::widget::{LaneAction, LaneActionControl, LaneActionGroup, LaneInput, LanePicture, Timeline};
use eventfull_view::status::{LaneState, Progress};

/// The transform sizes offered, and the one that holds at first.
const FFT_SIZES: [u32; 8] = [256, 512, 1024, 2048, 4096, 8192, 16384, 32768];
const FFT_SIZE: &str = "2048";
/// How far the spectrogram's job has come.
const DONE: (u64, u64) = (62, 100);

/// The settings' picked values by the setting's name.
type Settings = Arc<Mutex<BTreeMap<&'static str, String>>>;

/// The host of the sample entries.
pub(super) struct Entries {
    spectrogram: Option<TrackId>,
    settings: Settings,
}

impl Entries {
    /// The host's entries for a store whose `spectrogram` was computed.
    pub(super) fn new(spectrogram: Option<TrackId>) -> Self {
        let first = [
            ("FFT size", FFT_SIZE),
            ("Overlap", "50 %"),
            ("Window", "Hann"),
            ("Engine", "rustfft"),
        ];
        let settings = first.into_iter().map(|(name, v)| (name, v.to_owned())).collect();
        Self { spectrogram, settings: Arc::new(Mutex::new(settings)) }
    }

    /// Gives `timeline` the entries and the spectrogram's state, still being computed.
    pub(super) fn attach(&self, timeline: &mut Timeline) {
        let (spectrogram, settings) = (self.spectrogram.map(LaneTrack::of), Arc::clone(&self.settings));
        timeline.set_lane_actions(Some(Box::new(move |track| {
            let mut entries = analyses();
            if Some(track) == spectrogram {
                entries.extend(computed(&settings.lock().unwrap_or_else(PoisonError::into_inner)));
            }
            entries
        })));
        if let (Some(track), Some(of)) = (spectrogram, NonZeroU64::new(DONE.1)) {
            let progress = Some(Progress::Steps { done: DONE.0, of });
            timeline.set_lane_status(track, Some(LaneState::Computing { progress }));
        }
    }

    /// Takes the entry `id` chosen in a menu: a setting's value, `FFT size=1024`.
    pub(super) fn choose(&self, id: &str) {
        let Some((name, value)) = id.split_once('=') else { return };
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, held)) = settings.iter_mut().find(|(k, _)| **k == name) {
            value.clone_into(held);
        }
    }
}

fn computed(held: &BTreeMap<&'static str, String>) -> Vec<LaneAction> {
    let group = LaneActionGroup::Computed("Spectrogram".to_owned());
    let value = |name: &'static str, control, label: &str, picture, hover: &str| LaneAction {
        id: format!("{name}={label}"),
        label: label.to_owned(),
        hover: hover.to_owned(),
        menu: vec![name.to_owned()],
        checked: Some(held.get(name).is_some_and(|v| v == label)),
        group: group.clone(),
        control,
        picture,
        ..LaneAction::default()
    };
    let choice = LaneActionControl::Choice;
    let mut entries: Vec<LaneAction> = FFT_SIZES
        .iter()
        .map(|n| {
            value(
                "FFT size",
                LaneActionControl::Stops,
                &n.to_string(),
                None,
                "Samples per transform: more tells tones apart, fewer tells times apart",
            )
        })
        .collect();
    for (label, hover) in [
        ("None", "Each transform starts where the last ended"),
        ("50 %", "Each transform shares half its samples with the last"),
        ("75 %", "Each transform shares three quarters of its samples with the last"),
        ("87.5 %", "Each transform shares seven eighths of its samples with the last"),
    ] {
        entries.push(value("Overlap", choice, label, None, hover));
    }
    for (label, picture, hover) in [
        (
            "Rectangular",
            LanePicture::WINDOW_RECTANGULAR,
            "No weighing: the narrowest peaks, sidelobes at -13 dB",
        ),
        ("Hann", LanePicture::WINDOW_HANN, "Sidelobes at -31 dB: the usual choice"),
        (
            "Blackman-Harris",
            LanePicture::WINDOW_BLACKMAN_HARRIS,
            "Wider peaks, sidelobes under -92 dB: faint tones beside loud ones",
        ),
    ] {
        entries.push(value("Window", choice, label, Some(picture), hover));
    }
    for (label, hover) in [
        ("rustfft", "Fast, with SIMD; its last bits depend on the CPU"),
        ("Exact", "The same bits on every machine, slower: for results to compare"),
    ] {
        entries.push(value("Engine", choice, label, None, hover));
    }
    entries.push(LaneAction {
        id: "remove".to_owned(),
        label: "Remove".to_owned(),
        hover: "Removes the spectrogram; its microphone's samples stay".to_owned(),
        group,
        picture: Some(LanePicture::TRASH),
        ..LaneAction::default()
    });
    entries
}

fn analyses() -> Vec<LaneAction> {
    let tile = |label: &str, input, picture, hover: &str| LaneAction {
        id: label.to_owned(),
        label: label.to_owned(),
        hover: hover.to_owned(),
        control: LaneActionControl::Tile(input),
        picture: Some(picture),
        ..LaneAction::default()
    };
    let (samples, events) = (LaneInput::Samples, LaneInput::Events);
    let xy = |with: &str| LaneAction {
        id: format!("XY {with}"),
        label: with.to_owned(),
        menu: vec!["XY with".to_owned()],
        ..tile("XY", samples, LanePicture::XY, "Draws this lane against another")
    };
    vec![
        tile("Spectrogram", samples, LanePicture::SPECTROGRAM, "Levels over time and frequency, as a lane"),
        tile("Spectrum", samples, LanePicture::SPECTRUM, "Levels over frequency in the window, as a pane"),
        tile("Bursts", samples, LanePicture::BURSTS, "Finds bursts by their level, as an events lane"),
        LaneAction {
            off: Some("The lane has one channel.".to_owned()),
            ..tile("Split", samples, LanePicture::SPLIT, "One channel as a lane of its own")
        },
        xy("motor.phase"),
        xy("load.current"),
        tile("Rate", events, LanePicture::RATE, "Items per window, as a series lane"),
        tile("Table", events, LanePicture::TABLE, "The items as rows"),
        tile("Histogram", events, LanePicture::HISTOGRAM, "Items per value of a field"),
        tile("Filter", events, LanePicture::FILTER, "The items a field lets through, as a lane"),
        LaneAction {
            id: "comment".to_owned(),
            label: "Comment on this lane".to_owned(),
            hover: "Starts a thread on the lane".to_owned(),
            ..LaneAction::default()
        },
        LaneAction {
            id: "wav".to_owned(),
            label: "WAV".to_owned(),
            hover: "Writes the lane to a file".to_owned(),
            menu: vec!["Export".to_owned()],
            ..LaneAction::default()
        },
    ]
}
