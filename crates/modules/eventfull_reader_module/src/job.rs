//! A reader that runs, between the host's calls and its work.

use core::mem;
use core::task::{Context, Poll, Waker, ready};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_feed::Carrier;
use eventfull_feed_api::{AttachOwned, FeedErrorOwned};
use eventfull_module_api::misleads;
use eventfull_module_kit::{Result, Talk, Turn, failed, own_fault};
use eventfull_reader_api::{
    FoundOwned, JobCheck, LeftOutOwned, NextOwned, PartOwned, PartShapeOwned, ReadBreach, RecordingOwned, RequestOwned, RestOwned,
    SIGNAL_TEXT_MAX, StartOwned, StepOwned, WantedOwned, WantedRecordingOwned,
};
use eventfull_table_api::{
    ConditionOwned, ConditionValueOwned, JobErrorOwned, JobId, KindOwned, NAME_MAX, NoteOwned, SENTENCE_MAX, is_text, name, sentence,
};
use exact_units::Ppm;
use ww_tape::bank::LevelsDefOwned;
use ww_tape::{TrackKindOwned, TrackNum};

use crate::desk::{Answer, Question};
use crate::feed::{Feed, Track, Written, faulty};
use crate::{Desk, Reader};

/// The one job of a module that writes recordings: the feed carries one at a time.
#[derive(Debug, Clone, Default)]
pub(crate) struct Place(Arc<Mutex<Option<JobId>>>);

/// Held by the job that has the [Place]. It is free again when that job is gone, however it ends.
#[derive(Debug)]
pub(crate) struct Taken(Place);

impl Place {
    /// Takes the place for `job`.
    pub fn take(&self, job: JobId) -> Result<Taken> {
        let mut held = self.lock();
        if held.is_some() {
            return Err(JobErrorOwned::Busy { jobs_max: 1 });
        }
        *held = Some(job);
        Ok(Taken(self.clone()))
    }

    /// Who has it.
    pub fn job(&self) -> Option<JobId> {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, Option<JobId>> {
        // it holds one value, which is whole also after a panic
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        *self.0.lock() = None;
    }
}

/// What the host's next `take` brings the work.
#[derive(Debug)]
enum Due {
    /// Its start.
    Start,
    /// That it goes on.
    GoOn,
    /// The recording at this place, once a feed is attached for it.
    Open(u16, BTreeMap<TrackNum, Track>),
    /// That there is room, once the frames are taken.
    Room,
}

/// A running reader.
#[derive(Debug)]
pub(crate) struct Job {
    talk: Talk<Question, Answer, Result<RestOwned>>,
    check: JobCheck,
    due: Due,
    wanted: Vec<WantedRecordingOwned>,
    /// The recording that is being written.
    feed: Option<Feed>,
    /// Whether a recording was opened: no row comes after it.
    has_opened: bool,
    /// How much was done at the last rest.
    done: Option<Ppm<u32>>,
    /// The call of `take` that waits for a count of frames.
    waiting: Option<Waker>,
    place: Option<Taken>,
}

/// A call that waits for the job gets its answer: the job is no more.
impl Drop for Job {
    fn drop(&mut self) {
        // the place is free before anybody hears of it
        self.place = None;
        self.waiting.take().into_iter().for_each(Waker::wake);
    }
}

impl Job {
    pub(crate) fn new(reader: &dyn Reader, request: RequestOwned) -> Self {
        let size = request.file.size;
        let talk = Talk::new(|line| reader.read(request, Desk::new(size, line)));
        Self {
            talk,
            check: JobCheck::new(size),
            due: Due::Start,
            wanted: Vec::new(),
            feed: None,
            has_opened: false,
            done: None,
            waiting: None,
            place: None,
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.check.is_over()
    }

    /// The host calls `take`. After `Next::Room` the count that the host saw may still be on its way.
    pub(crate) fn poll_take(&mut self, cx: &mut Context<'_>) -> Poll<Result<StepOwned>> {
        if let Some(feed) = &mut self.feed {
            self.waiting = Some(cx.waker().clone());
            ready!(feed.poll_taken(cx, &mut self.check))?;
            self.waiting = None;
        }
        Poll::Ready(self.take())
    }

    fn take(&mut self) -> Result<StepOwned> {
        self.check.take()?;
        match mem::replace(&mut self.due, Due::GoOn) {
            Due::Start => {}
            Due::GoOn => self.talk.answer(Answer::GoOn),
            Due::Open(recording, _) => {
                return Err(faulty(&format!("recording {recording} could not be defined")));
            }
            Due::Room => {
                if self.feed.as_ref().is_some_and(Feed::is_over) {
                    self.feed = None;
                } else if let Some(step) = self.room()? {
                    return self.answered(step);
                }
                self.talk.answer(Answer::GoOn);
            }
        }
        self.go()
    }

    pub(crate) fn give(&mut self, bytes: Vec<u8>) -> Result<StepOwned> {
        self.check.give(bytes.len())?;
        self.talk.answer(Answer::Bytes(bytes));
        self.go()
    }

    pub(crate) fn read(&mut self, wanted: WantedOwned, place: Option<Taken>) -> Result<StepOwned> {
        self.check.read(&wanted)?;
        self.place = place;
        self.wanted.clone_from(&wanted.recordings);
        self.talk.answer(Answer::Wanted(wanted));
        self.go()
    }

    /// The host attaches `carrier` for the recording that was opened.
    pub(crate) fn attach(&mut self, request: &AttachOwned, carrier: Box<dyn Carrier>) -> core::result::Result<(), FeedErrorOwned> {
        let refused = |why: &str| FeedErrorOwned::Refused(why.to_owned());
        request.check().map_err(|e| FeedErrorOwned::Bad(e.to_string()))?;
        if !request.inputs.is_empty() || !request.go_on.is_empty() {
            return Err(FeedErrorOwned::Bad(
                "a reader takes no tracks, and gives a recording once, from its start".to_owned(),
            ));
        }
        let Due::Open(recording, tracks) = &self.due else {
            return Err(refused(NOTHING_OPEN));
        };
        let recording = *recording;
        let found = self.check.found().and_then(|found| found.recordings.get(usize::from(recording)));
        let said = found.cloned().ok_or_else(|| refused(NOTHING_OPEN))?;
        let holds = said.tracks.iter().map(|track| (track.def.number, tracks.get(&track.def.number).map(Track::holds)));
        let holds = holds.collect();
        let told = |error: JobErrorOwned| FeedErrorOwned::Refused(error.with_sentences().to_string());
        let feed = Feed::begin((recording, &said), tracks.clone(), request, carrier).map_err(told)?;
        self.check.attached(request.number).map_err(|e| FeedErrorOwned::Bad(e.to_string()))?;
        feed.defined(&said, &mut self.check).map_err(told)?;
        self.feed = Some(feed);
        self.talk.answer(Answer::Opened(holds));
        self.due = Due::Start;
        Ok(())
    }

    /// The step that tells the host to take frames first. None where there is room for more.
    fn room(&mut self) -> Result<Option<StepOwned>> {
        let Some(feed) = &mut self.feed else { return Ok(None) };
        let until = feed.send(&mut self.check)?;
        Ok(until.map(|until| next(NextOwned::Room { until, done: self.done })))
    }

    /// Whether no recording is being written: only then may the work go on to something else.
    fn has_finished(&self) -> Result<()> {
        match &self.feed {
            Some(feed) => Err(faulty(&format!("it leaves recording {} without `Recording::finish`", feed.recording()))),
            None => Ok(()),
        }
    }

    /// The tracks of the recording at `place` that are wanted.
    fn tracks(&self, place: u16) -> Result<BTreeMap<TrackNum, Track>> {
        let found = self.check.found().and_then(|found| found.recordings.get(usize::from(place)));
        let wanted = self.wanted.iter().find(|wanted| wanted.recording == place);
        let (Some(found), Some(wanted)) = (found, wanted) else {
            return Err(faulty(&format!("it opens recording {place}, which nobody wants")));
        };
        let tracks = found.tracks.iter().filter(|track| wanted.tracks.contains(&track.def.number));
        tracks.map(|track| Ok((track.def.number, Track::new(&track.def)?))).collect()
    }

    /// Lets the work go on to its next question that needs the host.
    fn go(&mut self) -> Result<StepOwned> {
        loop {
            let turn = self.talk.go();
            if let Some(step) = self.turned(turn)? {
                return self.answered(step);
            }
            self.talk.answer(Answer::GoOn);
        }
    }

    /// The step for where the work came to rest. None where it can go on at once.
    fn turned(&mut self, turn: Turn<Question, Result<RestOwned>>) -> Result<Option<StepOwned>> {
        let question = match turn {
            Turn::Asked(question) => question,
            Turn::Done(end) => {
                let mut rest = end?;
                self.has_finished()?;
                shown_texts(&mut rest.notes, &mut rest.left_out);
                return Ok(Some(next(NextOwned::Done(rest))));
            }
            Turn::Stuck => return Err(failed("The module is faulty: its work waits for something that is not the app.")),
        };
        match question {
            Question::Bytes(ask) => Ok(Some(next(NextOwned::Give(ask)))),
            Question::Choose(mut found) => {
                self.has_finished()?;
                shown(&mut found);
                Ok(Some(next(NextOwned::Choose(found))))
            }
            Question::Give(block) => {
                self.has_finished()?;
                if self.has_opened {
                    return Err(faulty("it gives rows after a recording, and all rows come before the first one"));
                }
                Ok(Some(StepOwned { block: Some(block), next: NextOwned::Take { done: None } }))
            }
            Question::Rest(done) => self.rest(done),
            Question::Open(recording) => self.open(recording).map(Some),
            Question::Write(track, what) => self.write(track, what),
            Question::Wrong(error) => Err(error),
            Question::Finish => self.finish(),
        }
    }

    fn open(&mut self, recording: u16) -> Result<StepOwned> {
        self.has_finished()?;
        let tracks = self.tracks(recording)?;
        self.has_opened = true;
        self.due = Due::Open(recording, tracks);
        Ok(next(NextOwned::Open { recording }))
    }

    fn write(&mut self, track: TrackNum, what: Written) -> Result<Option<StepOwned>> {
        let feed = self.feed.as_mut().ok_or_else(no_recording)?;
        feed.write(track, what, &mut self.check)?;
        if feed.is_due() { self.room() } else { Ok(None) }
    }

    fn finish(&mut self) -> Result<Option<StepOwned>> {
        self.feed.as_mut().ok_or_else(no_recording)?.finish(&mut self.check)?;
        self.room()
    }

    /// The step where the work rests. What was written goes out, so that the app sees how far the work is.
    fn rest(&mut self, done: Option<Ppm<u32>>) -> Result<Option<StepOwned>> {
        self.done = done;
        if let Some(step) = self.room()? {
            return Ok(Some(step));
        }
        if let Some(feed) = &self.feed {
            feed.count(&mut self.check)?;
        }
        Ok(Some(next(NextOwned::Take { done })))
    }

    /// Checks `step`. An answer that breaks the contract never leaves the module.
    fn answered(&mut self, step: StepOwned) -> Result<StepOwned> {
        match step.next {
            NextOwned::Room { .. } => self.due = Due::Room,
            NextOwned::Take { .. } => self.due = Due::GoOn,
            _ => {}
        }
        self.check.step(&step).map_err(fault)?;
        Ok(step)
    }
}

/// Why an attach is refused that no recording waits for.
const NOTHING_OPEN: &str = "no recording waits for a feed";

fn no_recording() -> JobErrorOwned {
    faulty("it writes without a recording")
}

fn next(next: NextOwned) -> StepOwned {
    StepOwned { block: None, next }
}

/// What is told where the author's own code is about to break the contract.
pub(crate) fn fault(breach: ReadBreach) -> JobErrorOwned {
    match breach {
        ReadBreach::Table(breach) => own_fault(breach),
        other => faulty(&other.to_string()),
    }
}

/// Makes the texts of `found` fit to be shown: they come from the file.
fn shown(found: &mut FoundOwned) {
    found.parts.iter_mut().for_each(shown_part);
    found.recordings.iter_mut().for_each(shown_recording);
    shown_texts(&mut found.notes, &mut found.left_out);
}

/// The names, units and conditions of a part. One that fits stays as the file has it; a blank name stays blank.
fn shown_part(part: &mut PartOwned) {
    fit_name(&mut part.name);
    shown_conditions(&mut part.conditions);
    match &mut part.shape {
        PartShapeOwned::Table { columns, .. } => {
            for column in columns {
                fit_name(&mut column.name);
                fit_name(&mut column.unit);
                if let KindOwned::Choice { choices } = &mut column.kind {
                    choices.iter_mut().for_each(fit_name);
                }
            }
        }
        PartShapeOwned::Grid { axes, cells } => {
            for axis in axes {
                fit_name(&mut axis.name);
                fit_name(&mut axis.unit);
            }
            fit_name(&mut cells.name);
            fit_name(&mut cells.unit);
        }
        PartShapeOwned::Unknown(_) => {}
    }
}

/// The texts of a recording. Those of its tracks stay as they are where they can be shown: they tell one track from another.
fn shown_recording(recording: &mut RecordingOwned) {
    fit_name(&mut recording.name);
    shown_conditions(&mut recording.conditions);
    if let Some(StartOwned::Local { zone, .. }) = &mut recording.start {
        // a blank zone says nothing
        zone.iter_mut().for_each(fit_name);
        *zone = zone.take().filter(|zone| !zone.is_empty());
    }
    for found in &mut recording.clocks {
        fit_name(&mut found.clock.label);
    }
    for track in &mut recording.tracks {
        fit_name(&mut track.def.label);
        for dimension in &mut track.def.dimensions {
            fit_text(&mut dimension.name);
            fit_text(&mut dimension.value);
        }
        if let TrackKindOwned::Levels(bank) = &mut track.def.kind {
            shown_bank(bank);
        }
    }
}

/// The names of a bank: of its signals, the scopes they stand in, and their values.
fn shown_bank(bank: &mut LevelsDefOwned) {
    let scopes = bank.scopes.iter_mut().flat_map(|scope| [&mut scope.name, &mut scope.kind]);
    let values = bank.value_names.iter_mut().flat_map(|values| &mut values.names).map(|value| &mut value.name);
    let signals = bank.signals.iter_mut().map(|signal| &mut signal.type_name);
    let names = bank.names.iter_mut().map(|name| &mut name.name);
    for text in signals.chain(scopes).chain(names).chain(values) {
        fit_text(text);
        if text.len() > SIGNAL_TEXT_MAX {
            text.truncate(text.floor_char_boundary(SIGNAL_TEXT_MAX));
        }
    }
}

/// Leaves out of `text` what misleads. Any other text stays as it is.
fn fit_text(text: &mut String) {
    if text.contains(misleads) {
        *text = text.replace(misleads, " ");
    }
}

fn shown_conditions(conditions: &mut [ConditionOwned]) {
    for condition in conditions {
        fit_name(&mut condition.name);
        match &mut condition.value {
            ConditionValueOwned::Text(text) if !is_text(text, SENTENCE_MAX) => *text = sentence(text),
            ConditionValueOwned::Number { unit, .. } => fit_name(unit),
            _ => {}
        }
    }
}

fn fit_name(text: &mut String) {
    if !is_text(text, NAME_MAX) {
        *text = name(text);
    }
}

fn shown_texts(notes: &mut [NoteOwned], left_out: &mut [LeftOutOwned]) {
    for note in notes {
        note.text = sentence(&note.text);
    }
    for one in left_out {
        one.text = sentence(&one.text);
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use eventfull_reader_api::{
        FileHeadOwned, FileInfoOwned, FoundOwned, NextOwned, PartOwned, PartShapeOwned, ReaderInfoOwned, RequestOwned, RestOwned,
        SIGNAL_TEXT_MAX, Sure,
    };
    use eventfull_table_api::{ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, NAME_MAX, Role, Stored};
    use shrink_wrap::prelude::UNib32;
    use ww_tape::bank::{LevelsDefOwned, ScopeDefOwned, SignalNameOwned};

    use super::{Job, shown_bank};
    use crate::{Desk, Reader, Result, Work, only};

    /// Says a file holds texts that cannot be shown as they are.
    struct Untidy;

    impl Reader for Untidy {
        fn info(&self) -> ReaderInfoOwned {
            ReaderInfoOwned {
                id: "untidy".to_owned(),
                label: "Untidy".to_owned(),
                about: "Says texts of a file.".to_owned(),
                extensions: vec![],
                signatures: vec![],
                settings: vec![],
            }
        }

        fn recognise(&self, _file: &FileHeadOwned) -> Option<(Sure, String)> {
            None
        }

        fn read(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<RestOwned>> {
            Box::pin(async move {
                let column = ColumnOwned {
                    name: "load\tcurrent".to_owned(),
                    unit: "m\nA".to_owned(),
                    role: Role::Measured,
                    kind: KindOwned::Number { stored: Stored::F64 },
                };
                let condition = ConditionOwned {
                    name: "c".repeat(NAME_MAX + 1),
                    value: ConditionValueOwned::Text("two\r\nlines".to_owned()),
                };
                let shape = PartShapeOwned::Table { columns: vec![column], rows: Some(0) };
                let part = PartOwned {
                    name: "Sweep\u{202e}".to_owned(),
                    conditions: vec![condition],
                    shape,
                };
                desk.choose(only(part)).await;
                Ok(RestOwned::default())
            })
        }
    }

    #[test]
    fn names_of_a_bank_are_made_fit_to_be_shown() {
        let long = "\u{e9}".repeat(SIGNAL_TEXT_MAX);
        let mut bank = LevelsDefOwned {
            signals: vec![],
            scopes: vec![ScopeDefOwned { parent: UNib32(0), name: long, kind: "mod\nule".to_owned() }],
            names: vec![SignalNameOwned {
                signal: UNib32(0),
                scope: UNib32(1),
                name: "clk\u{202e} ".to_owned(),
                range: None,
            }],
            value_names: vec![],
            early: 0,
        };
        shown_bank(&mut bank);
        assert_eq!((bank.scopes[0].name.len(), bank.scopes[0].kind.as_str()), (SIGNAL_TEXT_MAX, "mod ule"));
        assert_eq!(bank.names[0].name, "clk  ", "what does not mislead stays");
    }

    #[test]
    fn texts_of_a_file_are_made_fit_to_be_shown() {
        let request = RequestOwned {
            reader: "untidy".to_owned(),
            file: FileInfoOwned { name: "a".to_owned(), size: 0 },
            settings: vec![],
        };
        let step = Job::new(&Untidy, request).take().expect("the file is not refused");
        let NextOwned::Choose(FoundOwned { parts, .. }) = step.next else {
            panic!("no parts: {:?}", step.next);
        };
        let PartShapeOwned::Table { columns, .. } = &parts[0].shape else {
            panic!("no table");
        };
        assert_eq!((columns[0].name.as_str(), columns[0].unit.as_str()), ("load current", "m A"));
        assert_eq!(parts[0].name, "Sweep ");
        assert!(parts[0].conditions[0].name.len() <= NAME_MAX);
        assert_eq!(parts[0].conditions[0].value, ConditionValueOwned::Text("two  lines".to_owned()));
    }
}
