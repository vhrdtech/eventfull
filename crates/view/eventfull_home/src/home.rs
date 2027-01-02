//! An open project that answers windows over links.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use eventfull_marks_api::{At, Bye, CallEndOwned, CallId, DownBodyOwned, DownOwned, SessionId};
use eventfull_query::Source;
use eventfull_source::{CallGot, NotTaken};
use eventfull_store::Store;
use exact_units::units::Item;
use exact_units::{Count, Nanos};
use shrink_wrap::SerializeShrinkWrapOwned;

use crate::answerer::Answerer;
use crate::calls::{CallCame, NotEnded};
use crate::count::Count as Versions;
use crate::grant::Grant;
use crate::peer::{Peer, Turn};
use crate::questions::QuestionWork;

/// A connection of a window, by the application's number for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId(pub u64);

/// What each window may do now. It is asked before every message: an answer that changes holds from the next one on.
pub type Grants = Arc<dyn Fn(PeerId) -> Arc<Grant> + Send + Sync>;

/// What a [Home] takes on at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeLimits {
    /// Windows connected.
    pub peers_max: Count<Item, u32>,
    /// Answers of items open at once, of all windows. Past it the one longest unused ends, and is asked for anew.
    pub answers_held_max: Count<Item, u32>,
    /// How long such an answer stays open for a window that does not take its next page.
    pub answer_held: Nanos<u64>,
    /// The time between two news to one window.
    pub news_every: Nanos<u64>,
    /// How long the work on one question may take.
    pub question_time: Nanos<u64>,
}

impl Default for HomeLimits {
    /// 16 windows, 128 open answers for 30 s each, 20 news a second, 30 s for a question.
    fn default() -> Self {
        let second = 1_000_000_000;
        Self {
            peers_max: Count::new(16),
            answers_held_max: Count::new(128),
            answer_held: Nanos::new(30 * second),
            news_every: Nanos::new(second / 20),
            question_time: Nanos::new(30 * second),
        }
    }
}

/// A message to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// To whom.
    pub to: PeerId,
    /// The message.
    pub bytes: Vec<u8>,
    /// It is the last: the home has forgotten the window, and the application closes the link behind it.
    pub is_last: bool,
}

/// As many windows as may be are connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Full {
    /// What to send to the window before its link is closed.
    pub last_message: Vec<u8>,
}

impl fmt::Display for Full {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("as many windows as may be are connected")
    }
}

impl std::error::Error for Full {}

/// Answers windows over links about one open project.
///
/// It is driven by the application: it starts no thread, opens no socket and reads no clock. The application gives it
/// the messages that came and the time, and sends what [next_message](Self::next_message) gives. Each call is one
/// short turn: at most one page is read.
///
/// The links are authenticated by the application, which says by its [Grants] what each window may see.
pub struct Home {
    answerer: Answerer,
    asked: Arc<Source>,
    session: SessionId,
    limits: HomeLimits,
    grants: Grants,
    peers: BTreeMap<PeerId, Peer>,
    /// The one that had the last turn
    last: Option<PeerId>,
    last_work: Option<PeerId>,
    /// The counts of their own so far
    counts: u64,
    wake: Wake,
}

/// What is called when there is something to do.
pub(crate) type Wake = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

impl fmt::Debug for Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Home")
            .field("answerer", &self.answerer)
            .field("limits", &self.limits)
            .field("peers", &self.peers.keys())
            .finish_non_exhaustive()
    }
}

/// `peers` in turn, the first after `last`.
fn in_turn(peers: &BTreeMap<PeerId, Peer>, last: Option<PeerId>) -> Vec<PeerId> {
    let (before, after): (Vec<_>, Vec<_>) = peers.keys().partition(|p| Some(**p) <= last);
    after.into_iter().chain(before).copied().collect()
}

pub(crate) fn encoded(message: &DownOwned) -> Vec<u8> {
    message.to_ww_bytes_owned().expect("made from values that were read or checked")
}

impl Home {
    /// Over `store`, opened as `session`: a number that no other opening of the project ever had.
    pub fn new(store: Arc<Store>, session: SessionId, limits: HomeLimits, grants: Grants) -> Self {
        let asked = Arc::new(Source::of(Arc::clone(&store)));
        let answerer = Answerer::new(store, session, limits.answers_held_max.get(), limits.answer_held);
        Self {
            answerer,
            asked,
            session,
            limits,
            grants,
            peers: BTreeMap::new(),
            last: None,
            last_work: None,
            counts: 0,
            wake: Wake::default(),
        }
    }

    /// Calls `wake`, from any thread, when the project changed or a question is answered: there may be a message then.
    /// It must not block, and not call the home.
    ///
    /// # Panics
    ///
    /// Another thread panicked while it took what is called.
    pub fn on_change(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.answerer.on_change(Arc::clone(&wake));
        *self.wake.lock().expect("no panic while it is held") = Some(wake);
    }

    /// A link to window `peer` is there. One before it under the same number is forgotten.
    ///
    /// # Errors
    ///
    /// As many as may be are connected.
    pub fn connect(&mut self, peer: PeerId) -> Result<(), Full> {
        self.peers.remove(&peer);
        if self.peers.len() >= usize::try_from(self.limits.peers_max.get()).unwrap_or(usize::MAX) {
            let last = DownOwned { number: 1, taken: 0, body: DownBodyOwned::Bye(Bye::Full) };
            return Err(Full { last_message: encoded(&last) });
        }
        self.catch_up();
        let grant = (self.grants)(peer);
        let count = self.count_for(&grant);
        self.peers.insert(peer, Peer::new(grant, count));
        Ok(())
    }

    fn count_for(&mut self, grant: &Grant) -> Versions {
        if grant.is_whole() {
            Versions::of_store(self.session)
        } else {
            self.counts += 1;
            Versions::of_its_own(self.session, self.counts)
        }
    }

    /// The link of `peer` is gone, and with it all that the window asked.
    pub fn disconnect(&mut self, peer: PeerId) {
        self.peers.remove(&peer);
    }

    /// The windows connected.
    pub fn peers(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.peers.keys().copied()
    }

    /// Ends the link of `peer` with `why` as its last message.
    pub fn end(&mut self, peer: PeerId, why: Bye) {
        if let Some(peer) = self.peers.get_mut(&peer) {
            peer.end(why);
        }
    }

    /// Takes a message of `peer`. One that breaks the contract ends the link.
    pub fn message_came(&mut self, peer: PeerId, bytes: &[u8]) {
        if let Some(peer) = self.peers.get_mut(&peer) {
            peer.take(bytes);
        }
    }

    /// The next message to send, of a window to which `may_send` says that its link takes one now. The windows take
    /// turns. None when there is nothing to send: there may be after a message came, after a change, and from
    /// [due](Self::due) on.
    pub fn next_message(&mut self, now: Nanos<u64>, may_send: impl Fn(PeerId) -> bool) -> Option<Outgoing> {
        self.catch_up();
        for id in in_turn(&self.peers, self.last) {
            if !may_send(id) {
                continue;
            }
            self.regrant(id);
            let Some(peer) = self.peers.get_mut(&id) else { continue };
            let turn = Turn { answerer: &self.answerer, limits: &self.limits, now };
            let Some((bytes, is_last)) = peer.next_message(&turn) else {
                continue;
            };
            self.last = Some(id);
            if is_last {
                self.peers.remove(&id);
            }
            return Some(Outgoing { to: id, bytes, is_last });
        }
        None
    }

    /// When [next_message](Self::next_message) is to be asked again though nothing comes: news wait to be sent, or a
    /// question takes too long.
    pub fn due(&self) -> Option<Nanos<u64>> {
        self.peers.values().filter_map(|p| p.due(&self.limits)).min()
    }

    /// The next question to work on, on a thread of the application. It is stopped when it takes too long.
    pub fn work(&mut self, now: Nanos<u64>) -> Option<QuestionWork> {
        for id in in_turn(&self.peers, self.last_work) {
            self.regrant(id);
            if let Some(work) = self.peers.get_mut(&id).and_then(|p| p.work(&self.asked, &self.wake, now)) {
                self.last_work = Some(id);
                return Some(work);
            }
        }
        None
    }

    /// The next request of a window to the application, which ends it by [end_call](Self::end_call).
    pub fn call_came(&mut self) -> Option<(PeerId, CallCame)> {
        for id in in_turn(&self.peers, None) {
            self.regrant(id);
            if let Some(call) = self.peers.get_mut(&id).and_then(|p| p.calls.came()) {
                return Some((id, call));
            }
        }
        None
    }

    /// Ends call `id` of `peer`. In [CallGot::Done], `at` is the version of the store that has what was done
    /// ([at](Self::at)): the window is told from which of its own versions on it sees it. Called before the
    /// [next_message](Self::next_message) after the writing, the window learns of it before the answer that has it.
    ///
    /// # Errors
    ///
    /// The call is not open any more, or its answer is too large, and it stays open.
    pub fn end_call(&mut self, peer: PeerId, id: CallId, end: CallGot) -> Result<(), NotEnded> {
        self.catch_up();
        let peer = self.peers.get_mut(&peer).ok_or(NotEnded::NotOpen)?;
        let end = match end {
            CallGot::Done { at, bytes } => CallGot::Done { at: peer.count.done_at(at.version), bytes },
            other => other,
        };
        peer.calls.end(id, end)
    }

    /// The version of the store now.
    pub fn at(&self) -> At {
        self.answerer.at()
    }

    /// The version now as `peer` counts.
    pub fn at_of(&mut self, peer: PeerId) -> Option<At> {
        self.catch_up();
        let version = self.answerer.at().version;
        self.peers.get(&peer).map(|p| p.count.now(version))
    }

    /// Lets go of every answer that is open, as before a compact: the windows ask anew.
    pub fn let_go(&self) {
        self.answerer.let_go();
    }

    /// Tells each window what moved, as far as it may see it.
    fn catch_up(&mut self) {
        let (at, moves) = self.answerer.moves();
        if moves.is_none() {
            return;
        }
        // of one version or a later one: a change after it is told of again
        let shown = if self.peers.values().any(|p| p.grant.is_narrow()) {
            self.answerer.store().all_layers()
        } else {
            BTreeMap::new()
        };
        for peer in self.peers.values_mut() {
            peer.moved(moves.seen_by(&peer.grant, &shown), at.version);
        }
    }

    /// Asks what `peer` may do now.
    fn regrant(&mut self, id: PeerId) {
        let grant = (self.grants)(id);
        let Some(peer) = self.peers.get(&id) else { return };
        if Arc::ptr_eq(&grant, &peer.grant) || *grant == *peer.grant {
            return;
        }
        let (count, version) = (self.count_for(&grant), self.answerer.at().version);
        if let Some(peer) = self.peers.get_mut(&id) {
            peer.regrant(grant, count, version);
        }
    }
}

/// How `end` goes to the window; None while the call is open.
pub(crate) fn call_end(end: CallGot) -> Option<CallEndOwned> {
    Some(match end {
        CallGot::Done { at, bytes } => CallEndOwned::Done { at, bytes },
        CallGot::Refused(why) => CallEndOwned::Refused(why),
        CallGot::NotTaken(NotTaken::NotAllowed) => CallEndOwned::NotAllowed,
        CallGot::NotTaken(_) => CallEndOwned::Busy,
        CallGot::Waiting | CallGot::Unknown | CallGot::NotOpen => return None,
    })
}
