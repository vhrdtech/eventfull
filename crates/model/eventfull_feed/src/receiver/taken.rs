use crate::batch::News;

/// What one frame says, in order: nothing, one news, or two where changes of a bank waited for what came now.
///
/// A receiver keeps nothing back: news dropped with this are lost, as every frame is taken once.
#[must_use = "news that are not taken from it are lost"]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Taken {
    first: Option<News>,
    second: Option<News>,
}

impl Taken {
    /// The levels `held` back until now, then `news`.
    pub(super) fn in_turn(held: Option<News>, news: Option<News>) -> Self {
        match held {
            Some(held) => Self { first: Some(held), second: news },
            None => news.into(),
        }
    }

    /// Whether the frame said nothing, or all of it was taken.
    pub fn is_empty(&self) -> bool {
        self.first.is_none()
    }
}

impl From<Option<News>> for Taken {
    fn from(news: Option<News>) -> Self {
        Self { first: news, second: None }
    }
}

impl Iterator for Taken {
    type Item = News;

    fn next(&mut self) -> Option<News> {
        std::mem::replace(&mut self.first, self.second.take())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.first.iter().len() + self.second.iter().len();
        (left, Some(left))
    }
}

impl ExactSizeIterator for Taken {}

impl std::iter::FusedIterator for Taken {}
