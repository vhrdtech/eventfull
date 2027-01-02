//! What both ends of a link keep of it: the order of what comes, and how much is on the way.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use eventfull_marks_api::limits::{AHEAD_MAX, MESSAGE_MAX, ON_THE_WAY_MAX};
use eventfull_marks_api::{API_HASH, ContractOwned, HelloOwned, May, NAME, SessionId, VERSION};

/// The other side broke the contract of a link: nothing more of it can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Broken {
    /// A message is missing, and as many as may be came after it.
    Gap,
    /// It says that it took a message that was never sent.
    Taken,
    /// It sent more than it may before it is told that some was taken.
    Flood,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gap => "a message is missing, and too many came after it",
            Self::Taken => "a message is said to be taken that was not sent",
            Self::Flood => "more came than may be on the way",
        })
    }
}

impl std::error::Error for Broken {}

fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The messages that come, put in order: one that came before is dropped, one that came early waits.
#[derive(Debug)]
pub struct Arrivals<T> {
    /// The number of the last one in order
    last: u64,
    early: BTreeMap<u64, (T, usize)>,
    early_bytes: usize,
    ready: VecDeque<(T, usize)>,
    /// Bytes in order that the other side was not told of
    untold: usize,
}

impl<T> Default for Arrivals<T> {
    fn default() -> Self {
        Self {
            last: 0,
            early: BTreeMap::new(),
            early_bytes: 0,
            ready: VecDeque::new(),
            untold: 0,
        }
    }
}

impl<T> Arrivals<T> {
    /// Takes message `number`, which was `bytes` long.
    ///
    /// # Errors
    ///
    /// It is too far ahead, or too much waits for one that is missing.
    pub fn take(&mut self, number: u64, message: T, bytes: usize) -> Result<(), Broken> {
        if number <= self.last || self.early.contains_key(&number) {
            return Ok(());
        }
        if number - self.last > AHEAD_MAX as u64 {
            return Err(Broken::Gap);
        }
        // small ones may be on the way beside what is counted
        if self.early_bytes.saturating_add(bytes) > size(ON_THE_WAY_MAX.get()) + size(MESSAGE_MAX.get()) {
            return Err(Broken::Flood);
        }
        self.early_bytes += bytes;
        self.early.insert(number, (message, bytes));
        while let Some((message, bytes)) = self.early.remove(&(self.last + 1)) {
            self.last += 1;
            self.early_bytes -= bytes;
            self.untold = self.untold.saturating_add(bytes);
            self.ready.push_back((message, bytes));
        }
        Ok(())
    }

    /// The next one in order, and how long it was.
    pub fn come(&mut self) -> Option<(T, usize)> {
        self.ready.pop_front()
    }

    /// The number of the last one taken, to send with the next message: the other side knows it then.
    pub fn tell(&mut self) -> u64 {
        self.untold = 0;
        self.last
    }

    /// Whether the other side is to be told even if there is nothing else to send: it may wait for it.
    pub fn is_tell_due(&self) -> bool {
        self.untold >= size(ON_THE_WAY_MAX.get()) / 4
    }
}

/// The messages sent, and how much of them the other side has not taken yet.
#[derive(Debug, Default)]
pub struct Departures {
    last: u64,
    sent: VecDeque<(u64, usize)>,
    on_the_way: usize,
    max: usize,
}

impl Departures {
    /// The other side takes `hello` at most.
    pub fn agree(&mut self, hello: &HelloOwned) {
        self.max = size(hello.on_the_way.min(ON_THE_WAY_MAX).get());
    }

    /// Whether any message may be sent now, the largest too. One always may when nothing is on the way.
    pub fn has_room(&self) -> bool {
        self.on_the_way == 0 || self.on_the_way.saturating_add(size(MESSAGE_MAX.get())) <= self.max
    }

    /// The number of the next message.
    pub fn number(&self) -> u64 {
        self.last + 1
    }

    /// The next message was sent, `bytes` long.
    pub fn sent(&mut self, bytes: usize) {
        self.last += 1;
        self.sent.push_back((self.last, bytes));
        self.on_the_way = self.on_the_way.saturating_add(bytes);
    }

    /// The other side took all up to message `number`.
    ///
    /// # Errors
    ///
    /// That one was not sent.
    pub fn taken(&mut self, number: u64) -> Result<(), Broken> {
        if number > self.last {
            return Err(Broken::Taken);
        }
        while let Some((_, bytes)) = self.sent.pop_front_if(|(n, _)| *n <= number) {
            self.on_the_way -= bytes;
        }
        Ok(())
    }
}

/// How this side begins; a home says the `session` and what the window may do.
pub fn hello(session: Option<SessionId>, may: May) -> HelloOwned {
    let contract = ContractOwned { name: NAME.into(), wire: VERSION, hash: Some(API_HASH) };
    HelloOwned {
        contracts: vec![contract],
        message: MESSAGE_MAX,
        on_the_way: ON_THE_WAY_MAX,
        session,
        may,
    }
}

/// Whether the side that begins with `hello` speaks this line of the contract, and takes its messages.
pub fn speaks(hello: &HelloOwned) -> bool {
    hello.message >= MESSAGE_MAX && hello.contracts.iter().any(|c| c.name == NAME && is_same_line(c))
}

/// Whether `contract` is this one on a wire line that this program speaks. Nothing holds line 0 still, so there it is the
/// hash of the definition that tells.
fn is_same_line(contract: &ContractOwned) -> bool {
    contract.wire.line == VERSION.line && (VERSION.line.0 != 0 || contract.hash == Some(API_HASH))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all<T>(from: &mut Arrivals<T>) -> Vec<T> {
        std::iter::from_fn(|| from.come().map(|(t, _)| t)).collect()
    }

    #[test]
    fn what_comes_twice_or_early_is_given_once_and_in_order() {
        let mut from = Arrivals::default();
        for n in [2, 2, 1, 1, 4, 2, 3] {
            from.take(n, n, 1).expect("in reach");
        }
        assert_eq!(all(&mut from), [1, 2, 3, 4]);
        assert_eq!(from.tell(), 4);
    }

    #[test]
    fn a_gap_and_what_waits_for_it_are_bounded() {
        let ahead = AHEAD_MAX as u64;
        let mut from = Arrivals::default();
        from.take(ahead, (), 1).expect("in reach");
        assert_eq!(from.take(ahead + 1, (), 1), Err(Broken::Gap));
        let message = size(MESSAGE_MAX.get());
        for n in 2..=5 {
            from.take(n, (), message).expect("as much as may be on the way");
        }
        assert_eq!(from.take(6, (), message), Err(Broken::Flood));
    }

    #[test]
    fn no_more_is_sent_than_the_other_side_takes() {
        let mut to = Departures::default();
        assert!(to.has_room(), "the first");
        to.agree(&hello(None, May::default()));
        let message = size(MESSAGE_MAX.get());
        for _ in 0..4 {
            assert!(to.has_room());
            to.sent(message);
        }
        assert!(!to.has_room());
        to.taken(1).expect("sent");
        assert!(to.has_room());
        assert_eq!(to.taken(5), Err(Broken::Taken));
    }

    #[test]
    fn the_other_side_is_told_before_it_has_to_wait() {
        let mut from = Arrivals::default();
        from.take(1, (), size(ON_THE_WAY_MAX.get()) / 4).expect("in reach");
        assert!(from.is_tell_due());
        from.tell();
        assert!(!from.is_tell_due());
    }
}
