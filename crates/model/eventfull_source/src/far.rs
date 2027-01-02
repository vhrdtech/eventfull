//! A project on another PC, asked over a link that the application carries.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_marks_api::limits::{ANSWER_MAX, CALL_MAX, CALLS_MAX, MESSAGE_MAX, QUESTION_MAX, QUESTIONS_MAX, VIEWS_MAX};
use eventfull_marks_api::{
    AskId, AskOwned, At, Bye, CallAskOwned, CallEndOwned, CallId, CalledOwned, DownBodyOwned, DownOwned, HelloOwned, May, NewAskOwned,
    NewsOwned, PageOwned, QuestionAskOwned, QuestionEnd, QuestionId, QuestionPartOwned, Refusal, SessionId, UpBodyOwned, UpOwned, ViewId,
    WantOwned,
};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;

use crate::answer::Answer;
use crate::collect::Collect;
use crate::link::{Arrivals, Departures, hello, speaks};
use crate::news::{NewsLog, Seen, concerns};
use crate::source::{CallGot, Got, Here, LinkState, NotTaken, Question, QuestionGot, ViewSource, asks_of};

/// New asks in one message: they stay far below what a message may be, one alone excepted.
const ASKS_BYTES: usize = MESSAGE_MAX.get() as usize / 2;

/// A [ViewSource] over a link.
///
/// It has no socket, thread or clock: the application carries its messages, both ways, and says when the link is
/// there and when it is lost. What was answered stays while the link is lost, and is asked for again after.
///
/// The link may be late, and may give a message twice or out of order. One that loses a message is to be closed.
#[derive(Default)]
pub struct FarSource(Mutex<State>);

type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    link: Option<Link>,
    /// Why there is no link
    ended: Option<Bye>,
    was_connected: bool,
    session: Option<SessionId>,
    views: BTreeMap<ViewId, Vec<Arc<AskOwned>>>,
    answers: HashMap<Arc<AskOwned>, Kept>,
    log: NewsLog,
    /// The number of the last ask, question or call
    numbers: u64,
    questions: BTreeMap<QuestionId, Asked>,
    calls: BTreeMap<CallId, Called>,
    wake: Option<Wake>,
}

/// One link, from its first message to its end.
#[derive(Default)]
struct Link {
    from: Arrivals<DownOwned>,
    to: Departures,
    has_begun: bool,
    /// From the other side's first message on
    may: Option<May>,
    /// To be sent as soon as there is room
    due: VecDeque<UpBodyOwned>,
    /// Views whose wants the other side does not know yet
    changed: BTreeSet<ViewId>,
}

/// The answer to an ask that a view wants.
struct Kept {
    /// The view that it is asked for
    by: ViewId,
    at: Option<At>,
    answer: Option<Arc<Answer>>,
    is_old: bool,
    coming: Option<Coming>,
}

/// An answer on its way.
struct Coming {
    id: AskId,
    pages: Collect,
    /// Something it may hold moved since it was asked for
    is_old: bool,
}

enum Asked {
    Coming(Vec<u8>),
    Ended(QuestionGot),
}

enum Called {
    /// Not sent yet
    Due,
    Sent,
    Ended(CallGot),
}

impl std::fmt::Debug for FarSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FarSource").field("link", &self.link()).finish_non_exhaustive()
    }
}

impl FarSource {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("no panic while it is held")
    }

    /// Calls what [on_news](ViewSource::on_news) set, without the lock: it may ask at once.
    fn wake(&self) {
        let wake = self.lock().wake.clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    /// A new link is there; one before it is lost. Its first message is to be sent next.
    pub fn connected(&self) {
        let mut state = self.lock();
        state.lose();
        (state.link, state.ended) = (Some(Link::default()), None);
        drop(state);
        self.wake();
    }

    /// The link is lost.
    pub fn disconnected(&self) {
        self.lock().lose();
        self.wake();
    }

    /// Takes a message of the other side. One that breaks the contract ends the link: [link](ViewSource::link) says
    /// so then, and the application closes it.
    pub fn message_came(&self, bytes: &[u8]) {
        let mut state = self.lock();
        if state.link.is_none() {
            return;
        }
        if state.take(bytes).is_none() {
            state.end(Bye::Broken);
        }
        drop(state);
        self.wake();
    }

    /// The next message to send; None while there is none. There may be one after each call of this source, and after
    /// each message that came.
    pub fn next_message(&self) -> Option<Vec<u8>> {
        self.lock().next_message()
    }
}

impl State {
    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    /// The link is gone, and with it all that was on its way.
    fn lose(&mut self) {
        self.link = None;
        #[expect(clippy::iter_over_hash_type, reason = "each is changed by itself, in any order")]
        for kept in self.answers.values_mut() {
            (kept.coming, kept.is_old) = (None, true);
        }
        for asked in self.questions.values_mut().filter(|a| matches!(a, Asked::Coming(_))) {
            *asked = Asked::Ended(QuestionGot::Lost);
        }
        for call in self.calls.values_mut() {
            match call {
                Called::Due => *call = Called::Ended(CallGot::NotTaken(NotTaken::Away)),
                Called::Sent => *call = Called::Ended(CallGot::Unknown),
                Called::Ended(_) => {}
            }
        }
    }

    fn end(&mut self, why: Bye) {
        self.lose();
        self.ended = Some(why);
    }

    /// None when the other side broke the contract.
    fn take(&mut self, bytes: &[u8]) -> Option<()> {
        let message = DownOwned::read(bytes).ok()?;
        let link = self.link.as_mut()?;
        link.from.take(message.number, message, bytes.len()).ok()?;
        while let Some(link) = &mut self.link
            && let Some((message, bytes)) = link.from.come()
        {
            link.to.taken(message.taken).ok()?;
            self.message(message.body, bytes)?;
        }
        Some(())
    }

    fn message(&mut self, body: DownBodyOwned, bytes: usize) -> Option<()> {
        let link = self.link.as_mut()?;
        match body {
            DownBodyOwned::Hello(hello) if link.may.is_none() => return self.begin(&hello),
            // a home that is full, or can't speak with this side, says so first
            DownBodyOwned::Bye(why) => self.end(why),
            DownBodyOwned::Hello(_) => return None,
            // one of a later revision is passed over
            DownBodyOwned::Taken | DownBodyOwned::Unknown(_) => {}
            _ if link.may.is_none() => return None,
            DownBodyOwned::May(may) => link.may = Some(may),
            DownBodyOwned::Page(page) => return self.page(page, bytes),
            DownBodyOwned::News(news) => self.news(&news),
            DownBodyOwned::Question(part) => return self.part(part),
            DownBodyOwned::Called(called) => self.called(called),
        }
        Some(())
    }

    fn begin(&mut self, hello: &HelloOwned) -> Option<()> {
        if !speaks(hello) {
            self.end(Bye::OtherLine);
            return Some(());
        }
        let session = hello.session?;
        let link = self.link.as_mut()?;
        link.to.agree(hello);
        link.may = Some(hello.may);
        link.changed = self.views.keys().copied().collect();
        (self.session, self.was_connected) = (Some(session), true);
        // what moved while there was no link is told by nobody; the version comes with the first answer
        self.log.add_any(At { session, version: 0 });
        Some(())
    }

    fn page(&mut self, page: PageOwned, bytes: usize) -> Option<()> {
        let of = |k: &&mut Kept| k.coming.as_ref().is_some_and(|c| c.id == page.ask);
        let Some(kept) = self.answers.values_mut().find(of) else {
            // of an ask that was dropped meanwhile
            return (page.ask.0 <= self.numbers).then_some(());
        };
        let coming = kept.coming.as_mut()?;
        let Some((at, answer)) = coming.pages.take(page, Bytes::new(bytes as u64)).ok()? else {
            return Some(());
        };
        let passes = matches!(answer.refused(), Some(Refusal::Moving | Refusal::VersionGone));
        kept.is_old = coming.is_old || passes;
        kept.coming = None;
        if !passes {
            (kept.at, kept.answer) = (Some(at), Some(answer));
        }
        if kept.is_old {
            let by = kept.by;
            self.link.as_mut()?.changed.insert(by);
        }
        Some(())
    }

    fn news(&mut self, news: &NewsOwned) {
        self.session = Some(news.at.session);
        #[expect(clippy::iter_over_hash_type, reason = "each is changed by itself, in any order")]
        for (ask, kept) in &mut self.answers {
            if concerns(news, ask) {
                kept.is_old = true;
                match &mut kept.coming {
                    Some(coming) => coming.is_old = true,
                    None => _ = self.link.as_mut().map(|l| l.changed.insert(kept.by)),
                }
            } else if !kept.is_old && kept.at.is_none_or(|a| a.session != news.at.session || a.version < news.at.version) {
                // an answer may be of a later version than news that were sent after it
                kept.at = Some(news.at);
            }
        }
        self.log.add(news);
    }

    fn part(&mut self, part: QuestionPartOwned) -> Option<()> {
        // one that was stopped meanwhile
        let Some(asked) = self.questions.get_mut(&part.id) else {
            return (part.id.0 <= self.numbers).then_some(());
        };
        let Asked::Coming(text) = asked else { return None };
        if text.len().saturating_add(part.bytes.len()) > ANSWER_MAX {
            return None;
        }
        text.extend(part.bytes);
        match part.end {
            QuestionEnd::More => {}
            QuestionEnd::Whole => {
                let text = String::from_utf8(std::mem::take(text)).ok()?;
                *asked = Asked::Ended(QuestionGot::Whole(text));
            }
            why => *asked = Asked::Ended(QuestionGot::Ended(why)),
        }
        Some(())
    }

    fn called(&mut self, called: CalledOwned) {
        // one that ended, or was never made, says nothing
        if let Some(call) = self.calls.get_mut(&called.id).filter(|c| matches!(c, Called::Sent)) {
            *call = Called::Ended(match called.end {
                CallEndOwned::Done { at, bytes } => CallGot::Done { at, bytes },
                CallEndOwned::Refused(why) => CallGot::Refused(why),
                CallEndOwned::NotAllowed => CallGot::NotTaken(NotTaken::NotAllowed),
                CallEndOwned::Busy => CallGot::NotTaken(NotTaken::Busy),
                CallEndOwned::Unknown(_) => CallGot::Unknown,
            });
        }
    }

    fn next_message(&mut self) -> Option<Vec<u8>> {
        let link = self.link.as_mut()?;
        let body = if !link.has_begun {
            link.has_begun = true;
            UpBodyOwned::Hello(hello(None, May::default()))
        } else if let Some(body) = self.next_body() {
            body
        } else if self.link.as_ref()?.from.is_tell_due() {
            UpBodyOwned::Taken
        } else {
            return None;
        };
        let link = self.link.as_mut()?;
        let up = UpOwned { number: link.to.number(), taken: link.from.tell(), body };
        let bytes = up.to_ww_bytes_owned().ok().filter(|b| b.len() <= MESSAGE_MAX.get() as usize);
        debug_assert!(bytes.is_some(), "every message is made to fit");
        link.to.sent(bytes.as_ref()?.len());
        bytes
    }

    fn next_body(&mut self) -> Option<UpBodyOwned> {
        let link = self.link.as_mut()?;
        if link.may.is_none() || !link.to.has_room() {
            return None;
        }
        if let Some(body) = link.due.pop_front() {
            if let UpBodyOwned::Call(call) = &body {
                self.calls.insert(call.id, Called::Sent);
            }
            return Some(body);
        }
        let view = link.changed.pop_first()?;
        let (want, is_more) = self.want_of(view);
        if is_more {
            self.link.as_mut()?.changed.insert(view);
        }
        Some(UpBodyOwned::Want(want))
    }

    /// What `view` wants, with as many new asks as fit a message, and whether there are more.
    fn want_of(&mut self, view: ViewId) -> (WantOwned, bool) {
        let mut want = WantOwned { view, keep: vec![], asks: vec![] };
        let mut bytes = 0;
        for ask in self.views.get(&view).into_iter().flatten() {
            let Some(kept) = self.answers.get_mut(ask).filter(|k| k.by == view) else {
                continue;
            };
            if let Some(coming) = &kept.coming {
                want.keep.push(coming.id);
            } else if kept.is_old {
                // numbers of another opening say nothing of this one
                let before = kept.answer.clone().filter(|_| kept.at.map(|a| a.session) == self.session);
                let held = before.as_ref().map(|b| b.stamps()).unwrap_or_default();
                let id = AskId(self.numbers + 1);
                let new = NewAskOwned { id, held, ask: (**ask).clone() };
                let len = new.to_ww_bytes_owned().map_or(0, |b| b.len());
                if bytes > 0 && bytes + len > ASKS_BYTES {
                    return (want, true);
                }
                bytes += len;
                self.numbers += 1;
                want.asks.push(new);
                kept.coming = Some(Coming { id, pages: Collect::new(Arc::clone(ask), before), is_old: false });
            }
        }
        (want, false)
    }

    /// Whether something may be sent now: the other side is there.
    fn is_here(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.may.is_some())
    }

    fn may(&self) -> May {
        self.link.as_ref().and_then(|l| l.may).unwrap_or_default()
    }
}

impl ViewSource for FarSource {
    fn want(&self, view: ViewId, asks: &[Arc<AskOwned>]) {
        let mut state = self.lock();
        let State { views, answers, link, .. } = &mut *state;
        if asks.is_empty() {
            if views.remove(&view).is_none() {
                return;
            }
        } else if views.contains_key(&view) || views.len() < VIEWS_MAX {
            let asks = asks_of(asks);
            if views.get(&view) == Some(&asks) {
                return;
            }
            views.insert(view, asks);
        } else {
            return;
        }
        let mut changed = BTreeSet::from([view]);
        let mut wanted: HashMap<&AskOwned, Vec<ViewId>> = HashMap::new();
        for (view, asks) in &*views {
            for ask in asks {
                wanted.entry(ask).or_default().push(*view);
            }
        }
        answers.retain(|ask, kept| {
            let Some(by) = wanted.get(&**ask) else { return false };
            if by.contains(&kept.by) {
                return true;
            }
            // the other side drops it with the view it was asked for
            let Some(by) = by.first().copied() else { return false };
            if kept.coming.take().is_some() {
                kept.is_old = true;
                changed.insert(by);
            }
            kept.by = by;
            true
        });
        for ask in views.get(&view).into_iter().flatten() {
            answers
                .entry(Arc::clone(ask))
                .or_insert(Kept { by: view, at: None, answer: None, is_old: true, coming: None });
        }
        if let Some(link) = link {
            link.changed.extend(changed);
        }
    }

    fn get(&self, ask: &AskOwned) -> Got {
        let state = self.lock();
        let Some(kept) = state.answers.get(ask) else {
            return Got { here: Here::NotWanted, at: None, answer: None };
        };
        let here = match (&kept.answer, kept.is_old) {
            _ if !state.is_here() && (state.was_connected || state.link.is_none()) => Here::Away,
            (Some(_), false) => Here::Whole,
            (Some(_), true) => Here::Old,
            (None, _) => Here::Loading,
        };
        Got { here, at: kept.at, answer: kept.answer.clone() }
    }

    fn news(&self, seen: &mut Seen) -> Option<NewsOwned> {
        self.lock().log.since(seen)
    }

    fn on_news(&self, wake: Wake) {
        self.lock().wake = Some(wake);
    }

    fn may(&self) -> May {
        self.lock().may()
    }

    fn link(&self) -> LinkState {
        let state = self.lock();
        match (&state.link, state.ended) {
            (Some(link), _) if link.may.is_some() => LinkState::Connected,
            (Some(_), _) => LinkState::Connecting,
            (None, Some(why)) => LinkState::Ended(why),
            (None, None) => LinkState::Away,
        }
    }

    fn question(&self, question: &Question) -> Result<QuestionId, NotTaken> {
        let mut state = self.lock();
        if !state.is_here() {
            return Err(NotTaken::Away);
        }
        if !state.may().question {
            return Err(NotTaken::NotAllowed);
        }
        if question.text.len() > QUESTION_MAX {
            return Err(NotTaken::TooLarge);
        }
        if state.questions.len() >= QUESTIONS_MAX {
            return Err(NotTaken::Busy);
        }
        let id = QuestionId(state.number());
        state.questions.insert(id, Asked::Coming(vec![]));
        let ask = QuestionAskOwned {
            id,
            question: question.text.clone(),
            items: question.items,
            values: question.values,
        };
        state.link.as_mut().ok_or(NotTaken::Away)?.due.push_back(UpBodyOwned::Question(ask));
        drop(state);
        self.wake();
        Ok(id)
    }

    fn answered(&self, id: QuestionId) -> QuestionGot {
        let mut state = self.lock();
        match state.questions.remove(&id) {
            None => QuestionGot::NotOpen,
            Some(Asked::Ended(got)) => got,
            Some(coming) => {
                state.questions.insert(id, coming);
                QuestionGot::Waiting
            }
        }
    }

    fn stop(&self, id: QuestionId) {
        let mut state = self.lock();
        if let Some(Asked::Coming(_)) = state.questions.remove(&id)
            && let Some(link) = &mut state.link
        {
            let before = link.due.len();
            link.due.retain(|b| !matches!(b, UpBodyOwned::Question(q) if q.id == id));
            if link.due.len() == before {
                link.due.push_back(UpBodyOwned::Stop(id));
            }
        }
        drop(state);
        self.wake();
    }

    fn call(&self, bytes: &[u8]) -> Result<CallId, NotTaken> {
        let mut state = self.lock();
        if !state.is_here() {
            return Err(NotTaken::Away);
        }
        if !state.may().call {
            return Err(NotTaken::NotAllowed);
        }
        if bytes.len() > CALL_MAX {
            return Err(NotTaken::TooLarge);
        }
        if state.calls.len() >= CALLS_MAX {
            return Err(NotTaken::Busy);
        }
        let id = CallId(state.number());
        state.calls.insert(id, Called::Due);
        let call = CallAskOwned { id, bytes: bytes.to_vec() };
        state.link.as_mut().ok_or(NotTaken::Away)?.due.push_back(UpBodyOwned::Call(call));
        drop(state);
        self.wake();
        Ok(id)
    }

    fn called(&self, id: CallId) -> CallGot {
        let mut state = self.lock();
        match state.calls.remove(&id) {
            None => CallGot::NotOpen,
            Some(Called::Ended(got)) => got,
            Some(open) => {
                state.calls.insert(id, open);
                CallGot::Waiting
            }
        }
    }
}
