//! What an info window shows of a track, read off the UI's thread (TL-328): its overview, and its lane laid out alone
//! over all of its time.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use egui::{Context, FontId};
use eventfull_core::TrackId;
use eventfull_store::{Damage, Hole, HoleWhy, LaneTrack, Store, StoreError, TrackFacts, TrackShape, Tracks};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};
use eventfull_view::events::EventLayer;
use eventfull_view::inspect::overview::{Line, MeanLength, Measured, Overview, OverviewInput, Picture, RunFigures, overview};
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::time::TimeFacts;
use eventfull_view::inspect::type_tree::{SavedType, TypeTree};
use eventfull_view::known_types::KnownTypes;
use eventfull_view::lineage::Lineage;
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::inspector::read::{Reader, Reading};
use crate::lane::glyphs::Glyphs;
use crate::lane::layout::{DecodersRef, LaneBody, LaneFrame, lay_out_alone};
use crate::lane::orientation::LaneOrientation;
use crate::lane::reads::{Edge, LaneError, Readers, Runs};

/// The size of the picture in an info window, in points.
pub(crate) const PICTURE_PX: (f32, f32) = (432.0, 72.0);
/// The least time from one read of a track to the next while the store changes.
const REREAD: Duration = Duration::from_secs(1);

/// What a track's info window shows.
#[derive(Debug)]
pub(crate) struct TrackInfo {
    pub(crate) overview: Overview,
    /// Its lane over all of its time; None for a track that holds nothing.
    pub(crate) picture: Option<(Picture, LaneBody)>,
    /// The size the picture is laid out in, in points.
    pub(crate) size: (f32, f32),
    /// Its length and gaps as the Time page counts them; None where its layers do not read.
    time: Option<String>,
}

impl TrackInfo {
    /// A short fact about section `s`, for the inspector's rail.
    pub(crate) fn fact(&self, s: Section) -> &str {
        match &self.time {
            Some(time) if s == Section::Time => time,
            _ => self.overview.fact(s),
        }
    }
}

/// How often a read of a track is made again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Again {
    /// With every change of the store.
    Changes,
    /// With the catalogue: another run, a run's end, another track.
    Catalogue,
}

/// What the infos are read from.
#[derive(Clone, Copy)]
pub(crate) struct From<'a> {
    pub(crate) store: &'a Arc<Store>,
    pub(crate) tracks: &'a Arc<Tracks>,
    pub(crate) decoders: &'a DecodersRef,
    /// The relations the host named; those the runs recorded are read again.
    pub(crate) lineage: &'a Arc<Lineage>,
    pub(crate) font: &'a FontId,
    /// How many changes of the store were taken in.
    pub(crate) changes: u64,
}

/// What an info was read at: at another, it may be old.
#[derive(Debug, Clone, Copy, PartialEq)]
struct At {
    changes: u64,
    tracks: u64,
    pixels_per_point: f32,
    /// The picture's size, in points.
    size: (f32, f32),
}

/// The info of one track, read again while its window is open and the store changes.
#[derive(Debug, Default)]
pub(crate) struct InfoReader {
    reader: Reader<At, TrackInfo>,
    /// What was asked for last, and when, in seconds.
    asked: Option<(At, f64)>,
}

impl InfoReader {
    /// The info of `lane` with a picture of `size` points, as last read; read again off this thread where the size
    /// changed, or the store as far as `again` tells, for that at most every [REREAD]. Until then the picture keeps the
    /// size it has.
    pub(crate) fn get(
        &mut self,
        ctx: &Context,
        (lane, again): (LaneTrack, Again),
        from: &From<'_>,
        size: (f32, f32),
    ) -> Reading<'_, TrackInfo> {
        let now = ctx.input(|i| i.time);
        let new = At {
            changes: from.changes,
            tracks: from.tracks.version(),
            pixels_per_point: ctx.pixels_per_point(),
            size,
        };
        let at = match self.asked {
            Some((at, _)) if at == new => at,
            // the picture is not in sight: its size alone asks for nothing
            Some((at, _)) if again == Again::Catalogue && at.tracks == new.tracks => at,
            Some((at, when)) if at.size == size && now - when < REREAD.as_secs_f64() => {
                ctx.request_repaint_after(REREAD.saturating_sub(Duration::try_from_secs_f64(now - when).unwrap_or_default()));
                at
            }
            _ => {
                self.asked = Some((new, now));
                new
            }
        };
        let (store, tracks, lineage) = (Arc::clone(from.store), Arc::clone(from.tracks), Arc::clone(from.lineage));
        let (decoders, font, fonts) = (from.decoders.clone(), from.font.clone(), ctx.clone());
        self.reader.get(ctx, at, move || {
            let shown = tracks.get(lane).ok_or("the track is gone")?;
            let mut lineage = Lineage::clone(&lineage);
            lineage.reread(&store, &tracks);
            let look = Look {
                decoders,
                font,
                ctx: fonts,
                pixels_per_point: at.pixels_per_point,
                size: at.size,
            };
            read(&store, &tracks, shown, &lineage, look).map_err(|e| e.to_string())
        })
    }

    /// Drops the time of the last ask: the reader is drawn in another egui context, whose time starts elsewhere.
    pub(crate) fn moved(&mut self) {
        self.asked = self.asked.map(|(at, _)| (at, f64::NEG_INFINITY));
    }

    /// Whether a read is on its way.
    pub(crate) fn is_reading(&self) -> bool {
        self.reader.is_reading()
    }

    /// The info as last read; asks for nothing.
    pub(crate) fn reading(&self) -> Reading<'_, TrackInfo> {
        self.reader.reading()
    }
}

/// How the picture's lane is laid out.
struct Look {
    decoders: DecodersRef,
    font: FontId,
    /// Measures its texts.
    ctx: Context,
    pixels_per_point: f32,
    size: (f32, f32),
}

/// Reads the info of the track the lane `shown` draws, or whose items hold the number it graphs, with a picture of the lane.
fn read(store: &Store, tracks: &Tracks, shown: &TrackFacts, lineage: &Lineage, look: Look) -> Result<TrackInfo, LaneError> {
    let facts = tracks.stored(shown.lane()).unwrap_or(shown);
    let runs = Runs::open_one_track(store, tracks, facts);
    let mut readers = Readers::new(&runs);
    // everything below holds to one edge of a run being written
    let edge = store.covered(facts.run, facts.clock).filter(|_| facts.live);
    let edges: Vec<Edge> = edge.map(|at| Edge { run: facts.run, track: None, clock: facts.clock, at }).into_iter().collect();
    readers.pin(&edges, None, facts.clock);

    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let figures = readers.figures(store, facts)?;
    if matches!(facts.kind, TrackShape::Series { .. }) {
        // no frame waits here: the picture is on the range of every sample
        readers.whole_series_extents(store, facts)?;
    }
    let size = look.size;
    let decoders = look.decoders.clone();
    let picture = Picture::of(def, clock, &figures, f64::from(size.0)).map(|p| {
        let body = lay_out(store, &mut readers, tracks, (shown, clock), (&p, look));
        (p, body.unwrap_or_else(|e| LaneBody::Failed(Arc::new(e))))
    });
    let (measured, damage) = measure(store, &mut readers, facts, clock)?;
    // the layout and the measuring found the damaged chunks, which the holes name, save a grid's of several layers
    let mut holes = readers.holes_of(store, facts)?;
    let unread = match &picture {
        // how many blocks did not read is known, not which
        Some((_, LaneBody::Heatmap(lane))) if lane.unread > 0 => Some(Damage::new(0, 0, 0)),
        _ => None,
    };
    if holes.is_empty() {
        holes.extend(damage.or(unread).and_then(|d| grid_hole(facts, &figures, d)));
    }
    let unsaved = store.has_unsaved() && store.unsaved_tracks().contains_key(&facts.id);
    let status = readers.store_facts(store, tracks, facts, unsaved);
    let tree = tree(def, &described, decoders.0.known_types());
    let names = |ids: Vec<TrackId>| -> Vec<String> { ids.into_iter().map(|t| name(tracks, t)).collect() };
    // after the reads above, which find the damage it counts
    let time = TimeFacts::read(store, (tracks, facts.lane())).ok();
    let mut overview = overview(&OverviewInput {
        facts,
        def,
        clock,
        record: described.run.as_ref(),
        runs: &figures,
        // the Time section is of the whole track, also where the lane shows one run
        covers: time.as_ref().filter(|_| facts.lane().run.is_none()).and_then(|t| t.span),
        status: &status,
        holes: &holes,
        tree: tree.as_ref(),
        sources: &names(lineage.sources(facts.id)),
        readers: &names(lineage.derived(facts.id)),
        measured,
    });
    let turns = readers.orientation(store, (tracks, facts), &decoders.0, None)?;
    if let Some(line) = orientation_line(&turns) {
        let after = overview
            .lines
            .iter()
            .rposition(|l| matches!(l.section, Section::Overview | Section::Contents))
            .map_or(0, |k| k + 1);
        overview.lines.insert(after, line);
    }
    Ok(TrackInfo { overview, picture, size, time: time.map(|t| t.fact()) })
}

/// The line that says how the track's numbers are read as an orientation (TL-389); none where they are not.
fn orientation_line(turns: &LaneOrientation) -> Option<Line> {
    let line = Line {
        section: Section::Contents,
        name: "Orientation",
        ..Line::default()
    };
    if let Some(fault) = turns.fault() {
        return Some(Line { trouble: fault.to_owned(), ..line });
    }
    let note = if turns.stored.is_some() { "" } else { "by its names" };
    Some(Line { value: turns.words()?, note: note.to_owned(), ..line })
}

/// Lays the lane of `facts` out over the axis of `picture`.
fn lay_out(
    store: &Store,
    readers: &mut Readers<'_>,
    tracks: &Tracks,
    (facts, clock): (&TrackFacts, &Clock),
    (picture, look): (&Picture, Look),
) -> Result<LaneBody, LaneError> {
    let frame = LaneFrame {
        pixels_per_point: look.pixels_per_point,
        ..LaneFrame::still(clock, &look.decoders, 0.0)
    };
    let mut glyphs = Glyphs::new();
    glyphs.use_font(&look.ctx, &look.font);
    let glyphs = RefCell::new(&mut glyphs);
    let width = |text: &str| Glyphs::text(&glyphs, &look.ctx, text);
    lay_out_alone(store, readers, (frame, &picture.axis, tracks), (facts, look.size.1), &width)
}

/// The numbers of `facts`' track that its summaries and its items' times give, and what of a grid does not read. Damage
/// leaves a number out, not the overview.
fn measure(store: &Store, readers: &mut Readers<'_>, facts: &TrackFacts, clock: &Clock) -> Result<(Measured, Option<Damage>), LaneError> {
    let mut m = Measured::default();
    let mut damage = None;
    match facts.kind {
        TrackShape::Events { .. } => {
            let mean = mean_length(readers.reads(store, facts)?, clock);
            match mean {
                Ok(mean) => m.mean_length = mean,
                Err(StoreError::Damaged(d)) => {
                    // taken again, the layers name the chunk as a hole
                    readers.forget_damaged(facts.lane(), &d);
                }
                Err(_) => {}
            }
        }
        TrackShape::Series { .. } => m.extents = readers.whole_series_extents(store, facts)?.whole(),
        TrackShape::Grid { .. } => {
            let read = readers.grid_mean(store, facts)?;
            (m.mean, damage) = (read.mean, read.damage);
        }
    }
    Ok((m, damage))
}

/// The mean length of the items `layers` show; None where they are too many to read.
fn mean_length(layers: &[EventLayer<'_>], clock: &Clock) -> Result<Option<FloatSecs>, StoreError> {
    let layers: Vec<_> = layers.iter().map(|l| (l.reads(), l.own.clone())).collect();
    let mut mean = MeanLength::default();
    while !mean.done() {
        mean.step(&layers)?;
    }
    Ok(mean.mean(clock))
}

/// The hole that `damage` leaves in the grid track of `facts`, over all of it: which time steps it held is not known.
fn grid_hole(facts: &TrackFacts, figures: &[RunFigures], damage: Damage) -> Option<Hole> {
    let first = figures.iter().filter_map(|f| f.first).min()?;
    let end = figures.iter().filter_map(|f| f.end).max()?;
    Some(Hole {
        layer: facts.run,
        run: facts.run,
        span: TickSpan::new(first, Tick(end.0.saturating_add(1)))?,
        why: HoleWhy::Damaged(damage),
    })
}

/// The item type of `def` as a tree, from the run's definitions, else from `known`; None for items without one.
pub(crate) fn tree(def: &TrackDefOwned, described: &eventfull_store::describe::Described, known: &KnownTypes) -> Option<TypeTree> {
    // the type of plain numbers is their unit's
    let items = Some(&def.items).filter(|items| !matches!(items, ItemsOwned::Numbers { .. }))?;
    let saved = SavedType::of_items(items, &described.bundles, known).ok()??;
    saved.structure(&|version| known.resolve(version)).ok()
}

/// The name of `track`.
fn name(tracks: &Tracks, track: TrackId) -> String {
    let here = tracks.parts(track).next();
    here.map_or_else(|| "a track not in this project".to_owned(), |f| f.display.clone())
}
