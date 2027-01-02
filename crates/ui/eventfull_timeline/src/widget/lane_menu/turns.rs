//! Orientation in a lane's menu (TL-389): what the numbers of the lane's track mean as an orientation.
//!
//! It is the track's own convention, kept with the project: every lane of the track follows it, and an undo takes it back.
//! The button beside Draw as puts it or takes it away; the group under Look says and changes it, and holds the host's entries
//! for it.

use std::sync::Arc;

use egui::{Align, Label, Layout, ScrollArea, Ui, vec2};
use eventfull_orientation::{
    About, AngleUnit, Axis, AxisDirection, Direction, FormOwned, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn,
};
use eventfull_view::LayoutOwned;
use eventfull_view::icons::{LaneForm, OrientationPart};
use ve_theme::menu::{Group, IconButton, Row};
use ve_theme::props::Segmented;

use super::{LanePicture, NOT_LAID_OUT, TrackMenu, host};
use crate::lane::orientation::{FormKind, LaneOrientation, form_of};
use crate::theme::Theme;
use crate::widget::heads::LaneAction;

/// The button beside Draw as.
pub(super) const ORIENTATION: &str = "Orientation";
/// Why a track of too few numbers is no orientation.
const TOO_FEW: &str = "An orientation takes three angles, the four numbers of a quaternion or the nine of a matrix: this track, with those \
                       beside it, holds fewer.";
/// Why a track of few numbers waits: those beside it are looked for once its menu is open.
const LOOKING: &str = "Looking for more numbers in the tracks beside this one.";
/// Why what a newer version made stays.
const NEWER: &str = "Its convention was made by a newer version, which this one leaves as it is.";
/// Why the numbers' names cannot be taken back.
const BY_NAMES: &str = "The names of its numbers say an orientation by themselves. Line in Draw as shows the numbers.";
/// The height of the list of numbers to pick from, in points.
const LIST_PX: f32 = 280.0;
/// The height of a control, in points.
const CONTROL_PX: f32 = 24.0;
/// What the angles of a mounting off right angles mean.
const ANGLES_ABOUT: &str = "How the sensor is turned in the thing: roll about the nose, then pitch about the left side, plus is nose \
                            down, then yaw about the top, plus is to the left. A pick below puts a right angle in its place.";
/// The parts of a quaternion, in the order of its sources.
const LETTERS: [&str; 4] = ["w", "x", "y", "z"];

/// What a person asked of a track's convention.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::widget) enum ConventionAsked {
    /// Keep this one with the project.
    Keep(TrackOrientationsOwned),
    /// Take the one kept away.
    Drop,
}

/// A choice of a row: its value, its name, what it means, and why it is off.
type Pick<T> = (T, &'static str, String, Option<&'static str>);

/// A row called `name` that picks one of `picks`; the one picked when it is another than `now`.
fn pick<T: PartialEq + Clone>(
    ui: &mut Ui,
    (name, off): (&'static str, Option<&'static str>),
    now: &T,
    picks: impl IntoIterator<Item = Pick<T>>,
) -> Option<T> {
    let mut value = now.clone();
    Row::new(name).disabled_because(off).show(ui, |ui| {
        let mut segments = Segmented::new(&mut value).in_menu().id_salt(name);
        for (of, label, about, why) in picks {
            segments = segments.item_if(of, label, about, why);
        }
        segments.show(ui);
    });
    (value != *now).then_some(value)
}

/// The direction of `d` as a vector; none for one of a newer version.
fn vector(d: AxisDirection) -> Option<[f64; 3]> {
    Some(match d {
        AxisDirection::PlusX => [1.0, 0.0, 0.0],
        AxisDirection::MinusX => [-1.0, 0.0, 0.0],
        AxisDirection::PlusY => [0.0, 1.0, 0.0],
        AxisDirection::MinusY => [0.0, -1.0, 0.0],
        AxisDirection::PlusZ => [0.0, 0.0, 1.0],
        AxisDirection::MinusZ => [0.0, 0.0, -1.0],
        AxisDirection::Unknown(_) => return None,
    })
}

fn sign_name(d: AxisDirection) -> &'static str {
    match d {
        AxisDirection::PlusX => "X",
        AxisDirection::MinusX => "\u{2212}X",
        AxisDirection::PlusY => "Y",
        AxisDirection::MinusY => "\u{2212}Y",
        AxisDirection::PlusZ => "Z",
        AxisDirection::MinusZ => "\u{2212}Z",
        AxisDirection::Unknown(_) => "?",
    }
}

/// Whether two directions lie on one axis.
fn same_axis(a: AxisDirection, b: AxisDirection) -> bool {
    let (Some(a), Some(b)) = (vector(a), vector(b)) else { return false };
    a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>().abs() > 0.5
}

/// Which of the sensor's axes point to the thing's nose and to its top, where they lie along axes.
fn mounted(of: &OrientationOwned) -> (Option<AxisDirection>, Option<AxisDirection>) {
    let to_sensor = of.mounting.unwrap_or(Turn::NONE).back();
    (
        AxisDirection::along(to_sensor.turned([1.0, 0.0, 0.0])),
        AxisDirection::along(to_sensor.turned([0.0, 0.0, 1.0])),
    )
}

/// The angles of a mounting that the rows of [sits] cannot mark, as one of its axes lies between the thing's.
fn angles_between(of: &OrientationOwned) -> Option<String> {
    let mounting = of.mounting?;
    match mounted(of) {
        (Some(_), Some(_)) => None,
        _ => Some(mounting.words()),
    }
}

/// The mounting whose nose and top are these axes of the sensor; none where the two are no pair.
fn mounting(nose: AxisDirection, top: AxisDirection) -> Option<Turn> {
    if (nose, top) == (AxisDirection::PlusX, AxisDirection::PlusZ) {
        return Some(Turn::NONE);
    }
    let is = |m: &Turn| mounted(&with_mounting(*m)) == (Some(nose), Some(top));
    Turn::right_angled().into_iter().find(is)
}

fn with_mounting(m: Turn) -> OrientationOwned {
    let nothing = FormOwned::Matrix { values: Vec::new() };
    OrientationOwned { mounting: Some(m), ..OrientationOwned::of(nothing) }
}

/// What the part `k` of a form is called: `w`, `1st angle`, `row 2, column 3`.
fn part_name(form: &FormOwned, k: usize) -> String {
    match form {
        FormOwned::Quaternion { .. } => LETTERS.get(k).copied().unwrap_or_default().to_owned(),
        FormOwned::Angles { .. } => ["1st angle", "2nd angle", "3rd angle"].get(k).copied().unwrap_or_default().to_owned(),
        _ => format!("row {}, column {}", k / 3 + 1, k % 3 + 1),
    }
}

/// `form` with its sources replaced by `sources`, in the order of [FormOwned::sources].
fn with_sources(form: &FormOwned, sources: &[SourceOwned]) -> Option<FormOwned> {
    match form {
        FormOwned::Angles { first, second, third, about, unit, .. } => Some(FormOwned::Angles {
            first: *first,
            second: *second,
            third: *third,
            about: *about,
            unit: *unit,
            values: sources.to_vec(),
        }),
        _ => form_of(FormKind::of(form)?, sources),
    }
}

/// The name of the number `source` among `parts`.
fn source_name(parts: &[OrientationPart], source: &SourceOwned) -> String {
    match parts.iter().find(|p| p.part.source == *source) {
        Some(p) if !p.part.name.is_empty() => p.part.name.clone(),
        _ => match &source.at {
            eventfull_orientation::PartAtOwned::Channel(c) => format!("channel {}", u64::from(*c) + 1),
            eventfull_orientation::PartAtOwned::Field(path) => path.clone(),
            eventfull_orientation::PartAtOwned::Unknown(_) => "?".to_owned(),
        },
    }
}

impl TrackMenu<'_> {
    /// Why the track's convention cannot be changed here; none where it can.
    fn convention_off(&self) -> Option<&'static str> {
        let Some(turns) = self.turns else { return Some(NOT_LAID_OUT) };
        if self.laid.read_only {
            return Some("The project is open to read only: its tracks keep the convention they have.");
        }
        if turns.in_force().iter().any(OrientationOwned::is_newer) {
            return Some(NEWER);
        }
        let why = if self.offered.is_some() { TOO_FEW } else { LOOKING };
        LaneOrientation::guess(self.parts()).is_none().then_some(why)
    }

    /// The numbers an orientation can be made of: until those beside the track are found, its own.
    fn parts(&self) -> &[OrientationPart] {
        self.offered.or_else(|| self.turns.map(|t| t.parts.as_slice())).unwrap_or_default()
    }

    /// Whether the track draws as an orientation.
    pub(super) fn is_orientation(&self) -> bool {
        self.turns.is_some_and(|t| t.icon.is_some())
    }

    /// Whether the track draws as an orientation or could.
    pub(super) fn may_be_orientation(&self) -> bool {
        self.is_orientation() || self.convention_off().is_none()
    }

    /// The button beside Draw as: the track's numbers as an orientation, or as what they were. A lane that draws no icons yet
    /// draws them from then on, in `layout`.
    pub(super) fn orientation_button(&self, ui: &mut Ui, layout: &mut LayoutOwned) -> Option<ConventionAsked> {
        let turns = self.turns.map(Arc::as_ref);
        let on = self.is_orientation();
        let kept = turns.is_some_and(|t| t.stored.is_some());
        let off = self.convention_off().or_else(|| (on && !kept).then_some(BY_NAMES));
        let button = IconButton::new(LanePicture::TURN.picture(self.theme.colors.accent), ORIENTATION)
            .on(on)
            .tooltip(
                "Orientation: the numbers turn a model, small icons of how the thing stood at regular times. It is said of the track, \
                 for every lane of it, and kept with the project.",
            )
            .disabled_because(off);
        if !ui.add(button).clicked() {
            return None;
        }
        if on {
            return Some(ConventionAsked::Drop);
        }
        let lane = layout.lane_mut(self.track);
        if lane.form == LaneForm::Auto {
            lane.form = LaneForm::Icons;
        }
        LaneOrientation::guess(self.parts()).map(|of| ConventionAsked::Keep(TrackOrientationsOwned::one(of)))
    }

    /// The group that says the convention of a track drawn as an orientation, and changes it. The first of several is changed;
    /// the others stay. The host's `own` entries stand below, also of a track that is no orientation yet. Gives the convention
    /// asked for, and the id of the entry chosen.
    pub(super) fn orientation(&self, ui: &mut Ui, own: &[&LaneAction]) -> (Option<ConventionAsked>, Option<String>) {
        if let Some(fault) = self.turns.and_then(|t| t.fault()) {
            let group = Group::new(ORIENTATION).show(ui, |ui| {
                Row::new("Convention").show(ui, |ui| words(ui, fault));
                host::settings(ui, self.theme, own)
            });
            return (None, group.inner);
        }
        let Some((turns, first)) = self.turns.and_then(|t| Some((t, t.in_force().first()?))) else {
            return (None, orientation_entries(ui, self.theme, own));
        };
        let mut of = first.clone();
        let off = self.convention_off();
        let mut group = Group::new(ORIENTATION);
        if turns.stored.is_none() {
            group = group.note("by its names");
        }
        let shown = group.show(ui, |ui| {
            Row::new("Convention").show(ui, |ui| words(ui, &turns.words().unwrap_or_default()));
            form(ui, off, self.parts(), &mut of);
            numbers(ui, off, self.parts(), &mut of);
            angles(ui, off, &mut of);
            turned(ui, off, &mut of);
            sits(ui, off, &mut of);
            host::settings(ui, self.theme, own)
        });
        if of == *first {
            return (None, shown.inner);
        }
        let mut all = turns.in_force().to_vec();
        if let Some(slot) = all.first_mut() {
            *slot = of;
        }
        (Some(ConventionAsked::Keep(TrackOrientationsOwned { orientations: all })), shown.inner)
    }
}

/// The host's `own` entries as a group of their own, on a lane that says no convention; the id of the one chosen.
pub(super) fn orientation_entries(ui: &mut Ui, theme: &Theme, own: &[&LaneAction]) -> Option<String> {
    if own.is_empty() {
        return None;
    }
    Group::new(ORIENTATION).show(ui, |ui| host::settings(ui, theme, own)).inner
}

/// `text` in a row, cut where it has no room and whole on hover.
fn words(ui: &mut Ui, text: &str) {
    ui.add(Label::new(text).truncate()).on_hover_text(text);
}

/// The row of what the numbers are, and of their order.
fn form(ui: &mut Ui, off: Option<&'static str>, parts: &[OrientationPart], of: &mut OrientationOwned) {
    let sources: Vec<SourceOwned> = parts.iter().map(|p| p.part.source.clone()).collect();
    let Some(kind) = FormKind::of(&of.form) else { return };
    let picks = FormKind::ALL.map(|k| {
        let (label, about) = match k {
            FormKind::Quaternion => ("Quaternion", "Four numbers of length 1: w and x, y, z."),
            FormKind::Angles => ("Angles", "Three turns about axes, one after the other: roll, pitch, yaw."),
            FormKind::Matrix => ("Matrix", "The nine numbers of a rotation matrix."),
        };
        let few = (sources.len() < k.numbers() && k != kind).then_some("The track holds fewer numbers than it takes.");
        (k, label, about.to_owned(), few)
    });
    if let Some(form) = pick(ui, ("Form", off), &kind, picks).and_then(|k| form_of(k, &sources)) {
        of.form = form;
    }
}

/// The rows of the numbers' order, and of which number is which part.
fn numbers(ui: &mut Ui, off: Option<&'static str>, parts: &[OrientationPart], of: &mut OrientationOwned) {
    let now: Vec<SourceOwned> = of.form.sources().into_iter().cloned().collect();
    let place = |s: &SourceOwned| parts.iter().position(|p| p.part.source == *s).unwrap_or(usize::MAX);
    let mut sorted = now.clone();
    sorted.sort_by_key(place);
    let ordered = |order: &[usize]| -> Vec<SourceOwned> { order.iter().filter_map(|k| sorted.get(*k).cloned()).collect() };
    let orders: Vec<Pick<Option<Vec<SourceOwned>>>> = match &of.form {
        FormOwned::Quaternion { .. } => vec![
            (Some(ordered(&[0, 1, 2, 3])), "wxyz", "The numbers in their order are w, x, y, z.".into(), None),
            (
                Some(ordered(&[3, 0, 1, 2])),
                "xyzw",
                "The numbers in their order are x, y, z, w: w comes last.".into(),
                None,
            ),
        ],
        FormOwned::Matrix { .. } => vec![
            (Some(sorted.clone()), "By rows", "The first three numbers are the first row.".into(), None),
            (
                Some(ordered(&[0, 3, 6, 1, 4, 7, 2, 5, 8])),
                "By columns",
                "The first three numbers are the first column.".into(),
                None,
            ),
        ],
        _ => Vec::new(),
    };
    if !orders.is_empty() {
        let held = orders.iter().find(|(o, ..)| o.as_ref() == Some(&now)).and_then(|(o, ..)| o.clone());
        if let Some(form) = pick(ui, ("Order", off), &held, orders).flatten().and_then(|s| with_sources(&of.form, &s)) {
            of.form = form;
            return;
        }
    }
    let names: Vec<String> = now.iter().map(|s| source_name(parts, s)).collect();
    let mut picked = None;
    Row::new("Numbers").disabled_because(off).show(ui, |ui| {
        let size = vec2(ui.available_width(), CONTROL_PX);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.menu_button(egui::RichText::new(names.join(", ")), |ui| {
                crate::theme::compact(ui);
                for (k, name) in names.iter().enumerate() {
                    ui.menu_button(format!("{}: {name}", part_name(&of.form, k)), |ui| {
                        crate::theme::compact(ui);
                        ScrollArea::vertical().max_height(LIST_PX).show(ui, |ui| {
                            for part in parts {
                                let is_it = now.get(k) == Some(&part.part.source);
                                if ui.selectable_label(is_it, source_name(parts, &part.part.source)).clicked() {
                                    picked = Some((k, part.part.source.clone()));
                                }
                            }
                        });
                    });
                }
            })
            .response
            .on_hover_text("Which number of the track is which part: click to pick each.");
        });
    });
    if let Some((k, source)) = picked {
        let mut sources = now;
        // the part that had it takes what this one had: no number stands twice
        let had = sources.get(k).cloned();
        if let (Some(twin), Some(had)) = (sources.iter().position(|s| *s == source), had)
            && let Some(slot) = sources.get_mut(twin)
        {
            *slot = had;
        }
        if let Some(slot) = sources.get_mut(k) {
            *slot = source;
        }
        if let Some(form) = with_sources(&of.form, &sources) {
            of.form = form;
        }
    }
}

/// The rows of three angles: about which axes, those that stay or the turned ones, and their unit.
fn angles(ui: &mut Ui, off: Option<&'static str>, of: &mut OrientationOwned) {
    let FormOwned::Angles { first, second, third, about, unit, .. } = &mut of.form else {
        return;
    };
    let rows = [("1st about", *first), ("2nd about", *second), ("3rd about", *third)];
    for (k, (name, now)) in rows.into_iter().enumerate() {
        let beside = [k.checked_sub(1), Some(k + 1)].into_iter().flatten().filter_map(|n| rows.get(n)).map(|(_, a)| *a);
        let beside: Vec<Axis> = beside.collect();
        let picks = [Axis::X, Axis::Y, Axis::Z].map(|a| {
            let why = beside
                .contains(&a)
                .then_some("The turn before or after it is about this axis: the two would be one turn.");
            (a, a.name(), format!("The angle turns about {}.", a.name()), why)
        });
        if let Some(axis) = pick(ui, (name, off), &now, picks) {
            match k {
                0 => *first = axis,
                1 => *second = axis,
                _ => *third = axis,
            }
        }
    }
    let picks = vec![
        (
            About::Fixed,
            "Fixed axes",
            "Each angle turns about an axis that stays: roll, pitch, yaw of most sensors.".to_owned(),
            None,
        ),
        (
            About::Turning,
            "Turning axes",
            "Each angle turns about an axis that the turns before it have turned.".to_owned(),
            None,
        ),
    ];
    if let Some(picked) = pick(ui, ("Axes", off), about, picks) {
        *about = picked;
    }
    let picks = vec![
        (None, "Own", "As the track's unit says; radians where it says none.".to_owned(), None),
        (Some(AngleUnit::Radians), "rad", "Radians, whatever the track says.".to_owned(), None),
        (Some(AngleUnit::Degrees), "\u{b0}", "Degrees, whatever the track says.".to_owned(), None),
        (Some(AngleUnit::Turns), "turns", "Whole turns, whatever the track says.".to_owned(), None),
    ];
    if let Some(picked) = pick(ui, ("Unit", off), unit, picks) {
        *unit = picked;
    }
}

/// The rows of which way the numbers turn, and of the world's axis that points up.
fn turned(ui: &mut Ui, off: Option<&'static str>, of: &mut OrientationOwned) {
    let picks = vec![
        (
            Direction::BodyToWorld,
            "Body to world",
            "The turn takes a direction of the thing to the world's: the usual one.".to_owned(),
            None,
        ),
        (
            Direction::WorldToBody,
            "World to body",
            "The turn takes a direction of the world to the thing's: the way back.".to_owned(),
            None,
        ),
    ];
    if let Some(picked) = pick(ui, ("Turns", off), &of.direction, picks) {
        of.direction = picked;
    }
    let picks = AxisDirection::ALL.map(|d| {
        let about = format!("{} in the world: which way it heads about that axis is not judged.", d.up_name());
        (d, sign_name(d), about, None)
    });
    if let Some(picked) = pick(ui, ("World up", off), &of.up, picks) {
        of.up = picked;
    }
}

/// The rows of how the sensor sits in the thing: which of its axes points to the nose, and which to the top. Its angles stand
/// above them where it sits at no right angle, as no pick is marked then.
fn sits(ui: &mut Ui, off: Option<&'static str>, of: &mut OrientationOwned) {
    if let Some(angles) = angles_between(of) {
        Row::new("Mounting").show(ui, |ui| ui.add(Label::new(&angles).truncate()).on_hover_text(format!("{angles}\n{ANGLES_ABOUT}")));
    }
    let (nose, top) = mounted(of);
    let picks =
        AxisDirection::ALL.map(|d| (Some(d), sign_name(d), format!("The sensor's {} points to the thing's nose.", sign_name(d)), None));
    if let Some(picked) = pick(ui, ("To nose", off), &nose, picks).flatten() {
        // a top along the new nose's axis gives way to the first that can be one
        let mut tops = top.into_iter().chain(AxisDirection::ALL).filter(|t| !same_axis(*t, picked));
        if let Some(m) = tops.find_map(|t| mounting(picked, t)) {
            of.mounting = Some(m).filter(|m| *m != Turn::NONE);
        }
    }
    let picks = AxisDirection::ALL.map(|d| {
        let why = nose.filter(|n| same_axis(*n, d)).map(|_| "The sensor's axis to the nose lies along it.");
        (Some(d), sign_name(d), format!("The sensor's {} points to the thing's top.", sign_name(d)), why)
    });
    if let Some(picked) = pick(ui, ("To top", off), &top, picks).flatten()
        && let Some(m) = mounting(nose.unwrap_or(AxisDirection::PlusX), picked)
    {
        of.mounting = Some(m).filter(|m| *m != Turn::NONE);
    }
}

#[cfg(test)]
mod tests {
    use eventfull_orientation::AngleOrder;

    use super::*;

    #[test]
    fn only_a_mounting_off_right_angles_is_told_by_its_angles() {
        for m in Turn::right_angled() {
            assert_eq!(angles_between(&with_mounting(m)), None, "{m:?}: its rows are marked");
        }
        let turn = |degrees: [f64; 3]| Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, degrees.map(f64::to_radians));
        assert_eq!(
            angles_between(&with_mounting(turn([0.0, 0.0, 90.01]))),
            None,
            "measured, and as good as a right angle"
        );
        let told = |degrees| angles_between(&with_mounting(turn(degrees))).expect("told");
        assert_eq!(told([10.0, -5.0, 30.0]), "roll 10.0\u{b0}, pitch \u{2212}5.0\u{b0}, yaw 30.0\u{b0}");
        assert_eq!(
            told([0.0, 0.0, 30.0]),
            "roll 0.0\u{b0}, pitch 0.0\u{b0}, yaw 30.0\u{b0}",
            "its top is marked, its nose not"
        );
    }

    #[test]
    fn each_pair_of_nose_and_top_is_one_mounting() {
        let mut pairs = 0;
        for nose in AxisDirection::ALL {
            for top in AxisDirection::ALL {
                let found = mounting(nose, top);
                assert_eq!(found.is_some(), !same_axis(nose, top), "{nose:?} {top:?}");
                if let Some(m) = found {
                    assert_eq!(mounted(&with_mounting(m)), (Some(nose), Some(top)));
                    pairs += 1;
                }
            }
        }
        assert_eq!(pairs, 24);
    }
}
