//! Messages between partners, from the items of one or more tracks.

use eventfull_core::TrackId;
use eventfull_follow::EventsInput;
use eventfull_store::{JoinedRun, PieceSources};
use eventfull_time::{Clock, Tick, TickSpan};
use ww_self::signature::Resolve;

use crate::pairs::{Pairs, Told};
use crate::take::{ItemAt, Place, Seconds, Step};
use crate::words::{Fault, FaultAt, Names, Open, PARTNERS_MAX, Party, When, WhenAt, Words, WordsAt};
use crate::{Digits, Error};

/// Tracks one exchange is read from at most.
pub const SOURCES_MAX: usize = 16;

/// Messages one read takes at most, whatever the caller asks for: enough for a distribution of answer times. A ladder
/// draws 10 000.
pub const MESSAGES_MAX: usize = 1_000_000;

/// Who gets the messages of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receiver {
    /// The partner the item names.
    One(Party),
    /// Every other partner, as on a bus without addresses.
    All,
}

/// Where the items of a track keep what a message is made of.
///
/// A track per direction is a source each, with fixed partners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The events track.
    pub track: TrackId,
    /// Who sends.
    pub from: Party,
    /// Who gets it.
    pub to: Receiver,
    /// What the message is called.
    pub name: Words,
    /// The path of what a question and its answer share, as a sequence number. None: only partners and order match them.
    pub id: Option<String>,
    /// Which messages want an answer.
    pub asks: When,
    /// Which messages may answer one.
    pub answers: When,
    /// Where an item says what went wrong.
    pub fault: Option<Fault>,
}

/// A message. Its fields are those the ladder of messages takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Who sends it, by place in [Exchange::partners].
    pub from: usize,
    /// Who gets it; None: every other partner.
    pub to: Option<usize>,
    /// Its start and its end, in seconds from [Exchange::origin].
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub span: [f64; 2],
    /// What it is called.
    pub name: String,
    /// Whether it wants an answer.
    pub asks: bool,
    /// The row of the message it answers.
    pub answers: Option<usize>,
    /// The row of the message it is another try of.
    pub repeats: Option<usize>,
    /// What went wrong with it.
    pub fault: Option<String>,
    /// Its item.
    pub item: ItemAt,
}

/// Messages between partners.
#[derive(Debug, Clone, PartialEq)]
pub struct Exchange {
    /// The tick the times count from: the span's start, else the first message's.
    pub origin: Tick,
    /// The partners' names: first those of the sources that name one for every item, then the others as they come.
    pub partners: Vec<String>,
    /// The messages in the order of their start.
    pub messages: Vec<Message>,
    /// Items of the span past the most asked for, not read.
    pub left: u64,
    /// Items left out: they did not decode, named no partner or no name, were sent to their own sender, or are late ones that do not read, are still
    /// on their way or are too many to sort.
    pub unread: u64,
}

/// How long an answer took.
#[derive(Debug, Clone, PartialEq)]
pub struct AnswerTime<'e> {
    /// The end of the question, in seconds from [Exchange::origin].
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub at: f64,
    /// From there to the start of the answer, in seconds.
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub wait: f64,
    /// What the question is called.
    pub name: &'e str,
    /// The question's row in [Exchange::messages].
    pub asked: usize,
    /// The answer's row.
    pub answered: usize,
}

impl Exchange {
    /// How long each answer took, in the order of the answers. One that starts before its question ends has no time and
    /// is left out.
    pub fn answer_times(&self) -> impl Iterator<Item = AnswerTime<'_>> {
        self.messages.iter().enumerate().filter_map(|(answered, answer)| {
            let asked = answer.answers?;
            let question = self.messages.get(asked)?;
            let ([_, at], [start, _]) = (question.span, answer.span);
            (start >= at).then_some(AnswerTime { at, wait: start - at, name: &question.name, asked, answered })
        })
    }

    /// How many messages want an answer and have none here.
    pub fn unanswered(&self) -> usize {
        let mut is_answered = vec![false; self.messages.len()];
        for asked in self.messages.iter().filter_map(|m| m.answers) {
            if let Some(one) = is_answered.get_mut(asked) {
                *one = true;
            }
        }
        self.messages.iter().zip(is_answered).filter(|(m, is_answered)| m.asks && !is_answered).count()
    }
}

/// A source's fields ready to read items by.
struct Reads {
    from: WordsAt,
    /// None: to all
    to: Option<WordsAt>,
    name: WordsAt,
    id: Option<WordsAt>,
    asks: WhenAt,
    answers: WhenAt,
    fault: Option<FaultAt>,
}

impl Reads {
    fn of<P: PieceSources>(source: &Source, open: &Open<'_, '_, '_, P>) -> Result<Self, Error> {
        let id = source
            .id
            .as_ref()
            .map(|path| Words::Field { path: path.clone(), digits: Digits::Decimal, names: Vec::new() });
        Ok(Self {
            from: WordsAt::of(&source.from, open)?,
            to: match &source.to {
                Receiver::One(party) => Some(WordsAt::of(party, open)?),
                Receiver::All => None,
            },
            name: WordsAt::of(&source.name, open)?,
            id: id.map(|id| WordsAt::of(&id, open)).transpose()?,
            asks: WhenAt::of(&source.asks, open)?,
            answers: WhenAt::of(&source.answers, open)?,
            fault: source.fault.as_ref().map(|fault| FaultAt::of(fault, open)).transpose()?,
        })
    }

    /// Places the partners the source itself names: they are there also when no item speaks of them.
    fn place_named(&self, partners: &mut Names) -> Result<(), Error> {
        for party in [Some(&self.from), self.to.as_ref()].into_iter().flatten() {
            if let WordsAt::Always(name) = party {
                partners.place(name.clone())?;
            }
        }
        Ok(())
    }

    /// What an item says; None where a part of it is missing.
    fn read(&self, payload: &[u8]) -> Option<Said> {
        let from = self.from.read(payload)?;
        let to = match &self.to {
            Some(to) => Some(to.read(payload)?),
            None => None,
        };
        if to.as_ref() == Some(&from) {
            return None;
        }
        let name = self.name.read(payload)?;
        Some(Said {
            asks: self.asks.holds(&name, payload),
            answers: self.answers.holds(&name, payload),
            id: self.id.as_ref().and_then(|id| id.read(payload)),
            fault: self.fault.as_ref().and_then(|fault| fault.read(payload)),
            from,
            to,
            name,
        })
    }
}

/// What an item says of its message.
#[derive(Clone)]
struct Said {
    from: String,
    to: Option<String>,
    name: String,
    id: Option<String>,
    asks: bool,
    answers: bool,
    fault: Option<String>,
}

/// An item read, on its way to a message.
struct Row {
    ticks: [i64; 2],
    item: ItemAt,
    said: Said,
}

/// A source on its way.
struct Reader {
    track: TrackId,
    reads: Reads,
    place: Place,
}

/// Messages read a step at a time: a view stops between two steps, and goes on as the runs grow.
///
/// Items are decoded once. Answers and tries are matched anew by each [Self::exchange], as one source may be read
/// ahead of another.
pub struct ExchangeRead {
    sources: Vec<Reader>,
    span: Option<TickSpan>,
    max: usize,
    clock: Clock,
    /// The partners the sources name for every item
    named: Names,
    rows: Vec<Row>,
    unread: u64,
}

impl ExchangeRead {
    /// A read of the messages [read_exchange] takes, which has read nothing yet.
    ///
    /// # Errors
    ///
    /// For no source or too many, a track that is no events track, a field its items lack, sources on two clocks, or
    /// more than [PARTNERS_MAX] partners.
    pub fn new(
        run: &JoinedRun,
        sources: &[Source],
        (span, max): (Option<TickSpan>, usize),
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let mut named = Names::new(PARTNERS_MAX);
        let mut opened = Vec::new();
        let mut clock: Option<Clock> = None;
        if sources.len() > SOURCES_MAX {
            return Err(Error::Sources(sources.len()));
        }
        for source in sources {
            let reader = run.run().chain_of(source.track);
            let input = EventsInput::of(reader, source.track).map_err(|e| Error::Input(source.track, e))?;
            if clock.get_or_insert_with(|| input.clock.clone()).key() != input.clock.key() {
                return Err(Error::OtherClock(source.track));
            }
            let reads = Reads::of(source, &Open { reader, def: &input.def, resolve })?;
            reads.place_named(&mut named)?;
            opened.push(Reader { track: source.track, reads, place: Place::new(run, source.track) });
        }
        Ok(Self {
            sources: opened,
            span,
            max: max.min(MESSAGES_MAX),
            clock: clock.ok_or(Error::Sources(0))?,
            named,
            rows: Vec::new(),
            unread: 0,
        })
    }

    /// Reads the next `items` items of each source that `run`, the same run opened anew, has sealed, the late ones after
    /// its own.
    ///
    /// # Errors
    ///
    /// The store's.
    pub fn step(&mut self, run: &JoinedRun, items: usize) -> Result<Step, Error> {
        let mut done = Step::default();
        for source in &mut self.sources {
            let track = source.track;
            let input = EventsInput::of(run.run().chain_of(track), track).map_err(|e| Error::Input(track, e))?;
            let Reader { reads, place, .. } = source;
            let step = place.step((run, &input), (self.span, self.max), items, |at, item| {
                match reads.read(&item.payload) {
                    Some(said) => self.rows.push(Row { ticks: [item.start, item.end], item: at, said }),
                    None => self.unread += 1,
                }
                Ok(())
            })?;
            done.read += step.read;
            done.ahead += step.ahead;
        }
        Ok(done)
    }

    /// The messages read so far, the first of them up to the limit, merged and matched.
    ///
    /// # Errors
    ///
    /// For a clock without a rate, or more than [PARTNERS_MAX] partners.
    pub fn exchange(&self) -> Result<Exchange, Error> {
        let of = |row: &Row| self.sources.iter().enumerate().find(|(_, source)| source.track == row.item.track);
        let is_within = |row: &&Row| of(row).is_none_or(|(_, source)| !source.place.is_past(row.ticks[0], row.item));
        let mut rows: Vec<&Row> = self.rows.iter().filter(is_within).collect();
        // of messages that start together the earlier source's comes first
        rows.sort_by_key(|row| (row.ticks[0], of(row).map(|(at, source)| (at, source.place.order(row.ticks[0], row.item)))));
        let past = (self.rows.len() - rows.len() + rows.len().saturating_sub(self.max)) as u64;
        let left = self.sources.iter().map(|source| source.place.left()).sum::<u64>() + past;
        rows.truncate(self.max);
        let origin = self.span.map(|s| s.start().0).or(rows.first().map(|row| row.ticks[0])).unwrap_or(0);
        let mut messages = Vec::with_capacity(rows.len());
        let mut partners = self.named.clone();
        if let Some(first) = self.sources.first() {
            let seconds = Seconds::from(&self.clock, first.track, origin)?;
            let mut pairs = Pairs::default();
            for row in rows {
                messages.push(message(row, seconds, (messages.len(), &mut partners, &mut pairs))?);
            }
        }
        Ok(Exchange {
            origin: Tick(origin),
            partners: partners.list().to_vec(),
            messages,
            left,
            unread: self.unread + self.sources.iter().map(|source| source.place.unread()).sum::<u64>(),
        })
    }
}

/// The messages the items of `sources` make that start in `span`, or all, the first `max` of them and no more than
/// [MESSAGES_MAX].
///
/// The sources are of one clock. Their messages are merged in the order of their start, then answers and tries are
/// matched: an answer goes to the latest open question of its receiver to its sender, or to all, with the same id; a
/// question is another try when the one before it with the same name, partners and id is open.
///
/// # Errors
///
/// For no source or too many, a track that is no events track, a field its items lack, sources on two clocks, more than
/// [PARTNERS_MAX] partners, or the store's.
pub fn read_exchange(
    run: &JoinedRun,
    sources: &[Source],
    (span, max): (Option<TickSpan>, usize),
    resolve: Resolve<'_, '_>,
) -> Result<Exchange, Error> {
    let mut read = ExchangeRead::new(run, sources, (span, max), resolve)?;
    while read.step(run, MESSAGES_MAX)?.goes_on() {}
    read.exchange()
}

/// The message of `row`, the next one: number `at`.
fn message(row: &Row, seconds: Seconds, (at, partners, pairs): (usize, &mut Names, &mut Pairs)) -> Result<Message, Error> {
    let Row { ticks, item, said } = row;
    let said = said.clone();
    let told = Told {
        from: partners.place(said.from)?,
        to: said.to.map(|to| partners.place(to)).transpose()?,
        name: said.name,
        id: said.id,
        asks: said.asks,
        answers: said.answers,
    };
    let belongs = pairs.next(at, &told, PARTNERS_MAX);
    Ok(Message {
        from: told.from,
        to: told.to,
        span: ticks.map(|tick| seconds.at(tick, 0.0)),
        name: told.name,
        asks: told.asks,
        answers: belongs.answers,
        repeats: belongs.repeats,
        fault: said.fault,
        item: *item,
    })
}
