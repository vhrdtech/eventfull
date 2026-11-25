//! The page registry: every page submits a [PageEntry], the gallery lists them.

use egui::Ui;

use crate::Globals;

/// One page of the gallery: a live view of one UI element.
pub trait Page {
    /// Draws the page into `ui`, honouring the switches in `g`. The theme's fonts are bound when it is called.
    fn ui(&mut self, ui: &mut Ui, g: &Globals);

    /// What the page's last [Page::ui] did, for the self-performance tracks; the default, nothing to tell.
    fn report(&self) -> FrameReport {
        FrameReport::default()
    }

    /// The self-performance run as it is before this frame's [Page::ui]; None while the switch is off. The default
    /// shows none of it.
    fn self_perf(&mut self, _run: Option<&PerfRun>) {}
}

/// What a page did in a frame, as the self-performance tracks take it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameReport {
    /// Bytes the page's chunk caches hold.
    pub caches_bytes: u64,
    /// Bytes its kept group sums hold.
    pub group_sums_bytes: u64,
    /// Items it wrote since its last frame.
    pub ingested_items: u64,
    /// Nanoseconds its lanes spent in layout.
    pub layout_ns: u64,
    /// Its slowest lane and the nanoseconds it took.
    pub slowest_lane: Option<(&'static str, u64)>,
}

/// The self-performance run while it records: its chain in memory, the recorder's tracks in it, and what the
/// recorder counted.
#[derive(Debug, Clone)]
pub struct PerfRun {
    /// The run: a new one each time the switch goes on.
    pub run: eventfull_core::RunId,
    /// Its chain in memory, as a reader in the process reads it.
    pub chain: eventfull_store::MemoryChain,
    /// The recorder's tracks in it.
    pub tracks: eventfull_selfperf::Tracks,
    /// What the recorder counted: a reader reads on when its flushes move.
    pub counts: eventfull_selfperf::Counts,
}

impl PerfRun {
    /// A reader of the run's tracks in its memory project, read by the run as owner.
    pub fn reader(&self) -> Result<eventfull_store::ChainReader<eventfull_store::MemoryChain>, eventfull_store::StoreError> {
        let owner = eventfull_store::TrackOwner::Of(self.run.to_tape());
        eventfull_store::ChainReader::open_as(self.chain.clone(), eventfull_store::ReadMode::Prefix, owner)
    }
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
