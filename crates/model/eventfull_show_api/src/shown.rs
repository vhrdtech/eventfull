//! What goes in and what comes out.

use eventfull_look::Severity;
use shrink_wrap::prelude::*;
use ww_tape::TypeRef;
#[cfg(feature = "std")]
use ww_tape::TypeRefOwned;

/// Items of one type to show.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Batch<'i> {
    /// The type of all of them. None for a track that names none: its items are bytes.
    pub ty: Option<TypeRef<'i>>,
    /// The significant digits a number in a text is written with.
    pub digits: u8,
    /// The items. At most [ITEMS_MAX](crate::ITEMS_MAX), of [BATCH_BYTES_MAX](crate::BATCH_BYTES_MAX) together.
    pub items: RefVec<'i, BatchItem<'i>>,
}

/// An item to show.
///
/// It comes without its time and its place in the track: how it looks hangs on neither, so like items are asked for once.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct BatchItem<'i> {
    /// Its flags, as the track keeps them.
    pub flags: u32,
    /// Its bytes, as the type writes them. At most [ITEM_BYTES_MAX](crate::ITEM_BYTES_MAX).
    pub payload: RefVec<'i, u8>,
}

/// The items of a group to sum up.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct GroupBatch<'i> {
    /// How many items the group has. More than are here where it is large: these are its first ones.
    pub count: u64,
    /// The first items of the group, in order.
    pub first: Batch<'i>,
}

/// How the items of a [Batch] are shown.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ShownBatch<'i> {
    /// One for each item of the batch, in its order.
    pub items: RefVec<'i, ShownItem<'i>>,
}

/// How an item is shown.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ShownItem<'i> {
    /// Its text in the lane, and the title of its card. Empty for no text.
    pub label: &'i str,
    /// A shorter one, for a lane without room for [label](Self::label). The card of a group counts the items that share one:
    /// `read`, `NACK`. Empty for none.
    pub short: &'i str,
    /// Its colour. None leaves the lane's.
    pub colour: Option<Colour>,
    /// How bad it is. A lane draws an error red and a warning amber, over any colour.
    pub severity: Severity,
    /// The row of the lane it is drawn in, by name: a row for each name, in the order they first come. None in a lane whose
    /// other items have one is a row of its own.
    pub row: Option<&'i str>,
    /// Its one number: beside the title of its card, and what tells the strongest item of a group.
    pub value: Option<ShownValue<'i>>,
    /// The rows of its card. At most [DETAILS_MAX](crate::DETAILS_MAX).
    pub details: RefVec<'i, DetailRow<'i>>,
}

/// A number with its unit.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ShownValue<'i> {
    /// The number. NaN and the infinities are no value.
    pub number: f64,
    /// Its unit, empty for none.
    pub unit: &'i str,
}

/// A row of a card.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct DetailRow<'i> {
    /// What it is: `Address`.
    pub name: &'i str,
    /// Its value as text: `0x1F40`.
    pub value: &'i str,
    /// The value's unit, empty for none.
    pub unit: &'i str,
}

/// What a group's card shows of its items together.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct Summary<'i> {
    /// Its rows. At most [SUMMARY_ROWS_MAX](crate::SUMMARY_ROWS_MAX).
    pub rows: RefVec<'i, DetailRow<'i>>,
}

/// A colour of the theme for items, by its name. Each theme says what it looks like.
///
/// Red and amber as signs of trouble are not among them: [ShownItem::severity] says that.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    ww_repr = unib32
)]
pub enum Colour {
    /// `blue`
    Blue,
    /// `purple`
    Purple,
    /// `green`
    Green,
    /// `teal`
    Teal,
    /// `brown`
    Brown,
    /// `grey`
    Grey,
}

impl Colour {
    /// Every colour, in the order of the theme's categories.
    pub const ALL: [Self; 6] = [Self::Blue, Self::Purple, Self::Green, Self::Teal, Self::Brown, Self::Grey];

    /// Its name. A colour of a newer version has none.
    pub const fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Green => "green",
            Self::Teal => "teal",
            Self::Brown => "brown",
            Self::Grey => "grey",
            Self::Unknown(_) => return None,
        })
    }

    /// The colour of this name, if there is one.
    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|colour| colour.name() == Some(name))
    }

    /// The theme's category of it, 0 and up. None for a colour of a newer version.
    pub const fn category(self) -> Option<u8> {
        Some(match self {
            Self::Blue => 0,
            Self::Purple => 1,
            Self::Green => 2,
            Self::Teal => 3,
            Self::Brown => 4,
            Self::Grey => 5,
            Self::Unknown(_) => return None,
        })
    }

    /// The colour of the theme's category `category`.
    pub fn of_category(category: u8) -> Option<Self> {
        Self::ALL.get(usize::from(category)).copied()
    }
}

/// Why items cannot be shown. The app shows their plain fields.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum ShowError<'i> {
    /// It knows nothing of items of this type.
    NoType,
    /// The bundle that defines the type was not given, see [describe](crate::ShowModuleApi).
    NoBundle,
    /// It failed.
    Failed {
        /// Why, in a sentence.
        reason: &'i str,
    },
}
