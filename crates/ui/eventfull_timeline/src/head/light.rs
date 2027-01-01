//! The light of a lane's head (TL-312): vhrd_egui's [StatusLight], one place in every head, its colour the state's.
//! Something computing fills a pie in place of the dot; a sector turns there while how far is not known.

use egui::{Color32, Painter, Pos2};
use eventfull_view::absence::Absence;
use eventfull_view::status::{LaneState, LaneStatus, Progress};
use ve_dash::{Status, StatusLight};

use crate::theme::{Mode, Theme};

/// A light's diameter, in points; its glow reaches further.
pub const LIGHT_PX: f32 = 8.0;
/// The side of the light at an icon's corner in a strip of icons (TL-314).
pub const CORNER_LIGHT_PX: f32 = 6.0;

/// The state a head's light shows, most pressing first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HeadState {
    /// The job that writes the track failed.
    Failed,
    /// Late items of the track are not among those shown.
    LateLeft,
    /// The track is being computed: the share done, none when not known.
    Computing(Option<f32>),
    /// A layer's data is missing.
    Missing,
    /// The device it is recorded from is away; the recording goes on once it is back.
    Waiting,
    /// The track is being recorded.
    Live,
    /// It was computed from inputs that changed since.
    Stale,
    /// It is kept in RAM only.
    Unsaved,
    /// The host expects the track; the store has nothing of it yet.
    NoData,
}

impl HeadState {
    /// What a light shows for `status` and a lane with a layer's data `missing`; none for a track recorded or computed
    /// and current.
    pub fn of(status: &LaneStatus, missing: bool) -> Option<Self> {
        let own = status.top().and_then(|s| match s {
            LaneState::Failed { .. } => Some(Self::Failed),
            LaneState::LateLeft(_) => Some(Self::LateLeft),
            #[expect(clippy::cast_possible_truncation, reason = "a share from 0 to 1")]
            LaneState::Computing { progress } => Some(Self::Computing(progress.as_ref().map(|p| Progress::fraction(p) as f32))),
            LaneState::Waiting { .. } => Some(Self::Waiting),
            LaneState::Live => Some(Self::Live),
            LaneState::Stale { .. } => Some(Self::Stale),
            LaneState::Unsaved => Some(Self::Unsaved),
            LaneState::Done => None,
        });
        match own {
            Some(Self::Failed | Self::Computing(_)) => own,
            _ if missing => Some(Self::Missing),
            _ => own,
        }
    }

    /// The state in words for the head's second line; none for what the light or the source badge says alone.
    pub fn words(self) -> Option<String> {
        match self {
            Self::Failed => Some("failed".to_owned()),
            Self::Computing(Some(p)) => Some(format!("computing {} %", percent(p))),
            Self::Computing(None) => Some("computing".to_owned()),
            Self::LateLeft => Some("late items left out".to_owned()),
            Self::Missing | Self::Live => None,
            Self::Waiting => Some("waiting".to_owned()),
            Self::Stale => Some("stale".to_owned()),
            Self::Unsaved => Some("unsaved".to_owned()),
            Self::NoData => Some(Absence::NotYet.word().to_owned()),
        }
    }

    /// The state in words for a head `wide` points wide: under the full width a computed track says its share alone, or
    /// nothing, as its light says the rest.
    pub fn words_in(self, wide: f32, theme: &Theme) -> Option<String> {
        match self {
            Self::Computing(_) if wide < theme.sizes.header_px => self.short(),
            s => s.words(),
        }
    }

    /// The state in one short word, or its share: for a head with one line; none where its light says it all or the
    /// lane's value says more.
    pub fn short(self) -> Option<String> {
        match self {
            Self::Computing(Some(p)) => Some(format!("{} %", percent(p))),
            Self::Computing(None) => None,
            Self::Missing => Some("missing".to_owned()),
            Self::LateLeft => Some("late left out".to_owned()),
            s => s.words(),
        }
    }

    /// The colour of its words: the light's, faint for no data.
    pub fn ink(self, theme: &Theme) -> Color32 {
        match self {
            Self::NoData => theme.colors.ink3,
            s => s.status().color(&palette(theme)),
        }
    }

    /// Its place among the states, 0 the most pressing.
    pub fn rank(self) -> u8 {
        match self {
            Self::Failed => 0,
            Self::LateLeft => 1,
            Self::Computing(_) => 2,
            Self::Missing => 3,
            Self::Waiting => 4,
            Self::Live => 5,
            Self::Stale => 6,
            Self::Unsaved => 7,
            Self::NoData => 8,
        }
    }

    fn status(self) -> Status {
        match self {
            Self::Failed | Self::Missing => Status::Crit,
            Self::Computing(_) => Status::Info,
            Self::Live => Status::Good,
            Self::LateLeft | Self::Waiting | Self::Stale | Self::Unsaved => Status::Warn,
            Self::NoData => Status::Off,
        }
    }

    /// Paints its light, `diameter` wide, round `centre`.
    pub fn paint(self, painter: &Painter, theme: &Theme, centre: Pos2, diameter: f32) {
        let light = StatusLight::dot_only(self.status()).diameter(diameter).theme(palette(theme));
        match self {
            Self::Computing(share) => light.share(share),
            _ => light,
        }
        .paint_at(painter, centre);
    }
}

/// The share `p` in whole percent, rounded down: 100 only once all is done.
fn percent(p: f32) -> u8 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 100")]
    let whole = (p.clamp(0.0, 1.0) * 100.0).floor() as u8;
    whole
}

/// The status colours of `theme`'s mode, on a head's ground.
fn palette(theme: &Theme) -> ve_dash::Theme {
    let mut p = match theme.mode {
        Mode::Dark => ve_dash::Theme::dark(),
        Mode::Light => ve_dash::Theme::light(),
    };
    p.panel_bg = theme.colors.surface;
    p
}
