//! The lane heads page (TL-312): a head of every kind in every state, at three widths and in both strips, in both themes.

use egui::{Rect, RichText, ScrollArea, Sense, Slider, Ui, vec2};
use eventfull_timeline::head::scale::{self, ScaleMark, ScaleMarkKind};
use eventfull_timeline::head::{self, Buttons, HeadBadge, HeadChip, HeadIcon, HeadState, LaneHead, Rail};
use eventfull_timeline::theme::Theme;
use eventfull_view::arrange::HeadStep;
use eventfull_view::heatmap::ColourMap;
use eventfull_view::sources::{Badge, Tone};

use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Every kind in every state",
        group: "Elements",
        element: "Lane heads",
        order: 99,
        story: Story {
            problem: "A lane's light, project band and value axis each moved its name and buttons, so no two heads \
                      lined up and a click on the gear needed a look first.",
            setup: "A column per state and a row per kind, at 232, 170 and 128 points and in both strips, in both themes. The names, \
                    values and sources are made up.",
            try_it: "Move the pointer over a head: the gear and the i button show left of the light, always there. \
                     Lower the heads to one line, or raise them: facts and chips go on in further lines, then the heat \
                     map shows its colours. A text cut with … shows whole on hover. Run time down.",
            solution: "One grid places a head's parts for every kind: rail, icon, name, buttons, light and scale. \
                       Nothing a lane has or lacks moves a name. A narrow head lets go of its colours, facts and \
                       chip words before it cuts the name.",
        },
        make: || Box::new(HeadsPage { high: HIGH_PX }),
    }
}

/// The heads' forms with their widths: the header column's, then a strip's (TL-314).
const FORMS: [(HeadStep, f32); 5] = [
    (HeadStep::Full, 232.0),
    (HeadStep::Full, 170.0),
    (HeadStep::Full, 128.0),
    (HeadStep::Names, 96.0),
    (HeadStep::Icons, 44.0),
];
/// The heads' height with time across, to start with and its limits.
const HIGH_PX: f32 = 90.0;
const HIGH_LIMITS_PX: std::ops::RangeInclusive<f32> = 22.0..=120.0;
/// Between two heads.
const GAP_PX: f32 = 6.0;

/// The states, each named as its column's title.
const STATES: [(&str, Option<HeadState>); 10] = [
    ("recorded or done", None),
    ("live", Some(HeadState::Live)),
    ("computing", Some(HeadState::Computing(Some(0.62)))),
    ("computing, share unknown", Some(HeadState::Computing(None))),
    ("waiting for its device", Some(HeadState::Waiting)),
    ("stale", Some(HeadState::Stale)),
    ("failed", Some(HeadState::Failed)),
    ("a layer missing", Some(HeadState::Missing)),
    ("unsaved", Some(HeadState::Unsaved)),
    ("no data yet", Some(HeadState::NoData)),
];

/// What a kind's sample head says: its name, its facts and its scale, texts at shares across.
struct Sample {
    icon: HeadIcon,
    name: &'static str,
    facts: &'static str,
    scale: &'static [(f32, &'static str)],
    /// Its scale names rows.
    rows: bool,
}

const fn sample(icon: HeadIcon, name: &'static str, facts: &'static str) -> Sample {
    Sample { icon, name, facts, scale: &[], rows: false }
}

/// A head of each kind.
const SAMPLES: [Sample; 13] = [
    Sample {
        scale: &[(0.25, "can0"), (0.75, "can1")],
        rows: true,
        ..sample(HeadIcon::Events, "frames", "CanFrame")
    },
    Sample {
        scale: &[(0.04, "4.2 V"), (0.5, "3.6"), (0.96, "3.0")],
        ..sample(HeadIcon::Series, "cell_voltage", "1 kS/s · 1 ch · i16")
    },
    Sample {
        scale: &[(0.17, "valid"), (0.5, "ready"), (0.83, "irq")],
        rows: true,
        ..sample(HeadIcon::Bits, "handshake", "100 MS/s · 3 ch · u8")
    },
    sample(HeadIcon::States, "drive.mode", "DriveMode"),
    Sample {
        scale: &[(0.1, "8 kHz"), (0.5, "4"), (0.96, "0")],
        ..sample(HeadIcon::Heatmap, "spectrum", "100 S/s · 128 frequency")
    },
    sample(HeadIcon::Packets, "video.packets", "Packet"),
    sample(HeadIcon::Pictures, "camera", "1920 × 1080 · 30 fps"),
    sample(HeadIcon::Icons, "heading", "10 S/s · 1 ch · f32"),
    sample(HeadIcon::Clips, "edit", "Clip"),
    Sample {
        scale: &[(0.04, "12 A"), (0.5, "6"), (0.96, "0")],
        ..sample(HeadIcon::Layers, "motor", "")
    },
    sample(HeadIcon::Comments, "Comments", "4 open"),
    sample(HeadIcon::View, "Map", ""),
    sample(HeadIcon::Clock, "rf0 · capture", "no map · own origin"),
];

struct HeadsPage {
    /// The heads' height with time across.
    high: f32,
}

/// Paints the head of `s` in `state` in `rect`, its buttons while the pointer is on it.
fn paint(
    ui: &Ui,
    theme: &Theme,
    (s, n): (&Sample, usize),
    (state, step): (Option<HeadState>, HeadStep),
    (rect, o): (Rect, eventfull_view::Orientation),
) {
    let c = &theme.colors;
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let on = ui.rect_contains_pointer(rect);
    painter.rect_filled(rect, 0.0, if on { c.raised } else { c.surface });
    let chips = [
        HeadChip {
            name: "current",
            value: "6.2",
            keeps_room: true,
            colour: c.hue(0),
            active: true,
            drawn: true,
        },
        HeadChip {
            name: "limit",
            value: "8.0",
            keeps_room: true,
            colour: c.hue(3),
            active: false,
            drawn: true,
        },
    ];
    let missing = state == Some(HeadState::Missing);
    let badge = Badge {
        tone: if missing { Tone::Missing } else { Tone::Referenced },
        forms: if missing {
            vec!["2 layers · 1 missing".into(), "1 missing".into()]
        } else {
            vec!["2 sources".into()]
        },
    };
    let sourced = missing || s.icon == HeadIcon::Packets;
    let word = state.and_then(|s| Some((s.short()?, s.ink(theme))));
    let head = LaneHead {
        step,
        colour: Some(c.hue(n)),
        muted: state == Some(HeadState::NoData),
        scaled: !s.scale.is_empty(),
        state,
        rail: match (state, s.icon) {
            (Some(HeadState::Unsaved), _) => Rail::Unsaved,
            (_, HeadIcon::Packets | HeadIcon::Pictures) => Rail::Project(c.hue(5)),
            _ => Rail::None,
        },
        buttons: if on { Buttons::Shown { info: false } } else { Buttons::Hidden },
        chips: if s.icon == HeadIcon::Layers { &chips } else { &[] },
        badge: sourced.then_some(HeadBadge { badge: &badge, project: None }),
        facts: s.facts,
        value: Some(match &word {
            Some((w, ink)) => (w.as_str(), *ink),
            None => (s.scale.first().filter(|_| !s.rows).map_or("", |(_, t)| *t), c.ink),
        }),
        legend: (s.icon == HeadIcon::Heatmap).then_some(("−95", "−20 dB", ColourMap::default())),
        ..LaneHead::new(s.icon, s.name)
    };
    let painted = head::paint(&painter, theme, &head, (rect, o));
    let mut cuts = painted.cuts;
    cuts.extend(painted.cut);
    cuts.extend(painted.value.filter(|c| c.shown != c.full));
    eventfull_timeline::cut::show(ui, &cuts);
    let thick = match o {
        eventfull_view::Orientation::Horizontal => rect.height(),
        eventfull_view::Orientation::Vertical => rect.width(),
    };
    #[expect(clippy::cast_precision_loss, reason = "a few rows")]
    let row_px = thick / s.scale.len().max(1) as f32;
    if step != HeadStep::Full {
        return;
    }
    let marks = s.scale.iter().map(|(at, text)| ScaleMark {
        across: at * thick,
        text,
        kind: if s.rows {
            ScaleMarkKind::Row { px: row_px, ink: c.ink3 }
        } else {
            ScaleMarkKind::Value { within: (0.0, thick) }
        },
    });
    scale::paint(&painter, (rect, o), theme, marks);
}

impl HeadsPage {
    /// The heads of one theme in one form: a row per kind, a column per state.
    fn table(&self, ui: &mut Ui, theme: &Theme, (step, wide): (HeadStep, f32), o: Orientation) {
        let high = match o {
            Orientation::Horizontal => self.high,
            Orientation::Vertical if step != HeadStep::Full => theme.sizes.head_row_px,
            Orientation::Vertical => theme.sizes.head_track_tier_px.1,
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP_PX;
            for (name, _) in STATES {
                let (r, _) = ui.allocate_exact_size(vec2(wide, 16.0), Sense::hover());
                let text = RichText::new(name).font(theme.tick_font());
                ui.put(r, egui::Label::new(text).truncate());
            }
        });
        for (n, s) in SAMPLES.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP_PX;
                for (_, state) in STATES {
                    let (r, _) = ui.allocate_exact_size(vec2(wide, high), Sense::hover());
                    if ui.is_rect_visible(r) {
                        paint(ui, theme, (s, n), (state, step), (r, view_orientation(o)));
                    }
                }
            });
        }
    }
}

impl Page for HeadsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let across = g.orientation == Orientation::Horizontal;
        let slider = Slider::new(&mut self.high, HIGH_LIMITS_PX).step_by(1.0).text("height of a head, points");
        ui.add_enabled(across, slider)
            .on_disabled_hover_text("With time down every head is as high as the head band: run time across to change it.");
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            let themes = [("dark", egui::Theme::Dark), ("light", egui::Theme::Light)];
            for (step, wide) in FORMS {
                for (name, mode) in themes {
                    ui.add_space(GAP_PX);
                    ui.strong(format!("{wide} points, {name}"));
                    self.table(ui, &Theme::for_egui(mode), (step, wide), g.orientation);
                }
            }
        });
    }
}
