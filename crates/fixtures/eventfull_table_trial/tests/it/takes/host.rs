//! A file read by the host of an app into lists, by any way that the frames come.

use core::ops::ControlFlow;
use core::task::{Context, Poll};
use core::time::Duration;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use eventfull_feed::{Carrier, EventRef, FeedSample, LevelsBatch, RunsError, Sleeping, Timer, WriteItems};
use eventfull_feed_api::{AttachOwned, AttachedOwned, Gap, HowOwned, Late, Limits, RunId};
use eventfull_reader_module::api::{
    FileInfoOwned, FoundOwned, ReaderInfoOwned, ReaderModuleDyn, RecordingOwned, RequestOwned, RestOwned, WantedOwned, WantedRecordingOwned,
};
use eventfull_reader_module::module_api::GroupValueOwned;
use eventfull_reader_module::tables::{BlockOwned, JobErrorOwned};
use eventfull_table_host::{BeginError, ByteSource, FeedLink, JobEnd, Opening, OwnError, Progress, RecordingSink, RunError};
use eventfull_time::Tick;
use wire_weaver::CallContext;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackKindOwned, TrackNum};

/// What came of a file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Got {
    pub rows: Vec<BlockOwned>,
    /// By recording and track, however it was cut.
    pub tracks: BTreeMap<(u16, TrackNum), Track>,
    pub rest: RestOwned,
}

/// What came of a track.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    /// The number of each sample, its time and its numbers.
    pub samples: Vec<(u64, i64, Vec<i16>)>,
    /// The number of each item, its time and its bytes.
    pub items: Vec<(u64, i64, Vec<u8>)>,
    /// The first lost one of each gap, and how many.
    pub gaps: Vec<(u64, u64)>,
    /// The changes of the signals of a bank.
    pub changes: u64,
    /// The time up to which it is complete.
    pub mark: Option<i64>,
    /// The number of its items, once it ended.
    pub end: Option<u64>,
}

/// What it cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cost {
    /// How often the module asked for bytes.
    pub gives: u64,
    /// The bytes it asked for.
    pub bytes: u64,
}

/// A file and how it is read.
pub struct Job<'a> {
    pub reader: &'a str,
    pub file: &'a [u8],
    pub settings: Vec<GroupValueOwned>,
    pub limits: Limits,
    /// What is wanted of what was found.
    pub choose: fn(&FoundOwned) -> WantedOwned,
}

/// Everything of a file.
pub fn all(found: &FoundOwned) -> WantedOwned {
    let recordings = (0..).zip(&found.recordings);
    WantedOwned {
        parts: (0..).take(found.parts.len()).collect(),
        recordings: recordings
            .map(|(recording, found)| WantedRecordingOwned {
                recording,
                tracks: found.tracks.iter().map(|track| track.def.number).collect(),
            })
            .collect(),
    }
}

/// A clock that stands still: a host that waits by it waits for ever, so nothing here depends on how fast a PC is.
pub struct Still;

impl Timer for Still {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn sleep_until(&self, _: Duration) -> Sleeping {
        Box::pin(core::future::pending())
    }
}

/// Recordings as lists.
#[derive(Default)]
pub struct Lists {
    begun: u16,
    pub ended: Vec<(HowOwned, BTreeMap<TrackNum, Track>)>,
    /// How the job was closed, each time that it was.
    pub closed: Vec<bool>,
}

/// The lists of one recording.
#[derive(Default)]
pub struct List {
    pub tracks: BTreeMap<TrackNum, Track>,
    /// The channels of each series track, and the time between two samples.
    series: BTreeMap<TrackNum, (usize, Ratio64)>,
    grids: BTreeMap<TrackNum, SeriesGrid>,
    next: BTreeMap<TrackNum, u64>,
}

impl RecordingSink for Lists {
    type Writer = List;

    fn begin(&mut self, _: &RecordingOwned, _: &[TrackNum]) -> Result<(RunId, List), BeginError> {
        self.begun += 1;
        Ok((RunId { record: [7; 16], nonce: self.begun.into() }, List::default()))
    }

    fn end(&mut self, writer: List, how: &HowOwned) -> Result<(), RunsError> {
        self.ended.push((how.clone(), writer.tracks));
        Ok(())
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.closed.push(over.is_done());
        Ok(())
    }
}

impl WriteItems for List {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Infallible> {
        if let DescribeOwned::Track(def) = definition {
            self.tracks.entry(def.number).or_default();
            if let TrackKindOwned::Series(grid) = &def.kind {
                self.series.insert(def.number, (grid.channels.0 as usize, grid.period));
            }
        }
        Ok(())
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), Infallible> {
        panic!("track {track:?} restarts")
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Infallible> {
        Ok(first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Infallible> {
        let next = self.next.entry(track).or_default();
        self.tracks.get_mut(&track).unwrap().items.push((*next, item.start.0, item.payload.to_vec()));
        *next += 1;
        Ok(())
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Infallible> {
        self.grids.insert(track, grid);
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Infallible> {
        assert_eq!(flags, 0);
        let list = self.tracks.get_mut(&track).unwrap();
        let next = self.next.entry(track).or_default();
        let (grid, (channels, period)) = (self.grids[&track], self.series[&track]);
        for sample in T::wrap(values.to_vec()).get::<i16>().unwrap().chunks(channels) {
            let at = grid.tick(period, ItemNum::new(*next)).unwrap();
            list.samples.push((*next, at, sample.to_vec()));
            *next += 1;
        }
        Ok(())
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Infallible> {
        self.tracks.get_mut(&batch.track).unwrap().changes += batch.len() as u64;
        *self.next.entry(batch.track).or_default() += batch.len() as u64;
        Ok(())
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Infallible> {
        self.tracks.get_mut(&gap.track).unwrap().gaps.push((gap.first_item.get(), gap.items));
        *self.next.entry(gap.track).or_default() += gap.items;
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Infallible> {
        self.tracks.get_mut(&track).unwrap().mark = Some(until.0);
        Ok(())
    }

    fn late(&mut self, late: Late) -> Result<(), Infallible> {
        panic!("{late:?}")
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Infallible> {
        assert_eq!(*how, HowOwned::Finished);
        self.tracks.get_mut(&track).unwrap().end = Some(self.next.get(&track).copied().unwrap_or_default());
        Ok(())
    }
}

/// The file, and how often it was read.
struct Counted<'a> {
    file: &'a [u8],
    cost: Cost,
}

impl ByteSource for Counted<'_> {
    fn bytes(&mut self, at: u64, len: u32) -> Result<Vec<u8>, OwnError> {
        self.cost.gives += 1;
        self.cost.bytes += u64::from(len);
        self.file.bytes(at, len)
    }
}

/// The sentence of a module that failed, or how the job ended.
fn said(error: RunError) -> String {
    match error {
        RunError::Module(JobErrorOwned::Failed { reason }) => reason,
        other => format!("{other:?}"),
    }
}

/// Reads a file by `module`. `attach` gives the end of a carrier for each recording.
pub async fn read<C: Carrier + 'static>(
    module: &dyn ReaderModuleDyn,
    attach: impl AsyncFnMut(AttachOwned) -> Result<(AttachedOwned, C), String> + Send,
    job: &Job<'_>,
) -> Result<(Got, Cost), String> {
    // one attach at a time takes it and puts it back
    let attach = Mutex::new(Some(attach));
    let link = FeedLink::new(Arc::new(Still), |request| {
        let attach = &attach;
        async move {
            let mut now = attach.lock().unwrap().take().unwrap();
            let attached = now(request).await;
            *attach.lock().unwrap() = Some(now);
            attached
        }
    });
    let link = link.with_limits(job.limits);
    let mut lists = Lists::default();
    let ended = through(module, &link, job, &mut lists, &Way::default()).await;
    let is_done = ended.is_ok();
    let (rows, rest, cost, recordings) = ended.map_err(|(error, began)| {
        assert_eq!(lists.closed, if began { vec![false] } else { vec![] }, "{error:?}");
        said(error)
    })?;
    assert_eq!((lists.closed, lists.ended.len()), (vec![is_done], recordings.len()));
    let mut tracks = BTreeMap::new();
    for (recording, (how, came)) in recordings.into_iter().zip(lists.ended) {
        assert_eq!(how, HowOwned::Finished);
        tracks.extend(came.into_iter().map(|(number, track)| ((recording, number), track)));
    }
    Ok((Got { rows, tracks, rest }, cost))
}

/// How an app reads.
pub struct Way<'a> {
    pub pace: &'a dyn Fn(Progress) -> ControlFlow<()>,
    /// The recordings are written on the thread that reads.
    pub here: bool,
    /// The clock of its turns and how long one is.
    pub turns: Option<(Arc<dyn Fn() -> Duration + Send + Sync>, Duration)>,
}

impl Default for Way<'_> {
    fn default() -> Self {
        Self { pace: &|_| ControlFlow::Continue(()), here: false, turns: None }
    }
}

type Through = (Vec<BlockOwned>, RestOwned, Cost, Vec<u16>);

/// The way of an app. An error says whether the contents were being read.
pub async fn through<S: RecordingSink>(
    module: &dyn ReaderModuleDyn,
    link: &FeedLink<'_>,
    job: &Job<'_>,
    sink: &mut S,
    way: &Way<'_>,
) -> Result<Through, (RunError, bool)> {
    let cx = CallContext::local();
    let request = RequestOwned {
        reader: job.reader.to_owned(),
        file: FileInfoOwned { name: "a.take".to_owned(), size: job.file.len() as u64 },
        settings: job.settings.clone(),
    };
    let info = ReaderInfoOwned {
        id: job.reader.to_owned(),
        label: "Takes".to_owned(),
        about: String::new(),
        extensions: vec![],
        signatures: vec![],
        settings: job.settings.iter().map(|group| group.group.clone()).collect(),
    };
    let mut bytes = Counted { file: job.file, cost: Cost::default() };
    let before = |error| (error, false);
    let mut opening = Opening::new(module, &cx, &info, request).await.map_err(before)?.feed_link(link);
    if way.here {
        opening = opening.store_here();
    }
    if let Some((now, time)) = &way.turns {
        let now = Arc::clone(now);
        opening = opening.in_turns(move || now(), *time);
    }
    let found = opening.found(&mut bytes, way.pace).await.map_err(before)?;
    let wanted = (job.choose)(&found);
    let recordings = wanted.recordings.iter().map(|wanted| wanted.recording).collect();
    let reading = opening.read(wanted).await.map_err(before)?;
    let mut rows = Vec::new();
    let mut keep = |block| {
        rows.push(block);
        Ok::<(), OwnError>(())
    };
    let rest = reading.run(&mut bytes, &mut keep, sink, way.pace).await.map_err(|error| (error, true))?;
    Ok((rows, rest, bytes.cost, recordings))
}
