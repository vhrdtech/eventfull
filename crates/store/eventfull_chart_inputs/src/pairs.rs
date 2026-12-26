//! Which message answers which, and which is another try: messages in, matched one after the other.

use std::collections::{BTreeMap, BTreeSet};

/// What matching looks at in a message.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Told {
    pub from: usize,
    /// None: to all others
    pub to: Option<usize>,
    pub name: String,
    /// What a question and its answer share: a sequence number
    pub id: Option<String>,
    pub asks: bool,
    pub answers: bool,
}

/// What a message belongs to, by row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Belongs {
    pub answers: Option<usize>,
    pub repeats: Option<usize>,
}

/// Who asks whom, under which id.
type Key = (usize, Option<usize>, Option<String>);

/// The questions that wait for an answer.
#[derive(Debug, Default)]
pub(crate) struct Pairs {
    /// The questions to one partner, the latest last
    open: BTreeMap<Key, Vec<(usize, String)>>,
    /// The latest question to all under its key, whether anyone answered it
    to_all: BTreeMap<Key, (usize, String, bool)>,
    /// Who answered which question to all
    answered: BTreeSet<(usize, usize)>,
}

impl Pairs {
    /// Message `row`, of `partners`: what it answers and what it repeats.
    ///
    /// An answer goes to the latest question of its receiver to its sender, or to all, with the same id. A question is
    /// another try when the one before it with the same name, partners and id has no answer.
    pub(crate) fn next(&mut self, row: usize, told: &Told, partners: usize) -> Belongs {
        let answers = if told.answers { self.answered_by(told, partners) } else { None };
        let repeats = if told.asks { self.ask(row, told) } else { None };
        Belongs { answers, repeats }
    }

    fn answered_by(&mut self, told: &Told, partners: usize) -> Option<usize> {
        let askers = match told.to {
            Some(to) => to..to + 1,
            None => 0..partners,
        };
        let mut best: Option<(usize, Key)> = None;
        for asker in askers.filter(|asker| *asker != told.from) {
            let direct = (asker, Some(told.from), told.id.clone());
            let all = (asker, None, told.id.clone());
            let rows = [
                (self.open.get(&direct).and_then(|open| open.last()).map(|(row, _)| *row), direct),
                (
                    self.to_all
                        .get(&all)
                        .map(|(row, ..)| *row)
                        .filter(|row| !self.answered.contains(&(*row, told.from))),
                    all,
                ),
            ];
            for (row, key) in rows {
                if let Some(row) = row
                    && best.as_ref().is_none_or(|(before, _)| *before < row)
                {
                    best = Some((row, key));
                }
            }
        }
        let (row, key) = best?;
        if key.1.is_none() {
            self.answered.insert((row, told.from));
            if let Some((.., is_answered)) = self.to_all.get_mut(&key) {
                *is_answered = true;
            }
        } else if let Some(open) = self.open.get_mut(&key) {
            open.pop();
        }
        Some(row)
    }

    fn ask(&mut self, row: usize, told: &Told) -> Option<usize> {
        let key = (told.from, told.to, told.id.clone());
        if told.to.is_none() {
            let before = self.to_all.insert(key, (row, told.name.clone(), false));
            return before.filter(|(_, name, is_answered)| *name == told.name && !is_answered).map(|(row, ..)| row);
        }
        let open = self.open.entry(key).or_default();
        let is_again = open.last().is_some_and(|(_, name)| *name == told.name);
        let before = if is_again { open.pop() } else { None };
        open.push((row, told.name.clone()));
        before.map(|(row, _)| row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(messages: &[Told]) -> Vec<(Option<usize>, Option<usize>)> {
        let mut pairs = Pairs::default();
        let one = |(row, told)| pairs.next(row, told, 4);
        messages.iter().enumerate().map(one).map(|b| (b.answers, b.repeats)).collect()
    }

    fn told(from: usize, to: impl Into<Option<usize>>, name: &str) -> Told {
        Told {
            from,
            to: to.into(),
            name: name.into(),
            id: None,
            asks: false,
            answers: false,
        }
    }

    fn ask(from: usize, to: impl Into<Option<usize>>, name: &str) -> Told {
        Told { asks: true, ..told(from, to, name) }
    }

    fn answer(from: usize, to: impl Into<Option<usize>>) -> Told {
        Told { answers: true, ..told(from, to, "answer") }
    }

    #[test]
    fn an_answer_goes_to_the_last_try() {
        let messages = [
            ask(0, 1, "read"),
            ask(0, 1, "read"),
            answer(1, 0),
            ask(0, 1, "read"),
            answer(1, 0),
            answer(1, 0),
        ];
        let want = [
            (None, None),
            (None, Some(0)),
            (Some(1), None),
            (None, None),
            (Some(3), None),
            (None, None),
        ];
        assert_eq!(matched(&messages), want, "answered, the next question is no try; a second answer has none to go to");
    }

    #[test]
    fn an_id_tells_questions_apart() {
        let id = |mut told: Told, id: &str| {
            told.id = Some(id.into());
            told
        };
        let messages = [
            id(ask(0, 1, "read"), "7"),
            id(ask(0, 1, "read"), "8"),
            id(answer(1, 0), "7"),
            id(answer(1, 0), "8"),
        ];
        assert_eq!(matched(&messages), [(None, None), (None, None), (Some(0), None), (Some(1), None)]);
    }

    #[test]
    fn a_question_to_all_has_an_answer_of_each() {
        let messages = [
            ask(1, None, "0x7DF"),
            answer(2, None),
            answer(3, None),
            answer(2, None),
            ask(1, None, "0x7DF"),
        ];
        let want = [(None, None), (Some(0), None), (Some(0), None), (None, None), (None, None)];
        assert_eq!(matched(&messages), want);
    }

    #[test]
    fn an_answer_may_ask_in_turn() {
        let both = Told { asks: true, ..answer(1, 0) };
        let messages = [ask(0, 1, "request"), both, answer(0, 1)];
        assert_eq!(matched(&messages), [(None, None), (Some(0), None), (Some(1), None)]);
    }
}
