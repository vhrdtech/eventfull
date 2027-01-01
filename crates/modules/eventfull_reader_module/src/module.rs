//! Readers served as the contract.

use core::future::poll_fn;

use eventfull_feed::Carrier;
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Limits, NoFeed};
use eventfull_module_api::{EntryOwned, NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Answer, Describes, Group, Jobs, Level, Result, answer};
use eventfull_reader_api::{
    CONTRACT, FileHeadOwned, GuessOwned, ReaderModule, ReadersOwned, RecognisedOwned, RequestOwned, StepOwned, WantedOwned,
};
use eventfull_table_api::{JobErrorOwned, JobId, sentence};
use wire_weaver::CallContext;
use wire_weaver::call::Error;

use crate::Reader;
use crate::job::{Job, Place};

/// The readers of a module, served as the contract.
///
/// An app calls it as it is. The work of a reader runs inside the calls, and none of them waits for more than the app: a
/// `take` after `Next::Room` waits until the count of the frames taken has arrived.
///
/// At `Next::Open` an app gives it a carrier by [attach](Self::attach): inside an app there is no link whose streams
/// the [feed](ReaderModule::feed) of the contract could open. One job at a time reads recordings; another one gets `Busy` at `read`.
pub struct Module {
    about: About,
    readers: Vec<Box<dyn Reader>>,
    jobs: Jobs<Job>,
    /// Which of them reads recordings.
    place: Place,
}

impl Module {
    /// A module without readers. `id` is unique, as a reverse domain: `org.example.files`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            about: About::new(id, label, version, licence),
            readers: Vec::new(),
            jobs: Jobs::default(),
            place: Place::default(),
        }
    }

    /// The module with `reader`. Its id must be unique in the module.
    #[must_use]
    pub fn reader(mut self, reader: impl Reader) -> Self {
        self.readers.push(Box::new(reader));
        self
    }

    /// The module with a settings group. Each group a reader names must be here.
    #[must_use]
    pub fn group<G: Group>(mut self) -> Self {
        self.about = self.about.group::<G>();
        self
    }

    /// The module with what it needs from the PC. A reader needs no right for the file it reads.
    #[must_use]
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.about = self.about.needs(needs);
        self
    }

    /// The module with `entry` in the menus of the app. Its id must be unique in the module.
    #[must_use]
    pub fn entry(mut self, entry: EntryOwned) -> Self {
        self.about = self.about.entry(entry);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.about.granted()
    }

    /// What its readers are.
    pub fn readers(&self) -> ReadersOwned {
        ReadersOwned {
            readers: self.readers.iter().map(|reader| reader.info()).collect(),
        }
    }

    /// What the module says about itself, its readers and settings groups included.
    ///
    /// # Errors
    ///
    /// Readers or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.about.shape(&CONTRACT, &self.readers(), [], |_| None)
    }

    /// Attaches the feed for the recording that a job named by `Next::Open`: the module writes it into `carrier`.
    ///
    /// The host reads the other end, a queue in memory or a link. Both ends may be on one thread: the module never waits for
    /// a frame to be taken inside a call but answers `Next::Room`. A carrier that breaks ends the job.
    ///
    /// # Errors
    ///
    /// No recording waits for a feed, or the request has inputs, goes on somewhere or is not above the one before.
    pub fn attach(&self, request: &AttachOwned, carrier: Box<dyn Carrier>) -> core::result::Result<AttachedOwned, FeedErrorOwned> {
        let none = || FeedErrorOwned::Refused("no recording waits for a feed".to_owned());
        let job = self.place.job().ok_or_else(none)?;
        let attached = self.jobs.step(job.0, |job| (job.attach(request, carrier), true));
        attached.ok_or_else(none)??;
        Ok(AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted: vec![] })
    }

    fn guesses(&self, file: &FileHeadOwned) -> Result<RecognisedOwned> {
        file.check()?;
        let guesses = (0_u16..).zip(&self.readers).filter_map(|(n, reader)| {
            let (sure, reason) = reader.recognise(file)?;
            Some(GuessOwned { reader: n, sure, reason: sentence(&reason) })
        });
        Ok(RecognisedOwned { guesses: guesses.collect() })
    }
}

impl Describes for Module {
    fn about(&self) -> &About {
        &self.about
    }

    fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.shape()
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ReaderModule for Module {
    type Module<'a> = Level<'a, Self>;
    type Feed<'a> = NoFeed;

    fn module(&self) -> Level<'_, Self> {
        Level(self)
    }

    fn feed(&self) -> NoFeed {
        NoFeed::new("a module inside the app takes its feed by `Module::attach`")
    }

    async fn recognise(&self, _: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        answer(self.guesses(&head))
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.jobs.begin(|| {
            let mut readers = self.readers.iter().map(|reader| (reader, reader.info()));
            let (reader, info) = readers.find(|(_, info)| info.id == request.reader).ok_or(JobErrorOwned::NoEntry)?;
            request.check(&info)?;
            Ok(Job::new(reader.as_ref(), request))
        })
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        poll_fn(|cx| self.jobs.poll_on(job, |job| job.poll_take(cx), Job::is_over)).await
    }

    async fn give(&self, _: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        self.jobs.go_on(job, |job| job.give(bytes), Job::is_over)
    }

    async fn read(&self, _: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        let read = |running: &mut Job| {
            let place = if wanted.recordings.is_empty() {
                None
            } else {
                Some(self.place.take(job)?)
            };
            running.read(wanted, place)
        };
        self.jobs.go_on(job, read, Job::is_over)
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        self.jobs.cancel(job.0);
        Ok(())
    }
}
