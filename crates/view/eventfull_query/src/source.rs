//! What is asked: a project or a single tape, opened to read.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_core::{ActorId, RunId, RunRecordOwned, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::layout::parse_stream_file;
use eventfull_store::{
    Catalogue, ChainReader, Described, Follow, KnownNeeds, OpenFiles, PieceFiles, PieceSources, ProjectOptions, ReadMode, Refused, Store,
    StoreError, StoreOptions, StoreSnapshot, Subscription, Timeline, TrackFacts, Tracks,
};
use eventfull_time::{Clock, ClockMap};
use eventfull_view::decode::Decoders;
use eventfull_view::inspect::time::Clocks;
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::budget::Budget;
use crate::error::QueryError;
use crate::names::{RunNames, TrackName, find_track, track_name};
use crate::question::{Answer, Question};
use crate::times::OnClock;
use crate::{
    buckets, check, clocks, compare, histogram, items, layers, made_from, runs, search, spectrum, stats, storage, summary, track, type_of,
};

/// Files a tape's reader keeps open.
const TAPE_FILES_OPEN: NonZeroUsize = NonZeroUsize::new(2).expect("two is not zero");

/// A project or a single tape to ask questions of.
///
/// Opened from a path it takes no lock and writes nothing, also while another program writes the file: each question
/// is answered from what the file holds then.
pub struct Source {
    kind: Kind,
    decoders: Decoders,
    on: Option<OnClock>,
    known: Mutex<Known>,
}

/// The tracks of the project as the last question found them, and what the store changed since.
struct Known {
    catalogue: Catalogue,
    /// None of a tape
    changes: Option<Subscription>,
}

impl Known {
    /// The tracks as `store` shows them now.
    fn tracks(&mut self, store: &Store) -> Result<Arc<Tracks>, StoreError> {
        let changes = self.changes.as_mut().map(Subscription::take).unwrap_or_default();
        if let Err(e) = self.catalogue.refresh(store, &changes) {
            // the changes are taken: the next question reads everything
            self.catalogue = Catalogue::new();
            return Err(e);
        }
        Ok(Arc::clone(self.catalogue.tracks()))
    }
}

enum Kind {
    Project(Arc<Store>),
    /// A run's track alone in its stream file, opened anew for each question
    Tape(TapeFile),
}

#[derive(Clone)]
struct TapeFile {
    path: PathBuf,
    run: RunId,
    track: TrackId,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source").field("path", &self.path()).finish_non_exhaustive()
    }
}

impl Source {
    /// The project file or stream file (`<run>-<track>.wwt`) at `path`, opened to read. `program` is the name of the
    /// program asking.
    ///
    /// # Errors
    ///
    /// The file does not read as either.
    pub fn open(path: &Path, program: &str) -> Result<Self, QueryError> {
        let refused = |source| QueryError::Open { path: path.to_owned(), source: Box::new(source) };
        let named = path.file_name().and_then(|n| n.to_str()).and_then(parse_stream_file);
        if let Some((run, track)) = named {
            let file = TapeFile { path: path.to_owned(), run, track };
            file.open().map_err(refused)?;
            return Ok(Self::with(Kind::Tape(file)));
        }
        let store = Store::open_read(path, read_options(program), Follow::OnRefresh).map_err(refused)?;
        Ok(Self::of(Arc::new(store)))
    }

    /// The project of a store that is open: its unsaved runs and those being written are in the answers.
    pub fn of(store: Arc<Store>) -> Self {
        Self::with(Kind::Project(store))
    }

    fn with(kind: Kind) -> Self {
        let changes = match &kind {
            Kind::Project(store) => Some(store.subscribe()),
            Kind::Tape(_) => None,
        };
        Self {
            kind,
            decoders: Decoders::default(),
            on: None,
            known: Mutex::new(Known { catalogue: Catalogue::new(), changes }),
        }
    }

    /// The same with the program's own `decoders`, which read the item types it knows.
    #[must_use]
    pub fn decoding(mut self, decoders: Decoders) -> Self {
        self.decoders = decoders;
        self
    }

    /// The same with times read and told on `clock`, the program's own, where a question names no clock: no run needs
    /// to define it. `maps` lead to it from clocks of the project; they go before the project's own maps. The times of
    /// a track that no map leads from stay on the track's clock, and `made-from` keeps the clocks its answer names.
    #[must_use]
    pub fn on_clock(mut self, clock: Clock, maps: Vec<ClockMap>) -> Self {
        self.on = Some(OnClock { clock, maps });
        self
    }

    /// The file asked, also one that a project in memory was saved to; none for a project only in memory.
    pub fn path(&self) -> Option<PathBuf> {
        match &self.kind {
            Kind::Project(store) => store.path().map(Path::to_path_buf).or_else(|| store.spilled_to()),
            Kind::Tape(file) => Some(file.path.clone()),
        }
    }

    /// The answer to `question` as the data is now. It reads files: never on a thread that draws.
    ///
    /// # Errors
    ///
    /// The question names nothing there is, or the file does not read.
    pub fn ask(&self, question: &Question) -> Result<Answer, QueryError> {
        self.ask_within(question, &Budget::default())
    }

    /// As [Self::ask], reading no more than `budget` allows and stopping when its flag is set.
    ///
    /// # Errors
    ///
    /// As [Self::ask], and [QueryError::Cancelled].
    pub fn ask_within(&self, question: &Question, budget: &Budget) -> Result<Answer, QueryError> {
        budget.go_on()?;
        if let Question::Check(_) = question {
            return check::answer(self).map(Answer::Check);
        }
        let view = self.view(budget)?;
        Ok(match question {
            Question::Summary(_) => Answer::Summary(summary::answer(&view)),
            Question::Tracks(args) => Answer::Tracks(track::list(&view, args)?),
            Question::Track(args) => Answer::Track(Box::new(track::one(&view, args)?)),
            Question::Type(args) => Answer::Type(type_of::answer(&view, args)?),
            Question::Runs(args) => Answer::Runs(runs::list(&view, args)?),
            Question::Run(args) => Answer::Run(runs::one(&view, args)?),
            Question::MadeFrom(args) => made_from::answer(&view, args)?,
            Question::Layers(args) => Answer::Layers(layers::answer(&view, args)?),
            Question::Clocks(args) => Answer::Clocks(clocks::answer(&view, args)?),
            Question::Storage(args) => Answer::Storage(storage::answer(&view, args)?),
            Question::Items(args) => Answer::Items(items::answer(&view, args)?),
            Question::Stats(args) => Answer::Stats(stats::answer(&view, args)?),
            Question::Buckets(args) => Answer::Buckets(buckets::answer(&view, args)?),
            Question::Histogram(args) => Answer::Histogram(histogram::answer(&view, args)?),
            Question::Spectrum(args) => Answer::Spectrum(spectrum::answer(&view, args)?),
            Question::Search(args) => Answer::Search(search::answer(&view, args)?),
            Question::Compare(args) => Answer::Compare(Box::new(compare::answer(&view, args)?)),
            Question::Check(_) => Answer::Check(check::answer(self)?),
        })
    }

    pub(crate) fn is_tape(&self) -> bool {
        matches!(self.kind, Kind::Tape(_))
    }

    fn view<'a>(&'a self, budget: &'a Budget) -> Result<View<'a>, QueryError> {
        match &self.kind {
            Kind::Project(store) => {
                store.refresh()?;
                let tracks = self.known.lock().unwrap_or_else(PoisonError::into_inner).tracks(store)?;
                Ok(View::Project(Box::new(Project {
                    budget,
                    decoders: &self.decoders,
                    on: self.on.as_ref(),
                    timeline: store.timeline()?,
                    snapshot: store.snapshot()?,
                    runs: RunNames::new(store.project().state().runs.keys().copied().collect()),
                    tracks,
                    store,
                })))
            }
            Kind::Tape(file) => {
                let chain = file
                    .open()
                    .map_err(|source| QueryError::Open { path: file.path.clone(), source: Box::new(source) })?;
                Ok(View::Tape(Box::new(Tape {
                    budget,
                    decoders: &self.decoders,
                    on: self.on.as_ref(),
                    path: &file.path,
                    run: file.run,
                    track: file.track,
                    runs: RunNames::new(vec![file.run]),
                    described: Arc::new(chain.described().clone()),
                    chain,
                })))
            }
        }
    }
}

impl TapeFile {
    fn open(&self) -> Result<ChainReader<PieceFiles>, StoreError> {
        let chain = ChainReader::open(PieceFiles::new(vec![self.path.clone()], OpenFiles::new(TAPE_FILES_OPEN)), ReadMode::Prefix)?;
        // the name of the file is not proof of what it holds
        let track = chain.described().track_by_id(self.track);
        track.map(|_| ()).ok_or(StoreError::Refused(Refused::UnknownTrackId { id: self.track }))?;
        Ok(chain)
    }
}

/// How a file is opened to read by `program`: the actor never signs anything.
pub(crate) fn read_options(program: &str) -> StoreOptions {
    let actor = eventfull_core::Actor { id: ActorId(0), session: 0 };
    let mut project = ProjectOptions::new(actor, program);
    // every answer goes by the definitions: a clock's times and lengths by its rate, in ticks where it has none
    project.needs_known = KnownNeeds::All;
    StoreOptions::new(project)
}

/// A source as one question sees it.
pub(crate) enum View<'a> {
    Project(Box<Project<'a>>),
    Tape(Box<Tape<'a>>),
}

/// A project as one question sees it.
pub(crate) struct Project<'a> {
    pub budget: &'a Budget,
    pub store: &'a Store,
    pub decoders: &'a Decoders,
    /// The clock times are told on where a question names none
    pub on: Option<&'a OnClock>,
    pub tracks: Arc<Tracks>,
    pub timeline: Timeline,
    /// The runs being written here, whose last items are not in the file yet
    pub snapshot: StoreSnapshot,
    pub runs: RunNames,
}

/// A run's track alone in its file.
pub(crate) struct Tape<'a> {
    pub budget: &'a Budget,
    pub decoders: &'a Decoders,
    /// The clock times are told on where a question names none
    pub on: Option<&'a OnClock>,
    pub path: &'a Path,
    pub run: RunId,
    pub track: TrackId,
    pub runs: RunNames,
    pub described: Arc<Described>,
    pub chain: ChainReader<PieceFiles>,
}

/// The track a question names.
pub(crate) struct Chosen {
    pub id: TrackId,
    pub name: TrackName,
    /// The run asked for; none for the track as it is shown
    pub asked: Option<RunId>,
    /// The run its definition is from
    pub run: RunId,
    pub def: TrackDefOwned,
    pub described: Arc<Described>,
    /// The clock its items count, under its name in the project; none where its definition does not read
    pub clock: Option<Clock>,
}

impl<'a> View<'a> {
    /// The project; `question` is refused on a tape.
    pub(crate) fn project(&self, question: &'static str) -> Result<&Project<'a>, QueryError> {
        match self {
            Self::Project(p) => Ok(p),
            Self::Tape(_) => Err(QueryError::NeedsProject { question }),
        }
    }

    pub(crate) fn runs(&self) -> &RunNames {
        match self {
            Self::Project(p) => &p.runs,
            Self::Tape(t) => &t.runs,
        }
    }

    /// What the question may read.
    pub(crate) fn budget(&self) -> &'a Budget {
        match self {
            Self::Project(p) => p.budget,
            Self::Tape(t) => t.budget,
        }
    }

    pub(crate) fn decoders(&self) -> &'a Decoders {
        match self {
            Self::Project(p) => p.decoders,
            Self::Tape(t) => t.decoders,
        }
    }

    /// The clock of the program asking.
    pub(crate) fn on(&self) -> Option<&'a OnClock> {
        match self {
            Self::Project(p) => p.on,
            Self::Tape(t) => t.on,
        }
    }

    /// The definitions of `run`.
    pub(crate) fn described(&self, run: RunId) -> Result<Arc<Described>, QueryError> {
        match self {
            Self::Project(p) => Ok(p.store.described(run)?),
            Self::Tape(t) => Ok(Arc::clone(&t.described)),
        }
    }

    /// The record of `run`.
    pub(crate) fn record(&self, run: RunId) -> Result<RunRecordOwned, QueryError> {
        match self {
            Self::Project(p) => Ok(p.store.run_record(run)?),
            Self::Tape(t) => t
                .described
                .run
                .clone()
                .ok_or_else(|| QueryError::Nothing("the tape holds no record of its run".to_owned())),
        }
    }

    /// The track typed as `track`, of the run typed as `run` where one is given.
    pub(crate) fn track(&self, track: &str, run: Option<&str>) -> Result<Chosen, QueryError> {
        let asked = run.map(|r| self.runs().find(r)).transpose()?;
        match self {
            Self::Project(p) => match asked {
                None => {
                    let all: Vec<(TrackId, String)> = p.tracks.facts().map(|f| (f.id, f.display.clone())).collect();
                    p.chosen(find_track(&all, track)?, None)
                }
                Some(run) => p.chosen(find_track(&p.tracks_of(run)?, track)?, Some(run)),
            },
            Self::Tape(t) => {
                let label = t.described.track_by_id(t.track).map(|d| d.label.clone()).unwrap_or_default();
                find_track(&[(t.track, label)], track)?;
                t.chosen(asked)
            }
        }
    }
}

impl Project<'_> {
    /// What the project shows of `track`; none for a track no run shows.
    pub(crate) fn facts(&self, track: TrackId) -> Option<&TrackFacts> {
        self.tracks.parts(track).next()
    }

    /// The name of `track`, by its id where the project shows none.
    pub(crate) fn name(&self, track: TrackId) -> TrackName {
        track_name(track, self.facts(track).map_or("", |f| &f.display))
    }

    /// The tracks `run` defines, with their names.
    pub(crate) fn tracks_of(&self, run: RunId) -> Result<Vec<(TrackId, String)>, QueryError> {
        let described = self.store.described(run)?;
        let of = |def: &TrackDefOwned| {
            let id = track_def_id(def);
            (id, self.facts(id).map_or_else(|| def.label.clone(), |f| f.display.clone()))
        };
        Ok(described.tracks.values().map(of).collect())
    }

    /// Track `id`, in run `asked` or as it is shown.
    pub(crate) fn chosen(&self, id: TrackId, asked: Option<RunId>) -> Result<Chosen, QueryError> {
        let unknown = || QueryError::from(StoreError::Refused(Refused::UnknownTrackId { id }));
        let facts = self.facts(id);
        let run = asked.or_else(|| facts.map(|f| f.run)).ok_or_else(unknown)?;
        let described = self.store.described(run)?;
        let def = described.track_by_id(id).ok_or_else(unknown)?.clone();
        let names = self.tracks.clock_graph().names();
        let own = described.clocks.get(&def.clock.get());
        let own = own.map(|c| c.clone().with_key(names.name(run, c.key())));
        let shown = facts.map(|f| f.clock).filter(|key| asked.is_none() && own.as_ref().is_none_or(|c| c.key() != *key));
        let clock = match shown {
            // its layers are placed on another clock than the run's own
            Some(key) => self.clocks().get(key).cloned().or(own),
            None => own,
        };
        let name = track_name(id, facts.map_or(&def.label, |f| &f.display));
        Ok(Chosen { id, name, asked, run, def, described, clock })
    }

    /// Every clock a run of the project defines.
    pub(crate) fn clocks(&self) -> Clocks {
        Clocks::of(self.store, &self.tracks, self.store.project().state().runs.keys().copied())
    }
}

impl Tape<'_> {
    /// Its one track.
    pub(crate) fn chosen(&self, asked: Option<RunId>) -> Result<Chosen, QueryError> {
        let def = self.described.track_by_id(self.track);
        let def = def.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: self.track }))?.clone();
        Ok(Chosen {
            id: self.track,
            name: track_name(self.track, &def.label),
            asked,
            run: self.run,
            described: Arc::clone(&self.described),
            clock: self.described.clocks.get(&def.clock.get()).cloned(),
            def,
        })
    }
}

/// How much a run holds of a track, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Holds {
    /// Items, samples, time steps or changes of a bank's signals
    pub items: u64,
    /// The start of the first and of the last
    pub ticks: Option<(i64, i64)>,
}

/// What `chain` holds of `track`, defined by `def`; none where it does not read, or the track is of no kind known.
pub(crate) fn holds<P: PieceSources + Sync>(chain: &ChainReader<P>, track: TrackId, def: &TrackDefOwned) -> Option<Holds> {
    match &def.kind {
        TrackKindOwned::Events(_) => {
            let reads = chain.event_reads(track).ok()?;
            Some(Holds { items: reads.len(), ticks: reads.extent() })
        }
        TrackKindOwned::Series(g) if g.axes.is_empty() => {
            let (timeline, _damage) = chain.series_timeline(track).ok()?;
            let stretches = timeline.stretches();
            let items = stretches.iter().map(|s| s.end_item.get().saturating_sub(s.first_item.get())).sum();
            let first = stretches.first().and_then(|s| timeline.tick(s.first_item));
            let last = stretches.last().and_then(|s| timeline.tick(s.end_item.saturating_sub(1)));
            Some(Holds { items, ticks: first.zip(last) })
        }
        TrackKindOwned::Series(_) => {
            let index = chain.grid_index(track).ok()?;
            let items = index.items();
            Some(Holds { items: items.end - items.start, ticks: index.ticks() })
        }
        TrackKindOwned::Levels(_) => {
            let chunks = chain.chunks(track).ok()?;
            let ticks = chunks
                .iter()
                .map(|c| (c.first_tick, c.last_tick))
                .reduce(|(a, b), (from, to)| (a.min(from), b.max(to)));
            Some(Holds { items: chunks.iter().map(|c| c.count).sum(), ticks })
        }
        TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => None,
    }
}

impl Project<'_> {
    /// What `run` holds of `track`, those not in the file yet among it; none where it does not read.
    pub(crate) fn holds(&self, run: RunId, track: TrackId) -> Option<Holds> {
        let described = self.store.described(run).ok()?;
        let def = described.track_by_id(track)?;
        let reader = self.store.read_run(run).ok()?;
        let held = holds(reader.chain_of(track), track, def);
        let live = self.snapshot.runs.get(&run).and_then(|r| r.tracks.get(&track));
        match live {
            // the items still open are in this process alone
            Some(live) => Some(Holds { items: live.len(), ticks: held.and_then(|h| h.ticks) }),
            None => held,
        }
    }

    /// [Self::holds] with the late items of an events track, which its backfill runs hold.
    pub(crate) fn holds_joined(&self, run: RunId, track: TrackId) -> Option<Holds> {
        let own = self.holds(run, track)?;
        let joined = self.store.read_joined(run).ok()?;
        match joined.events(track) {
            Ok(reads) if reads.has_late() => Some(Holds {
                items: own.items.saturating_add(reads.late().map_or(0, |l| l.len())),
                ticks: reads.extent(),
            }),
            _ => Some(own),
        }
    }

    /// Whether `run` is being written, in this process or another.
    pub(crate) fn is_live(&self, run: RunId) -> bool {
        self.snapshot.runs.contains_key(&run) && !self.snapshot.closed.contains(&run)
    }
}

/// The names of a run's record and definitions kept for one question: a run is read once.
#[derive(Default)]
pub(crate) struct Makers(BTreeMap<RunId, String>);

impl Makers {
    /// Who wrote `run`; empty where its record does not read.
    pub(crate) fn of(&mut self, view: &Project<'_>, run: RunId) -> String {
        let name = self.0.entry(run).or_insert_with(|| {
            let record = view.store.run_record(run);
            record.map_or_else(|_| String::new(), |r| crate::text::name(&r.producer.id))
        });
        name.clone()
    }
}
