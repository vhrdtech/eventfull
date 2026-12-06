//! A user item's payload read as one of eventfull_core's types, or left to the application.

use eventfull_core::{CLIP_PATH, ClipOwned, CommentOwned, DrawingOwned, GradeOwned, LabelOwned, MarkerKind, MarkerOwned, TypedItemOwned};
use shrink_wrap::prelude::DeserializeShrinkWrapOwned;

/// What a user item is, as far as eventfull knows its type.
#[derive(Debug, Clone, PartialEq)]
pub enum UserPayload {
    /// A marker, a note or a flag.
    Marker(MarkerOwned),
    /// A label.
    Label(LabelOwned),
    /// A grade.
    Grade(GradeOwned),
    /// A stroke or a shape.
    Drawing(DrawingOwned),
    /// A comment of a thread (MRK-5): the commentary lane draws it, not the edit layer.
    Comment(CommentOwned),
    /// A clip of an edit track (TL-163): its track's clip lane draws it, not the edit layer.
    Clip(ClipOwned),
    /// An application's own type, or bytes that don't decode as the type they name.
    Other,
}

impl UserPayload {
    /// `payload` read by its type's path when the type is one of eventfull_core's, of any version.
    pub fn of(payload: &TypedItemOwned) -> Self {
        if payload.ty.krate.crate_id != "eventfull_core" {
            return Self::Other;
        }
        let bytes = payload.value.as_slice();
        let read = match payload.ty.path.as_str() {
            "Marker" => MarkerOwned::from_ww_bytes_owned(bytes).map(Self::Marker),
            "Label" => LabelOwned::from_ww_bytes_owned(bytes).map(Self::Label),
            "Grade" => GradeOwned::from_ww_bytes_owned(bytes).map(Self::Grade),
            "Drawing" => DrawingOwned::from_ww_bytes_owned(bytes).map(Self::Drawing),
            "Comment" => CommentOwned::from_ww_bytes_owned(bytes).map(Self::Comment),
            CLIP_PATH => ClipOwned::from_ww_bytes_owned(bytes).map(Self::Clip),
            _ => return Self::Other,
        };
        read.unwrap_or(Self::Other)
    }

    /// The text a person edits in place: a marker's name, a label's text, a grade's note; a comment is edited in the
    /// composer.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Marker(m) => Some(&m.name),
            Self::Label(l) => Some(&l.text),
            Self::Grade(g) => Some(&g.note),
            Self::Drawing(_) | Self::Comment(_) | Self::Clip(_) | Self::Other => None,
        }
    }

    /// This payload with its in-place text set to `text`; none for a payload with no such text.
    pub fn with_text(&self, text: &str) -> Option<Self> {
        let mut p = self.clone();
        match &mut p {
            Self::Marker(m) => text.clone_into(&mut m.name),
            Self::Label(l) => text.clone_into(&mut l.text),
            Self::Grade(g) => text.clone_into(&mut g.note),
            Self::Drawing(_) | Self::Comment(_) | Self::Clip(_) | Self::Other => return None,
        }
        Some(p)
    }

    /// Whether it is a flag.
    pub fn is_flag(&self) -> bool {
        matches!(self, Self::Marker(m) if m.kind == MarkerKind::Flag)
    }

    /// The payload as a typed item of eventfull_core; none for [UserPayload::Other].
    ///
    /// # Errors
    ///
    /// The value did not encode.
    pub fn to_typed(&self) -> Result<Option<TypedItemOwned>, crate::IntentError> {
        Ok(Some(match self {
            Self::Marker(m) => crate::typed("Marker", m)?,
            Self::Label(l) => crate::typed("Label", l)?,
            Self::Grade(g) => crate::typed("Grade", g)?,
            Self::Drawing(d) => crate::typed("Drawing", d)?,
            Self::Comment(c) => crate::typed("Comment", c)?,
            Self::Clip(c) => crate::typed(CLIP_PATH, c)?,
            Self::Other => return Ok(None),
        }))
    }
}
