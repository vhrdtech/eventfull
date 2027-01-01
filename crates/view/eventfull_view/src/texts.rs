//! The texts of a laid-out lane in one buffer: labels, tick texts and a mark's candidate texts, longest first. A lane
//! laid out again into the same value clears it and writes its texts anew, so a warm frame allocates none.

use std::fmt;

use eventfull_time::PushArgs as _;
use std::ops::Range;

/// A text of a [Texts]: where its bytes lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Text {
    from: usize,
    to: usize,
}

impl Text {
    /// The empty text.
    pub const EMPTY: Self = Self { from: 0, to: 0 };

    /// Whether it has no bytes.
    pub fn is_empty(self) -> bool {
        self.from == self.to
    }
}

/// Texts of a [Texts] pushed one after another: a mark's candidates, longest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TextList {
    from: usize,
    to: usize,
}

impl TextList {
    /// No texts.
    pub const EMPTY: Self = Self { from: 0, to: 0 };

    /// How many texts it holds.
    pub fn len(self) -> usize {
        self.to - self.from
    }

    /// Whether it holds none.
    pub fn is_empty(self) -> bool {
        self.from == self.to
    }
}

/// Texts in one buffer, kept across frames: [Texts::clear] keeps the room.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texts {
    bytes: String,
    /// The texts of lists, in the order pushed.
    listed: Vec<Text>,
}

impl Texts {
    /// Drops every text, keeping the room.
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.listed.clear();
    }

    /// Adds `s`.
    pub fn push(&mut self, s: &str) -> Text {
        let from = self.bytes.len();
        self.bytes.push_str(s);
        Text { from, to: self.bytes.len() }
    }

    /// Adds the text `args` formats.
    pub fn push_fmt(&mut self, args: fmt::Arguments<'_>) -> Text {
        let from = self.bytes.len();
        self.bytes.push_args(args);
        Text { from, to: self.bytes.len() }
    }

    /// Adds what `write` writes; what it wrote before an error stays.
    pub fn push_with(&mut self, write: impl FnOnce(&mut dyn fmt::Write) -> fmt::Result) -> Text {
        let from = self.bytes.len();
        // a String takes every text, so an error is the writer's own and its text ends there
        write(&mut self.bytes).unwrap_or_default();
        Text { from, to: self.bytes.len() }
    }

    /// Adds the first `len` bytes of text `t`, then `suffix`: `t` cut where it has no room. `len` is held to `t` and
    /// to a char boundary below it.
    pub fn push_prefix(&mut self, t: Text, len: usize, suffix: &str) -> Text {
        let from = self.bytes.len();
        let mut end = t.from.saturating_add(len).min(t.to).min(from);
        while end > t.from && !self.bytes.is_char_boundary(end) {
            end -= 1;
        }
        if t.from < end {
            self.bytes.extend_from_within(t.from..end);
        }
        self.bytes.push_str(suffix);
        Text { from, to: self.bytes.len() }
    }

    /// The bytes `range` of text `t`, held to `t`: a part of it, not copied. A part not on char boundaries reads empty.
    pub fn part(&self, t: Text, range: Range<usize>) -> Text {
        let to = t.from.saturating_add(range.end).min(t.to);
        Text { from: t.from.saturating_add(range.start).min(to), to }
    }

    /// The text `t`; empty for a text of another buffer or one cleared since.
    pub fn get(&self, t: Text) -> &str {
        self.bytes.get(t.from..t.to).unwrap_or_default()
    }

    /// Where the next list starts: the texts listed after this, up to [Self::list_since], make a list.
    pub fn list_start(&self) -> usize {
        self.listed.len()
    }

    /// Adds `t` to the list being made.
    pub fn list_push(&mut self, t: Text) {
        self.listed.push(t);
    }

    /// Adds `s` to the list being made.
    pub fn list_str(&mut self, s: &str) {
        let t = self.push(s);
        self.listed.push(t);
    }

    /// Adds the text `args` formats to the list being made.
    pub fn list_fmt(&mut self, args: fmt::Arguments<'_>) {
        let t = self.push_fmt(args);
        self.listed.push(t);
    }

    /// The texts listed since `start` ([Self::list_start]).
    pub fn list_since(&self, start: usize) -> TextList {
        TextList { from: start.min(self.listed.len()), to: self.listed.len() }
    }

    /// The texts of list `l`, in order.
    pub fn list(&self, l: TextList) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.listed.get(l.from..l.to).unwrap_or_default().iter().map(|t| self.get(*t))
    }

    /// The texts of list `l` as handles, in order.
    pub fn list_texts(&self, l: TextList) -> impl DoubleEndedIterator<Item = Text> + ExactSizeIterator + Clone + '_ {
        self.listed.get(l.from..l.to).unwrap_or_default().iter().copied()
    }

    /// The `k`th text of list `l`.
    pub fn nth(&self, l: TextList, k: usize) -> Option<&str> {
        self.listed.get(Range { start: l.from, end: l.to })?.get(k).map(|t| self.get(*t))
    }
}

#[cfg(test)]
mod tests {
    use super::Texts;

    #[test]
    fn texts_and_lists_read_back_and_clear_keeps_the_room() {
        let mut t = Texts::default();
        let a = t.push("over");
        let start = t.list_start();
        t.list_fmt(format_args!("{} over", 3));
        t.list_str("3");
        let l = t.list_since(start);
        assert_eq!((t.get(a), t.list(l).collect::<Vec<_>>(), t.nth(l, 1)), ("over", vec!["3 over", "3"], Some("3")));
        let room = t.bytes.capacity();
        t.clear();
        assert_eq!((t.get(a), t.list(l).len(), t.bytes.capacity()), ("", 0, room));
    }
}
