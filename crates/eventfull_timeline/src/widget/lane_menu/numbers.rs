//! Numbers in a lane's menu: how the lane writes its values.
//!
//! - Digits (TL-45): how many significant digits, picked on a value of the lane; the default drops the choice.
//! - Count over (TL-45): where a series lane counts them, over its range's span or at its larger bound.
//! - Width (TL-157): as wide as each value needs, or fixed.
//! - At cursor (TRK-2): what it writes between two samples: the last held, the line between them, or both.

use egui::Ui;
use eventfull_view::LayoutOwned;
use eventfull_view::series::{CursorReadout, Digits, DigitsFrom, NumberWidth, Padding};
use ve_theme::menu::{DigitsPicker, Group, Row};
use ve_theme::props::Segmented;

use super::{LanePicture, Setting, TrackMenu, choice, choose};

/// The digits' sample where the lane shows no value to take.
const SAMPLE: f64 = std::f64::consts::PI;
/// The sizes of a value, as powers of ten, that write [Digits::MAX] digits without an exponent in the sample's room.
const SAMPLE_POWERS: std::ops::RangeInclusive<i32> = -3..=9;

impl TrackMenu<'_> {
    /// The rows of `settings`, those of Numbers a lane of this kind has.
    pub(super) fn numbers(&self, ui: &mut Ui, settings: &[Setting], layout: &mut LayoutOwned) {
        if settings.is_empty() {
            return;
        }
        Group::new("Numbers").show(ui, |ui| {
            for &setting in settings {
                let row = Row::new(setting.name()).disabled_because(self.off(setting, layout));
                row.show(ui, |ui| match setting {
                    Setting::Digits => self.digits(ui, layout),
                    Setting::DigitsFrom => self.digits_from(ui, layout),
                    Setting::NumberWidth => self.number_width(ui, layout),
                    _ => self.readout(ui, layout),
                });
            }
        });
    }

    fn digits(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let now = layout.lane(self.track).map_or(Digits::DEFAULT, |d| d.digits());
        let mut n = usize::from(now.get());
        let tip = format!(
            "{} significant digits on the lane, {} at the cursor and in tooltips. Click a digit to end there. {} is the default.",
            now.get(),
            now.readout(),
            Digits::DEFAULT.get()
        );
        let picker = DigitsPicker::new("Value digits", &mut n, sample(self.laid.value))
            .range(usize::from(Digits::MIN)..=usize::from(Digits::MAX))
            .tooltip(tip);
        if ui.add(picker).changed()
            && let Some(digits) = u8::try_from(n).ok().and_then(Digits::new)
        {
            layout.lane_mut(self.track).set_digits((digits != Digits::DEFAULT).then_some(digits));
        }
    }

    fn digits_from(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let now = layout.lane(self.track).map_or(DigitsFrom::Span, |d| d.digits_from);
        let mut pick = now;
        Segmented::new(&mut pick)
            .in_menu()
            .digits()
            .item(
                DigitsFrom::Span,
                "span 1000.100",
                "Over the range's span, where that writes more decimals than its larger bound: on 1000.1 to 1000.3, three \
                 digits write 1000.100. The default.",
            )
            .item(
                DigitsFrom::Bound,
                "bound 1000",
                "At the range's larger bound only: on 1000.1 to 1000.3, three digits write 1000.",
            )
            .show(ui);
        if pick != now {
            layout.lane_mut(self.track).digits_from = pick;
        }
    }

    fn number_width(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let now = layout.lane(self.track).map_or(NumberWidth::Natural, |d| d.width);
        let mut pick = now;
        Segmented::new(&mut pick)
            .in_menu()
            .digits()
            .item(NumberWidth::Natural, "7.5", "Natural: as wide as each value needs. The default.")
            .item(
                NumberWidth::Fixed { padding: Padding::FigureSpace },
                "\u{b7}\u{b7}7.5",
                "Fixed, spaces: as wide as the range's bound needs, with a slot for the sign, so digits keep their place as \
                 the value changes.",
            )
            .item(
                NumberWidth::Fixed { padding: Padding::Zeros },
                "007.5",
                "Fixed, zeros: as wide as the range's bound needs, with a slot for the sign, unused digits as zeros.",
            )
            .show(ui);
        if pick != now {
            layout.lane_mut(self.track).width = pick;
        }
    }

    fn readout(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let choices = vec![
            choice(
                CursorReadout::Held,
                Some(LanePicture::CURSOR_HELD),
                "",
                "Held: the last sample at or before the cursor, its dot ringed where dots show and its age beside it. The \
                 default.",
            ),
            choice(
                CursorReadout::Interpolated,
                Some(LanePicture::CURSOR_BETWEEN),
                "",
                "Interpolated: the line between the two samples at the cursor; bits hold.",
            ),
            choice(
                CursorReadout::Neighbours,
                Some(LanePicture::CURSOR_BOTH),
                "",
                "Neighbours: both samples, the one before and the one after the cursor.",
            ),
        ];
        let now = layout.lane(self.track).map_or(CursorReadout::Held, |d| d.cursor_readout);
        if let Some(readout) = choose(ui, self.theme, &now, choices) {
            layout.lane_mut(self.track).cursor_readout = readout;
        }
    }
}

/// `value` with as many digits as a lane may write, else [SAMPLE] where it has none to show.
fn sample(value: Option<f64>) -> String {
    let power = |v: f64| v.abs().log10().floor() as i32;
    let v = value.filter(|v| v.is_finite() && *v != 0.0 && SAMPLE_POWERS.contains(&power(*v))).unwrap_or(SAMPLE);
    let decimals = i32::from(Digits::MAX) - 1 - power(v);
    format!("{v:.*}", usize::try_from(decimals).unwrap_or(0))
}
