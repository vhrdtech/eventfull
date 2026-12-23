//! The Overview section: the track in one picture, three numbers and a line per section, as the window behind the i
//! button draws them, over the page's width. A line, or the picture, opens its section in this window.

use egui::Ui;
use eventfull_view::inspect::section::Section;

use super::parts;
use super::read::Reading;
use super::section::{InspectorAsk, InspectorSection, SectionCx};
use crate::kept::Kept;
use crate::widget::info_card::{self, Of, Place};
use crate::widget::info_read::{InfoReader, PICTURE_PX};

/// The picture's height on the page, in points.
const PICTURE_HIGH_PX: f32 = 120.0;

/// The track in short.
#[derive(Debug, Default)]
pub(super) struct OverviewSection {
    reader: InfoReader,
    /// A heat map's texture.
    kept: Kept,
}

impl InspectorSection for OverviewSection {
    fn section(&self) -> Section {
        Section::Overview
    }

    fn fact(&self, _cx: &SectionCx<'_>) -> Option<String> {
        self.reader.info().map(|i| i.overview.fact(Section::Overview).to_owned())
    }

    fn is_reading(&self) -> bool {
        self.reader.is_reading()
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        // a page narrower than the info window scrolls
        let wide = ui.available_width().floor().max(PICTURE_PX.0);
        let info = match self.reader.get(ui.ctx(), cx.lane, &cx.from, (wide, PICTURE_HIGH_PX)) {
            Reading::Ready(info) => info,
            Reading::Failed(why) => {
                parts::heading(ui, cx.theme, Section::Overview.name(), "");
                parts::trouble(ui, cx.theme, why);
                return None;
            }
            Reading::Waiting => {
                parts::heading(ui, cx.theme, Section::Overview.name(), "");
                parts::quiet(ui, cx.theme, "Reading the track's summaries.");
                return None;
            }
        };
        let note = cx.notes.and_then(|n| n(cx.facts));
        let of = Of {
            track: cx.lane,
            shape: cx.facts.kind,
            origin: &cx.facts.origin,
            hue: cx.hue,
            kept: &self.kept,
            place: Place::Inspector,
        };
        // the painter sets spacings of its own
        let to = ui.scope(|ui| {
            ui.set_width(wide);
            info_card::show(ui, cx.theme, &of, info, note.as_ref())
        });
        to.inner.map(|section| InspectorAsk::Open(cx.lane, section))
    }
}
