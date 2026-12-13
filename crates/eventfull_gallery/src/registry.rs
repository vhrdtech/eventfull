//! The page registry: every page submits a [PageEntry], the gallery lists them.

use std::time::Duration;

use egui::Ui;
use exact_units::Nanos;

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

    /// Whether the page shows all its background work done, after waiting up to `timeout` for the work in flight;
    /// the default, a page with none.
    fn settle(&self, _timeout: Duration) -> bool {
        true
    }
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
    /// The time its lanes spent in layout.
    pub layout: Nanos<u64>,
    /// Its slowest lane and the time it took.
    pub slowest_lane: Option<(&'static str, Nanos<u64>)>,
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

/// A page's story: what a reader new to eventfull reads above the element, in four short paragraphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Story {
    /// The problem, as a concrete situation.
    pub problem: &'static str,
    /// What the page sets up.
    pub setup: &'static str,
    /// What to look at or try: one or two interactions.
    pub try_it: &'static str,
    /// How the element solves the problem.
    pub solution: &'static str,
}

impl Story {
    /// Its paragraphs with their lead words, in reading order.
    pub fn paragraphs(&self) -> [(&'static str, &'static str); 4] {
        [
            ("The problem", self.problem),
            ("On this page", self.setup),
            ("Try", self.try_it),
            ("How it is solved", self.solution),
        ]
    }

    /// Whether every paragraph has text.
    pub fn is_told(&self) -> bool {
        self.paragraphs().iter().all(|(_, text)| !text.trim().is_empty())
    }
}

/// A page's registration: where it is listed, its story, and how to make it.
///
/// The list nests group, element, then the element's pages; `order` sorts all three: a group comes where its first
/// page does, an element too, so one number per page sets the whole list.
///
/// ```ignore
/// inventory::submit! {
///     PageEntry {
///         name: "Wall time alone",
///         group: "Elements",
///         element: "Ruler",
///         order: 100,
///         story: Story { problem: "...", setup: "...", try_it: "...", solution: "..." },
///         make: || Box::new(RulerPage::new(Pick::rung(1))),
///     }
/// }
/// ```
pub struct PageEntry {
    /// The page's title in the list and over its story, unique among pages; the settings remember the chosen page by it.
    pub name: &'static str,
    /// The heading the page is listed under.
    pub group: &'static str,
    /// The element it shows, which nests its pages in the list; a page alone under its element is listed by its name.
    pub element: &'static str,
    /// Its place in the list, simplest first within its element; unique among pages.
    pub order: u16,
    /// What the page shows and why, above the element.
    pub story: Story,
    /// Makes the page the first time it is shown; it then lives as long as the gallery.
    pub make: fn() -> Box<dyn Page>,
}

inventory::collect!(PageEntry);

/// Every registered page in list order: by [PageEntry::order], groups and elements kept together where their first
/// page comes.
pub fn entries() -> Vec<&'static PageEntry> {
    let all: Vec<&'static PageEntry> = inventory::iter::<PageEntry>.into_iter().collect();
    let first = |key: fn(&PageEntry) -> &'static str, of: &'static str| {
        all.iter().filter(|e| key(e) == of).map(|e| e.order).min().unwrap_or(u16::MAX)
    };
    let mut keyed: Vec<_> = all
        .iter()
        .map(|e| {
            (
                (first(|x| x.group, e.group), e.group, first(|x| x.element, e.element), e.element, e.order, e.name),
                *e,
            )
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed.into_iter().map(|(_, e)| e).collect()
}
