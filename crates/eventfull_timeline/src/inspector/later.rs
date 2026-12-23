//! A section that is not built yet: its place in the rail, and one line that says what will stand there.

use egui::Ui;
use eventfull_view::inspect::section::Section;

use super::parts;
use super::section::{InspectorAsk, InspectorSection, SectionCx};

/// The place of a section to come.
#[derive(Debug)]
pub(super) struct Later(pub(super) Section);

impl InspectorSection for Later {
    fn section(&self) -> Section {
        self.0
    }

    fn fact(&self, _cx: &SectionCx<'_>) -> Option<String> {
        None
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        parts::heading(ui, cx.theme, self.0.name(), "");
        parts::quiet(ui, cx.theme, to_come(self.0));
        None
    }
}

/// What `section` will show.
fn to_come(section: Section) -> &'static str {
    match section {
        Section::Overview => "To come: the track in one picture and a few lines.",
        Section::Contents => "To come: the values along time, and how each field spreads.",
        Section::Type => "To come: the type of the items, and its definition as the file keeps it.",
        Section::Storage => "To come: the chunks in the file, and the bytes of each column.",
        Section::MadeFrom => "To come: the producer with its settings, the inputs, and the tracks made from this one.",
        Section::Time => "To come: the clock, the stretches covered, and the holes between them.",
    }
}
