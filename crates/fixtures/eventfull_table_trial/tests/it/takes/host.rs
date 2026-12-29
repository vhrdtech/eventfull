//! A host of recordings over any carrier. It trusts no module: it checks every answer and every frame.

use core::future::poll_fn;
use core::pin::pin;
use core::task::{Context, Poll};
use std::collections::BTreeMap;

use eventfull_feed::{Broken, Carrier, FeedReader, News, ReadItems as _, Receiver, TrackForm, TrackShape};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FrameOwned, HowOwned, Limits, RunId};
use eventfull_reader_module::api::{
    FileInfoOwned, FoundOwned, JobCheck, NextOwned, ReaderModuleDyn, RequestOwned, RestOwned, WantedOwned, WantedRecordingOwned,
    defined_clock,
};
use eventfull_reader_module::module_api::GroupValueOwned;
use eventfull_reader_module::tables::{BlockOwned, JobErrorOwned, JobId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, TrackNum};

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
    /// How often it had no room.
    pub rooms: u64,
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

/// Counts the frames that this side took.
struct Counted<C> {
    inner: C,
    frames: u64,
}

impl<C: Carrier> Carrier for Counted<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.inner.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.inner.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let polled = self.inner.poll_receive(cx);
        self.frames += u64::from(matches!(polled, Poll::Ready(Ok(_))));
        polled
    }

    fn taken(&self) -> u64 {
        self.inner.taken()
    }
}

/// The feed of a recording.
struct Feed<C> {
    recording: u16,
    reader: FeedReader<Counted<C>>,
    periods: BTreeMap<TrackNum, Ratio64>,
    is_over: bool,
}

/// The sentence of an error, or how a call failed.
pub fn said<T: core::fmt::Debug>(answer: Result<T, CallError<JobErrorOwned>>) -> Result<T, String> {
    answer.map_err(|error| match error {
        CallError::Api(JobErrorOwned::Failed { reason }) => reason,
        other => format!("{other:?}"),
    })
}

impl<C: Carrier> Feed<C> {
    /// Lets the link work while `call` runs: the module waits in it for the count of the frames taken here, and a carrier
    /// sends that only when it is polled.
    async fn during<T>(&mut self, call: impl Future<Output = T>) -> T {
        let mut call = pin!(call);
        poll_fn(|cx| {
            // a broken link ends the call by itself
            drop(self.reader.carrier_mut().poll_ready(cx));
            call.as_mut().poll(cx)
        })
        .await
    }

    /// Takes frames until `until` of them are taken, and tells `check` what they are.
    async fn take(&mut self, until: u64, check: &mut JobCheck, got: &mut Got) -> Result<(), String> {
        while self.reader.carrier_mut().frames < until {
            // a block may need frames that the module sends only in its next call: what counts is the frames, not the news
            let next = poll_fn(|cx| match self.reader.poll_next(cx) {
                Poll::Pending if self.reader.carrier_mut().frames >= until => Poll::Ready(None),
                polled => polled.map(Some),
            });
            let Some(news) = next.await else { break };
            let news = news.map_err(|e| format!("{e:?}"))?;
            let Some(news) = news else {
                self.is_over = true;
                break;
            };
            self.tell(news, check, got).map_err(|e| format!("host: {e}"))?;
        }
        check.frames(self.reader.carrier_mut().frames).map_err(|e| format!("host: {e}"))?;
        if self.is_over {
            check.ended(self.recording, true).map_err(|e| format!("host: {e}"))?;
        }
        Ok(())
    }

    fn tell(&mut self, news: News, check: &mut JobCheck, got: &mut Got) -> Result<(), String> {
        let text = |e: eventfull_reader_module::api::ReadBreach| e.to_string();
        if let News::Define(define) = &news {
            return match &**define {
                DescribeOwned::Clock(def) => {
                    let found = check.found().unwrap().recordings[usize::from(self.recording)].clocks.iter();
                    let found = found.clone().find(|found| found.number == def.number).ok_or("no such clock")?;
                    assert_eq!(&found.definition(), def, "the clock as it was found");
                    let clock = defined_clock(def).ok_or("no clock of a recording")?;
                    check.clock_defined(def.number, &clock).map_err(text)
                }
                DescribeOwned::Track(def) => {
                    let form = TrackForm::read(&define.to_ww_bytes_owned().unwrap()).unwrap();
                    if let TrackShape::Series { period, .. } = form.shape {
                        self.periods.insert(def.number, period);
                    }
                    check.track_defined(def).map_err(text)
                }
                _ => Ok(()),
            };
        }
        let number = news.track().unwrap();
        let track = got.tracks.entry((self.recording, number)).or_default();
        match news {
            News::Events(batch) => {
                let first = batch.first_item;
                let items = batch.items.starts.iter().zip(batch.items.payloads()).zip(first.get()..);
                track.items.extend(items.map(|((at, payload), n)| (n, *at, payload.to_vec())));
                let last = Tick(*batch.items.starts.last().unwrap());
                check.items(number, first, batch.items.len() as u64, last).map_err(text)
            }
            News::Samples(batch) => {
                let values = batch.values.get::<i16>().unwrap();
                let lanes = values.len() / batch.len();
                let time = |n| batch.grid.tick(self.periods[&number], ItemNum::new(n)).unwrap();
                let first = batch.first_item.get();
                track
                    .samples
                    .extend((first..).zip(values.chunks(lanes)).map(|(n, sample)| (n, time(n), sample.to_vec())));
                let last = Tick(time(first + batch.len() as u64 - 1));
                check.items(number, batch.first_item, batch.len() as u64, last).map_err(text)
            }
            News::Gap(gap) => {
                track.gaps.push((gap.first_item.get(), gap.items));
                check.gap(&gap).map_err(text)
            }
            News::Mark(mark) => {
                track.mark = Some(mark.until.0);
                Ok(())
            }
            News::End(end) => {
                assert_eq!(end.how, HowOwned::Finished);
                track.end = Some(end.items.get());
                check.track_ended(&end).map_err(text)
            }
            other => Err(format!("not of a recording: {other:?}")),
        }
    }
}

/// Reads a file by `module`. `attach` gives the end of a carrier for each recording.
pub async fn read<C: Carrier>(
    module: &dyn ReaderModuleDyn,
    attach: impl AsyncFnMut(AttachOwned) -> Result<(AttachedOwned, C), String>,
    job: &Job<'_>,
) -> Result<(Got, Cost), String> {
    let cx = CallContext::local();
    let request = RequestOwned {
        reader: job.reader.to_owned(),
        file: FileInfoOwned { name: "a.take".to_owned(), size: job.file.len() as u64 },
        settings: job.settings.clone(),
    };
    let id = said(module.begin(&cx, request).await)?;
    let read = steps(module, attach, job, id).await;
    module.cancel(&cx, id).await.unwrap();
    read
}

async fn steps<C: Carrier>(
    module: &dyn ReaderModuleDyn,
    mut attach: impl AsyncFnMut(AttachOwned) -> Result<(AttachedOwned, C), String>,
    job: &Job<'_>,
    id: JobId,
) -> Result<(Got, Cost), String> {
    let cx = CallContext::local();
    let mut check = JobCheck::new(job.file.len() as u64);
    let (mut got, mut cost, mut feed, mut attaches) = (Got::default(), Cost::default(), None::<Feed<C>>, 0);
    let host = |e: eventfull_reader_module::api::ReadBreach| format!("host: {e}");
    check.take().map_err(host)?;
    let mut step = said(module.take(&cx, id).await)?;
    loop {
        check.step(&step).map_err(host)?;
        got.rows.extend(step.block);
        step = match step.next {
            NextOwned::Give(ask) => {
                cost.gives += 1;
                cost.bytes += u64::from(ask.len);
                let bytes = job.file[ask.at as usize..][..ask.len as usize].to_vec();
                check.give(bytes.len()).map_err(host)?;
                said(module.give(&cx, id, bytes).await)?
            }
            NextOwned::Choose(found) => {
                let wanted = (job.choose)(&found);
                check.read(&wanted).map_err(host)?;
                said(module.read(&cx, id, wanted).await)?
            }
            NextOwned::Done(rest) => {
                got.rest = rest;
                return Ok((got, cost));
            }
            NextOwned::Open { recording } => {
                attaches += 1;
                // an attach waits for the end of the one before
                drop(feed.take());
                let output = RunId { record: [7; 16], nonce: attaches.into() };
                let request = AttachOwned {
                    number: attaches,
                    inputs: vec![],
                    output,
                    go_on: vec![],
                    limits: job.limits,
                    delay_max: eventfull_feed_api::DELAY_MAX,
                };
                let (_, carrier) = attach(request).await?;
                check.attached(attaches).map_err(host)?;
                let mut reader = FeedReader::new(Counted { inner: carrier, frames: 0 }, Receiver::new(job.limits));
                reader.begin_output(output, &[]);
                feed = Some(Feed { recording, reader, periods: BTreeMap::new(), is_over: false });
                check.take().map_err(host)?;
                said(module.take(&cx, id).await)?
            }
            NextOwned::Room { until, .. } => {
                cost.rooms += 1;
                let feed = feed.as_mut().unwrap();
                feed.take(until, &mut check, &mut got).await?;
                check.take().map_err(host)?;
                said(feed.during(module.take(&cx, id)).await)?
            }
            NextOwned::Take { .. } => {
                check.take().map_err(host)?;
                said(module.take(&cx, id).await)?
            }
            NextOwned::Unknown(_) => unreachable!("the check refuses it"),
        };
    }
}
