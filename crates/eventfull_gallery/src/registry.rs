//! The page registry: every page submits a [PageEntry], the gallery lists them.

use egui::Ui;

use crate::Globals;

/// One page of the gallery: a live view of one UI element.
pub trait Page {
    /// Draws the page into `ui`, honouring the switches in `g`. The theme's fonts are bound when it is called.
    fn ui(&mut self, ui: &mut Ui, g: &Globals);
}

/// A page's registration: its name in the list, the group it is listed under, and how to make it.
///
/// ```ignore
/// inventory::submit! { PageEntry { name: "Ruler", group: "Elements", make: || Box::new(RulerPage::default()) } }
/// ```
pub struct PageEntry {
    /// The page's name in the list, unique among pages; the settings remember the chosen page by it.
    pub name: &'static str,
    /// The heading the page is listed under.
    pub group: &'static str,
    /// Makes the page the first time it is shown; it then lives as long as the gallery.
    pub make: fn() -> Box<dyn Page>,
}

inventory::collect!(PageEntry);

/// Every registered page, by group, then by name.
pub fn entries() -> Vec<&'static PageEntry> {
    let mut all: Vec<&'static PageEntry> = inventory::iter::<PageEntry>.into_iter().collect();
    all.sort_by_key(|e| (e.group, e.name));
    all
}
