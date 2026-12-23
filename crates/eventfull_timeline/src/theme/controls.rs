//! The look of the segmented controls and the transport ([ve_theme::segments], [ve_theme::transport]) in this theme's
//! colours.

use egui::FontFamily;
use ve_theme::segments::SegmentLook;
use ve_theme::transport::TransportColors;

use super::{FAMILY_MONO, FAMILY_SANS, Mode, Theme};

impl Theme {
    /// The colours and fonts of a segmented control drawn on this theme's surfaces.
    pub fn segment_look(&self) -> SegmentLook {
        let c = &self.colors;
        let hover = match self.mode {
            Mode::Dark => c.line,
            Mode::Light => c.grid,
        };
        SegmentLook {
            well: c.raised,
            hover,
            press: c.ink4,
            line: c.line,
            edge: c.ink4,
            ink: c.ink,
            ink_act: c.ink2,
            ink_rest: c.ink3,
            ink_off: c.ink4,
            accent: c.accent,
            focus: c.ink2,
            wash: c.wash,
            text: FontFamily::Name(FAMILY_SANS.into()),
            digits: FontFamily::Name(FAMILY_MONO.into()),
        }
    }

    /// The transport's colours: green plays, red records, blue loops.
    pub fn transport_colors(&self) -> TransportColors {
        TransportColors::new(self.mode == Mode::Dark)
    }
}
