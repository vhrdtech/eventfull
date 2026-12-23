//! The Storage section (TL-349): the file read like a page, the chunks along time, a grid's over its axis, how each part
//! packs, and what the other tracks take beside this one.
//!
//! [`StorageReader`] reads it off the UI's thread, once a second at most. A chunk under the
//! pointer is brought out in the file and along time; a click on it moves the cursor to its start.

mod figure;
mod file;
mod pack;
mod time;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::Ui;
use eventfull_core::RunId;
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_view::inspect::contents::TimeSpan;
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::storage::{FileUse, Owner, Part, STRIPS_SHOWN, Storage, StorageAsk, StorageReader};
use ww_tape::chunk::ColumnKind;

use self::figure::{Pen, Pointed, counted};
use self::time::{BoxState, Shades};
use super::parts::{heading, quiet, trouble};
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx};

/// The least time between two reads of one track.
const REREAD: Duration = Duration::from_secs(1);
/// The least width of the page for its two tables side by side.
const SIDE_BY_SIDE_PX: f32 = 760.0;
/// Between them.
const TABLES_APART_PX: f32 = 32.0;
/// The part of the page the first of them takes.
const PACK_PART: f32 = 0.58;
/// Lines of damage shown before the others fold.
const DAMAGE_SHOWN: usize = 3;

/// What a [`Storage`] was read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    lane: LaneTrack,
    run: RunId,
    every_run: bool,
    /// Counts the reads asked for as the store changed.
    turn: u64,
}

/// What was read, with what the figures ask of the whole of it each frame.
#[derive(Debug)]
struct Page {
    storage: Storage,
    /// What the file's bytes are used for, each use once.
    uses: Vec<FileUse>,
    states: Vec<BoxState>,
    shades: Option<Shades>,
    /// From the first tick of the strips to the last.
    extent: Option<(i64, i64)>,
    /// The bytes of the highest box of any strip.
    most: u64,
    /// The same as [`Self::extent`], for the axis.
    time: Option<TimeSpan>,
    /// The time a grid's map spans.
    tiles_time: Option<TimeSpan>,
}

impl Page {
    fn new(storage: Storage) -> Self {
        let mut uses = storage.file.cells.clone();
        // a chunk that does not read is drawn so over its cells
        uses.extend(storage.file.chunks.iter().find(|c| c.damaged > 0).map(|_| FileUse::Damaged));
        uses.sort_unstable();
        uses.dedup();
        let span = |(first, end)| Some(TimeSpan::new(storage.clock.as_ref()?, first, end));
        let extent = storage.extent();
        let boxes = storage.strips.iter().flat_map(|s| &s.boxes);
        Self {
            uses,
            extent,
            most: boxes.map(|b| b.bytes).max().unwrap_or(1).max(1),
            time: extent.and_then(span),
            tiles_time: storage.tiles.as_ref().and_then(|t| span(t.ticks)),
            states: time::states(&storage),
            shades: storage.tiles.as_ref().map(Shades::of),
            storage,
        }
    }

    /// Whether everything looked at is there and reads: no damage in the file, no run that failed, nothing gone.
    fn is_whole(&self) -> bool {
        let s = &self.storage;
        let bad = [BoxState::Damaged, BoxState::Evicted, BoxState::Pruned];
        s.damage.is_empty()
            && !self.uses.contains(&FileUse::Damaged)
            && !s.owners.iter().any(|o| o.owner == Owner::Damaged)
            && !s.strips.iter().any(|s| s.failed.is_some())
            && !self.states.iter().any(|s| bad.contains(s))
    }
}

/// What a person opened on the page.
#[derive(Debug, Default)]
struct Opened {
    every_run: bool,
    owners: bool,
    damage: bool,
}

/// The Storage section of one window.
#[derive(Debug, Default)]
pub(super) struct StorageSection {
    read: Reader<Key, Page>,
    /// Reads on where it stopped; held by the thread that reads.
    reader: Arc<Mutex<Option<StorageReader>>>,
    opened: Opened,
    /// The chunk under the pointer in the last frame.
    lit: Option<usize>,
    /// When the last read was on its way, and for which version of the tracks.
    asked: Option<(f64, u64)>,
    turn: u64,
    /// The run the last read was for.
    run: Option<RunId>,
    /// Ends the reads on their way once set: a long file takes a while, and nobody waits for it any more.
    stop: Arc<AtomicBool>,
}

impl Drop for StorageSection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl StorageSection {
    /// Ends a read on its way, if there is one; the next one goes on from where it was.
    fn stop(&mut self) {
        if self.read.is_reading() {
            self.stop.store(true, Ordering::Relaxed);
            self.stop = Arc::default();
            self.read = Reader::default();
            self.asked = None;
        }
    }

    /// Asks for the storage of the track of `cx`, again when the store may have changed.
    fn ask(&mut self, ui: &Ui, cx: &SectionCx<'_>) {
        if self.run.replace(cx.run) != Some(cx.run) {
            self.stop();
        }
        let (now, version) = (ui.input(|i| i.time), cx.tracks.version());
        let live = cx.facts.live && cx.run == cx.facts.run;
        if let Some((at, _)) = self.asked.as_mut().filter(|_| self.read.is_reading()) {
            // counted from the end of a read, or one longer than that would follow another without end
            *at = now;
        }
        match self.asked {
            Some((at, v)) if now - at < REREAD.as_secs_f64() => {
                // what other reads found of the chunks shows in the next frame drawn after that; new data asks for one
                if live || v != version {
                    let since = Duration::from_secs_f64((now - at).max(0.0));
                    ui.ctx().request_repaint_after(REREAD.saturating_sub(since));
                }
            }
            _ => {
                self.asked = Some((now, version));
                self.turn += 1;
                if live {
                    ui.ctx().request_repaint_after(REREAD);
                }
            }
        }
        let every_run = self.opened.every_run;
        let key = Key { lane: cx.lane, run: cx.run, every_run, turn: self.turn };
        let ask = StorageAsk { lane: cx.lane, run: cx.run, every_run };
        let (store, tracks, reader) = (Arc::clone(cx.store), Arc::clone(cx.tracks), Arc::clone(&self.reader));
        let stop = Arc::clone(&self.stop);
        self.read.get(ui.ctx(), key, move || {
            let mut held = reader.lock().unwrap_or_else(|broken| {
                // a read that panicked may have left it half read
                let mut held = broken.into_inner();
                *held = None;
                reader.clear_poison();
                held
            });
            let read = held.get_or_insert_with(|| StorageReader::new(&store)).read(&store, &tracks, ask, &stop);
            // one stopped has no one left to hear it
            read.map_err(|e| e.to_string())?.map(Page::new).ok_or_else(|| "the read was stopped".to_owned())
        });
    }
}

impl InspectorSection for StorageSection {
    fn section(&self) -> Section {
        Section::Storage
    }

    fn fact(&self, cx: &SectionCx<'_>) -> Option<String> {
        Some(cx.info.ready()?.overview.fact(Section::Storage).to_owned())
    }

    fn is_reading(&self) -> bool {
        self.read.is_reading()
    }

    fn rest(&mut self) {
        self.stop();
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        self.ask(ui, cx);
        let page = match self.read.reading() {
            Reading::Ready(page) => page,
            Reading::Waiting => {
                heading(ui, cx.theme, Section::Storage.name(), "");
                quiet(ui, cx.theme, "Reading where the bytes of this track are.");
                return None;
            }
            Reading::Failed(why) => {
                heading(ui, cx.theme, Section::Storage.name(), "");
                trouble(ui, cx.theme, why);
                return None;
            }
        };
        let s = &page.storage;
        let pen = Pen {
            theme: cx.theme,
            colour: cx.colour,
            clock: s.clock.as_ref(),
            item: s.item,
        };
        let name = cx.facts.label.as_str();
        let mut pointed = Pointed::default();
        if s.file.bytes > 0 {
            pointed = pointed.or(file::show(ui, &pen, page, (name, self.lit)));
        }
        pointed = pointed.or(time::show(ui, &pen, page, self.lit));
        older_runs(ui, &pen, s, &mut self.opened.every_run);
        if let Some(tiles) = s.tiles.as_ref().zip(page.shades) {
            pointed = pointed.or(time::tiles(ui, &pen, tiles, (&s.file, page.tiles_time.as_ref())));
        }
        tables(ui, &pen, s, (name, &mut self.opened.owners));
        foot(ui, &pen, page, &mut self.opened.damage);
        if pointed.chunk != self.lit {
            // the other figure brings it out in the next frame
            self.lit = pointed.chunk;
            ui.ctx().request_repaint();
        }
        let clock = s.clock.as_ref().map_or(cx.facts.clock, eventfull_time::Clock::key);
        pointed.cursor.map(|tick| InspectorAsk::Cursor { clock, tick: Tick(tick) })
    }
}

/// The line that opens the strips of the older runs.
fn older_runs(ui: &mut Ui, pen: &Pen<'_>, s: &Storage, every_run: &mut bool) {
    let text = if s.older.is_empty() {
        format!("the runs before the newest {STRIPS_SHOWN}")
    } else {
        counted(s.older.len() as u64, "older run")
    };
    if (*every_run || !s.older.is_empty()) && figure::fold(ui, pen.theme, *every_run, &text) {
        *every_run = !*every_run;
        ui.ctx().request_repaint();
    }
}

/// How the parts pack and what the others take, side by side where there is room.
fn tables(ui: &mut Ui, pen: &Pen<'_>, s: &Storage, (name, owners): (&str, &mut bool)) {
    let room = ui.available_width();
    if room < SIDE_BY_SIDE_PX {
        pack::parts_table(ui, pen, s);
        pack::owners_table(ui, pen, s, (name, owners));
        return;
    }
    ui.add_space(super::parts::HEADING_ABOVE_PX);
    let first = ((room - TABLES_APART_PX) * PACK_PART).floor();
    let down = egui::Layout::top_down(egui::Align::Min);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(egui::vec2(first, 0.0), down, |ui| {
            ui.set_width(first);
            pack::parts_table(ui, pen, s);
        });
        ui.add_space(TABLES_APART_PX);
        let second = room - first - TABLES_APART_PX;
        ui.allocate_ui_with_layout(egui::vec2(second, 0.0), down, |ui| {
            ui.set_width(second);
            pack::owners_table(ui, pen, s, (name, owners));
        });
    });
}

/// What the figures cannot say: what is missing, what is wrong, and why.
fn foot(ui: &mut Ui, pen: &Pen<'_>, page: &Page, all: &mut bool) {
    let s = &page.storage;
    let has = |state| page.states.contains(&state);
    let mut lines = Vec::new();
    if s.file.chunk_count == 0 {
        lines.push("No chunk of this track is written yet.");
    }
    if s.parts.iter().any(|p| p.part == Part::Column(ColumnKind::Payloads)) {
        lines.push("Bytes of one field: not known, the fields of an item are packed together.");
    }
    if has(BoxState::Unread) {
        lines.push("Unread: no read has checked these chunks yet.");
    }
    if s.file.chunk_count > 0 && page.is_whole() {
        lines.push("Nothing found damaged, evicted or pruned.");
    }
    if !lines.is_empty() {
        quiet(ui, pen.theme, &lines.join(" "));
    }
    let shown = if *all { s.damage.len() } else { DAMAGE_SHOWN };
    for line in s.damage.iter().take(shown) {
        trouble(ui, pen.theme, line);
    }
    if let Some(more) = s.damage.len().checked_sub(DAMAGE_SHOWN).filter(|n| *n > 0) {
        let text = format!("{} found damaged", counted(more as u64, "other place"));
        if figure::fold(ui, pen.theme, *all, &text) {
            *all = !*all;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use eventfull_core::TrackId;
    use eventfull_view::inspect::storage::{FileChunk, FilePicture, TimeStrip};

    use super::*;

    const RUN: RunId = RunId { record: [0; 16], nonce: 0 };

    /// One chunk and nothing else, all of it well.
    fn storage() -> Storage {
        let chunk = FileChunk {
            number: 1,
            chunks: 1,
            blocks: 1,
            place: 0..100,
            bytes: 100,
            items: 0..8,
            ticks: (0, 7),
            damaged: 0,
        };
        Storage {
            clock: None,
            run: RUN,
            item: "item",
            in_memory: false,
            own_file: true,
            file: FilePicture {
                bytes: 100,
                cell_bytes: 100,
                cells: vec![FileUse::Chunks],
                chunks: vec![chunk],
                chunk_count: 1,
            },
            levels: Vec::new(),
            strips: Vec::new(),
            older: Vec::new(),
            tiles: None,
            parts: Vec::new(),
            owners: Vec::new(),
            damage: Vec::new(),
        }
    }

    /// A chunk only a read found damaged has its sign in the file's legend, and nothing says that all is well.
    #[test]
    fn a_page_is_whole_only_without_damage_anywhere() {
        let page = Page::new(storage());
        assert!(page.is_whole());
        assert_eq!(page.uses, [FileUse::Chunks]);

        let mut read_bad = storage();
        read_bad.file.chunks.iter_mut().for_each(|c| c.damaged = 1);
        let page = Page::new(read_bad);
        assert_eq!(page.uses, [FileUse::Chunks, FileUse::Damaged]);
        assert!(!page.is_whole());

        let mut torn = storage();
        torn.file.cells.push(FileUse::Damaged);
        assert!(!Page::new(torn).is_whole(), "bytes that are no chunk's");

        let mut failed = storage();
        failed.strips.push(TimeStrip {
            run: RUN,
            boxes: Vec::new(),
            open: None,
            until: None,
            dropped: Vec::new(),
            pruned: false,
            failed: Some("gone".to_owned()),
        });
        assert!(!Page::new(failed).is_whole());
    }

    /// A read nobody waits for is told to stop, and the next one is not.
    #[test]
    fn leaving_the_section_or_closing_the_window_stops_its_read() {
        let mut section = StorageSection::default();
        let (go, wait) = channel::<()>();
        let key = Key {
            lane: LaneTrack::of(TrackId(1)),
            run: RUN,
            every_run: false,
            turn: 1,
        };
        section.read.get(&egui::Context::default(), key, move || {
            // until the test ends
            wait.recv().ok();
            Err(String::new())
        });
        let first = Arc::clone(&section.stop);
        section.rest();
        assert!(first.load(Ordering::Relaxed));
        assert!(!section.is_reading());
        let next = Arc::clone(&section.stop);
        assert!(!next.load(Ordering::Relaxed));
        drop(section);
        assert!(next.load(Ordering::Relaxed));
        drop(go);
    }
}
