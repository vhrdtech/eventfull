//! One window of a home: what it asked, and what it is still to be told.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use eventfull_marks_api::limits::{ASKS_BYTES_MAX, MESSAGE_MAX, QUESTIONS_MAX, VIEWS_MAX};
use eventfull_marks_api::{
    AskId, At, Bye, CallEndOwned, CallId, CalledOwned, DownBodyOwned, DownOwned, HelloOwned, NewAskOwned, NewsOwned, PageEnd, PageOwned,
    QuestionAskOwned, QuestionEnd, QuestionId, QuestionPartOwned, Refusal, UpBodyOwned, UpOwned, ViewId, WantOwned,
};
use eventfull_query::Source;
use eventfull_source::link::{Arrivals, Departures, hello, speaks};
use eventfull_source::{NotTaken, Question};
use exact_units::Nanos;
use shrink_wrap::SerializeShrinkWrapOwned;

use crate::answerer::{Answerer, Giving};
use crate::calls::Calls;
use crate::count::Count;
use crate::grant::Grant;
use crate::home::{HomeLimits, Wake, call_end, encoded};
use crate::known::Moves;
use crate::pages::refused;
use crate::questions::{QuestionWork, Questions};

/// The bytes of an answer to a question in one message.
const PART_BYTES: usize = MESSAGE_MAX.get() as usize / 2;

/// The small messages that wait for room. A window that does more without taking any breaks the contract.
const DUE_MAX: usize = 256;

/// What a turn has of the home.
pub(crate) struct Turn<'a> {
    pub answerer: &'a Answerer,
    pub limits: &'a HomeLimits,
    pub now: Nanos<u64>,
}

/// An ask that is not answered yet.
#[derive(Debug)]
struct Asked {
    ask: NewAskOwned,
    bytes: usize,
    giving: Option<(Giving, At)>,
    /// How it is refused, known already
    refusal: Option<Refusal>,
}

#[derive(Debug)]
pub(crate) struct Peer {
    pub grant: Arc<Grant>,
    pub count: Count,
    pub calls: Calls,
    from: Arrivals<UpOwned>,
    to: Departures,
    /// The window said its hello
    is_here: bool,
    ends: Option<Bye>,
    /// Small ones, each at most once per thing that the window did and was not told of
    due: VecDeque<DownBodyOwned>,
    views: BTreeMap<ViewId, VecDeque<Asked>>,
    last_view: Option<ViewId>,
    asks_bytes: usize,
    last_ask: u64,
    moves: Moves,
    /// The version of the store that has them
    moved_at: u64,
    last_news: Option<Nanos<u64>>,
    questions: Questions,
    /// When the work on each began
    began: BTreeMap<QuestionId, Nanos<u64>>,
    /// Answers being sent, each from its place on
    answers: VecDeque<(QuestionId, Vec<u8>, usize)>,
    /// A part of an answer to a question went last, so a page goes next
    was_part: bool,
}

impl Peer {
    pub fn new(grant: Arc<Grant>, count: Count) -> Self {
        Self {
            grant,
            count,
            calls: Calls::default(),
            from: Arrivals::default(),
            to: Departures::default(),
            is_here: false,
            ends: None,
            due: VecDeque::new(),
            views: BTreeMap::new(),
            last_view: None,
            asks_bytes: 0,
            last_ask: 0,
            moves: Moves::default(),
            moved_at: 0,
            last_news: None,
            questions: Questions::default(),
            began: BTreeMap::new(),
            answers: VecDeque::new(),
            was_part: false,
        }
    }

    /// Forgets all that was asked, but for the last message.
    pub fn end(&mut self, why: Bye) {
        self.ends.get_or_insert(why);
        self.due.clear();
        self.views.clear();
        self.answers.clear();
        self.questions = Questions::default();
        self.calls = Calls::default();
        self.moves = Moves::default();
    }

    /// Takes the message in `bytes`.
    pub fn take(&mut self, bytes: &[u8]) {
        if self.ends.is_none() && self.try_take(bytes).is_none() {
            self.end(Bye::Broken);
        }
    }

    /// None when it breaks the contract.
    fn try_take(&mut self, bytes: &[u8]) -> Option<()> {
        let message = UpOwned::read(bytes).ok()?;
        self.from.take(message.number, message, bytes.len()).ok()?;
        while let Some((message, _)) = self.from.come() {
            self.to.taken(message.taken).ok()?;
            match message.body {
                UpBodyOwned::Hello(hello) if !self.is_here => self.begin(&hello),
                _ if !self.is_here => return None,
                UpBodyOwned::Hello(_) => return None,
                UpBodyOwned::Want(want) => self.want(want)?,
                UpBodyOwned::Question(question) => self.question(question),
                UpBodyOwned::Stop(id) => self.stop(id),
                UpBodyOwned::Call(call) => {
                    let taken = if self.grant.call {
                        self.calls.call(call.id, &call.bytes)
                    } else {
                        Err(NotTaken::NotAllowed)
                    };
                    match taken {
                        Ok(()) => {}
                        Err(NotTaken::NotAllowed) => self.called(call.id, CallEndOwned::NotAllowed),
                        Err(_) => self.called(call.id, CallEndOwned::Busy),
                    }
                }
                // one of a later revision is passed over
                UpBodyOwned::Taken | UpBodyOwned::Unknown(_) => {}
            }
            if self.ends.is_some() {
                break;
            }
        }
        (self.due.len() <= DUE_MAX).then_some(())
    }

    fn begin(&mut self, from: &HelloOwned) {
        if !speaks(from) {
            return self.end(Bye::OtherLine);
        }
        self.to.agree(from);
        self.is_here = true;
        // none of what moved before is news to it
        self.moves = Moves::default();
        let hello = hello(Some(self.count.session()), self.grant.may());
        self.due.push_back(DownBodyOwned::Hello(hello));
    }

    fn want(&mut self, want: WantOwned) -> Option<()> {
        let mut view = self.views.remove(&want.view).unwrap_or_default();
        view.retain(|a| want.keep.contains(&a.ask.id));
        if !want.asks.is_empty() && self.views.len() >= VIEWS_MAX {
            return None;
        }
        for ask in want.asks {
            // a number is never used again
            if ask.id.0 <= self.last_ask {
                return None;
            }
            self.last_ask = ask.id.0;
            let bytes = ask.to_ww_bytes_owned().map_or(usize::MAX, |b| b.len());
            let refusal = ask.ask.check().err().map(|bad| bad.refusal());
            view.push_back(Asked { ask, bytes, giving: None, refusal });
        }
        if !view.is_empty() {
            self.views.insert(want.view, view);
        }
        // one too many is not kept, but for its number
        self.asks_bytes = 0;
        for asked in self.views.values_mut().flatten() {
            let bytes = self.asks_bytes.saturating_add(asked.bytes);
            if asked.giving.is_none() && bytes > ASKS_BYTES_MAX {
                asked.ask = NewAskOwned {
                    id: asked.ask.id,
                    held: vec![],
                    ask: eventfull_marks_api::AskOwned::Project,
                };
                (asked.bytes, asked.refusal) = (0, Some(Refusal::TooMuch));
            } else {
                self.asks_bytes = bytes;
            }
        }
        Some(())
    }

    fn question(&mut self, ask: QuestionAskOwned) {
        let question = Question { text: ask.question, items: ask.items, values: ask.values };
        let end = match self.grant.may().question {
            false => Err(QuestionEnd::NotAllowed),
            true if self.questions.open().count() + self.answers.len() >= QUESTIONS_MAX => Err(QuestionEnd::Busy),
            true => self.questions.ask(ask.id, question).map_err(|why| match why {
                NotTaken::TooLarge => QuestionEnd::TooLarge,
                _ => QuestionEnd::Busy,
            }),
        };
        if let Err(end) = end {
            self.answered(ask.id, end);
        }
    }

    fn answered(&mut self, id: QuestionId, end: QuestionEnd) {
        self.due.push_back(DownBodyOwned::Question(QuestionPartOwned { id, end, bytes: vec![] }));
    }

    fn called(&mut self, id: CallId, end: CallEndOwned) {
        self.due.push_back(DownBodyOwned::Called(CalledOwned { id, end }));
    }

    fn stop(&mut self, id: QuestionId) {
        self.questions.stop(id);
        self.began.remove(&id);
        self.answers.retain(|(of, ..)| *of != id);
    }

    /// Something that the window may see moved; version `version` of the store has it.
    pub fn moved(&mut self, moves: Moves, version: u64) {
        if !moves.is_none() {
            self.count.changed(version);
            self.moved_at = version;
            self.moves.join(moves);
        }
    }

    /// The window may do what `grant` says from now on. What it was still to get of what it asked before is dropped.
    pub fn regrant(&mut self, grant: Arc<Grant>, count: Count, version: u64) {
        if grant.is_nothing() {
            // a right that is gone ends the link; one who never had any stays, and gets nothing
            self.grant = grant;
            return self.end(Bye::Closed);
        }
        let may = (self.grant.may(), grant.may());
        (self.grant, self.count) = (grant, count);
        if !self.is_here || self.ends.is_some() {
            return;
        }
        for asked in self.views.values_mut().flatten() {
            if asked.giving.take().is_some() {
                asked.refusal = Some(Refusal::VersionGone);
            }
        }
        if may.0 != may.1 {
            self.due.push_back(DownBodyOwned::May(may.1));
        }
        if !may.1.question {
            let open: Vec<_> = self.questions.open().chain(self.answers.iter().map(|(id, ..)| *id)).collect();
            for id in open {
                self.stop(id);
                self.answered(id, QuestionEnd::NotAllowed);
            }
        }
        if !may.1.call {
            while let Some(call) = self.calls.came() {
                self.calls.forget(call.id);
                self.called(call.id, CallEndOwned::NotAllowed);
            }
        }
        // whatever it has may be another for it now
        (self.moves, self.moved_at, self.last_news) = (Moves::any(), version, None);
    }

    /// When news or the end of a question are due.
    pub fn due(&self, limits: &HomeLimits) -> Option<Nanos<u64>> {
        let after = |from: Nanos<u64>, time: Nanos<u64>| Nanos::new(from.get().saturating_add(time.get()));
        let news = self.last_news.filter(|_| !self.moves.is_none()).map(|last| after(last, limits.news_every));
        let questions = self.began.values().min().map(|began| after(*began, limits.question_time));
        news.into_iter().chain(questions).min()
    }

    pub fn work(&mut self, source: &Arc<Source>, wake: &Wake, now: Nanos<u64>) -> Option<QuestionWork> {
        let wake = Arc::clone(wake);
        let done = move || {
            let wake = wake.lock().expect("no panic while it is held").clone();
            if let Some(wake) = wake {
                wake();
            }
        };
        let work = self.questions.work(source, Some(Arc::new(done)))?;
        self.began.insert(work.id(), now);
        Some(work)
    }

    /// The next message, and whether it is the last.
    pub fn next_message(&mut self, turn: &Turn<'_>) -> Option<(Vec<u8>, bool)> {
        let body = match self.ends {
            Some(why) => DownBodyOwned::Bye(why),
            None => self.next_body(turn).or_else(|| self.from.is_tell_due().then_some(DownBodyOwned::Taken))?,
        };
        let down = DownOwned { number: self.to.number(), taken: self.from.tell(), body };
        let bytes = encoded(&down);
        debug_assert!(bytes.len() <= MESSAGE_MAX.get() as usize, "every message is made to fit");
        self.to.sent(bytes.len());
        Some((bytes, self.ends.is_some()))
    }

    fn next_body(&mut self, turn: &Turn<'_>) -> Option<DownBodyOwned> {
        self.end_questions(turn);
        if !self.is_here || !self.to.has_room() {
            return None;
        }
        if let Some(body) = self.due.pop_front() {
            return Some(body);
        }
        if let Some((id, end)) = self.calls.next_end() {
            let end = call_end(end)?;
            return Some(DownBodyOwned::Called(CalledOwned { id, end }));
        }
        if let Some(news) = self.news(turn) {
            return Some(DownBodyOwned::News(news));
        }
        if self.was_part
            && let Some(page) = self.page(turn)
        {
            self.was_part = false;
            return Some(DownBodyOwned::Page(page));
        }
        if let Some(part) = self.part() {
            self.was_part = true;
            return Some(DownBodyOwned::Question(part));
        }
        self.page(turn).map(DownBodyOwned::Page)
    }

    fn news(&mut self, turn: &Turn<'_>) -> Option<NewsOwned> {
        let wait = self.last_news.map_or(0, |l| l.get().saturating_add(turn.limits.news_every.get()));
        if self.moves.is_none() || turn.now.get() < wait {
            return None;
        }
        self.last_news = Some(turn.now);
        let at = self.count.now(self.moved_at);
        Some(std::mem::take(&mut self.moves).news(at))
    }

    /// Stops what took too long, and takes the answers that are there.
    fn end_questions(&mut self, turn: &Turn<'_>) {
        for id in self.questions.open().collect::<Vec<_>>() {
            if let Some(answer) = self.questions.take(id) {
                self.began.remove(&id);
                match answer {
                    Ok(text) => self.answers.push_back((id, text.into_bytes(), 0)),
                    Err(end) => self.answered(id, end),
                }
            } else if self
                .began
                .get(&id)
                .is_some_and(|b| turn.now.get().saturating_sub(b.get()) >= turn.limits.question_time.get())
            {
                self.stop(id);
                self.answered(id, QuestionEnd::Stopped);
            }
        }
    }

    fn part(&mut self) -> Option<QuestionPartOwned> {
        let (id, text, from) = self.answers.pop_front()?;
        let rest = text.get(from..).unwrap_or_default();
        let bytes = rest.iter().take(PART_BYTES).copied().collect::<Vec<u8>>();
        let to = from + bytes.len();
        let end = if to < text.len() {
            self.answers.push_back((id, text, to));
            QuestionEnd::More
        } else {
            QuestionEnd::Whole
        };
        Some(QuestionPartOwned { id, end, bytes })
    }

    /// The next page, of the first ask of the view whose turn it is.
    fn page(&mut self, turn: &Turn<'_>) -> Option<PageOwned> {
        let after = self.views.keys().find(|v| Some(**v) > self.last_view);
        let view = *after.or_else(|| self.views.keys().next())?;
        self.last_view = Some(view);
        let asks = self.views.get_mut(&view)?;
        let asked = asks.front_mut()?;
        let page = give(asked, &self.grant, &self.count, turn);
        if page.end != PageEnd::More {
            self.asks_bytes = self.asks_bytes.saturating_sub(asked.bytes);
            asks.pop_front();
            if asks.is_empty() {
                self.views.remove(&view);
            }
        }
        Some(page)
    }
}

/// The next page of the answer to `asked`.
fn give(asked: &mut Asked, grant: &Grant, count: &Count, turn: &Turn<'_>) -> PageOwned {
    let id: AskId = asked.ask.id;
    let store_at = turn.answerer.at();
    if let Some(why) = asked.refusal {
        return refused(id, count.now(store_at.version), why);
    }
    let Some((giving, at)) = &mut asked.giving else {
        let mut giving = turn.answerer.begin(id, &asked.ask.ask, &asked.ask.held, turn.now, grant);
        let page = turn.answerer.next(&mut giving, turn.now);
        let Some(mut page) = page else {
            return refused(id, count.now(store_at.version), Refusal::Failed);
        };
        page.at = count.read_at(page.at.version);
        asked.giving = Some((giving, page.at));
        return page;
    };
    match turn.answerer.next(giving, turn.now) {
        Some(page) => PageOwned { at: *at, ..page },
        None => refused(id, *at, Refusal::VersionGone),
    }
}
