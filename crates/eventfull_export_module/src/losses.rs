//! The usual losses, each in the same words in every format.

use eventfull_export_api::{LossKind, LossOwned, Place};

use crate::text::RATIO_DIGITS;

fn loss(place: Place, kind: LossKind, text: impl Into<String>) -> LossOwned {
    LossOwned { place, kind, text: text.into() }
}

/// Numbers are rounded to so many decimals, as set.
pub fn decimals(place: Place, decimals: u8) -> LossOwned {
    loss(place, LossKind::Rounded, format!("Numbers are rounded to {decimals} decimals, as set."))
}

/// Fractions are rounded to [RATIO_DIGITS] digits as text.
pub fn ratio_rounded(place: Place) -> LossOwned {
    let text = format!("Numbers whose decimals never end are rounded to {RATIO_DIGITS} digits.");
    loss(place, LossKind::Rounded, text)
}

/// Fractions are rounded to a double-precision number.
pub fn ratio_to_double(place: Place) -> LossOwned {
    loss(place, LossKind::Rounded, "Numbers whose decimals never end are rounded to about 16 digits.")
}

/// Values are scaled as double-precision numbers.
pub fn scaled_to_double(place: Place) -> LossOwned {
    loss(place, LossKind::Rounded, "Scaled values are rounded to about 16 digits.")
}

/// Numbers of more than so many digits are written as text.
pub fn long_number_as_text(place: Place, digits_max: u8) -> LossOwned {
    let text = format!("Numbers of more than {digits_max} digits are written as text, to stay exact.");
    loss(place, LossKind::AsText, text)
}

/// Infinity, NaN and numbers outside a spreadsheet's range are written as text.
pub fn out_of_range_as_text(place: Place) -> LossOwned {
    loss(
        place,
        LossKind::AsText,
        "Infinity, NaN and numbers beyond a spreadsheet's range are written as text.",
    )
}

/// Infinity and NaN are written as text.
pub fn not_finite_as_text(place: Place) -> LossOwned {
    loss(place, LossKind::AsText, "Infinity and NaN are written as text.")
}

/// Decimals are written as text: their number of decimals differs from row to row.
pub fn decimal_as_text(place: Place) -> LossOwned {
    let text = "Decimal numbers are written as text: the number of decimals differs from row to row.";
    loss(place, LossKind::AsText, text)
}

/// Text of more than so many characters is cut.
pub fn text_cut(place: Place, chars_max: u32) -> LossOwned {
    loss(place, LossKind::Cut, format!("Text of more than {chars_max} characters is cut."))
}

/// Text a spreadsheet would run as a formula gets a `'` in front.
pub fn formula_mark(place: Place) -> LossOwned {
    loss(place, LossKind::AsText, "Text that a spreadsheet would run as a formula gets a ' in front.")
}

/// Dates were asked for, and the clock has none.
pub fn no_date(place: Place) -> LossOwned {
    loss(place, LossKind::NotHeld, "The clock has no date. Times are written as seconds from the start.")
}

/// Times are rounded to the nanosecond.
pub fn time_rounded(place: Place) -> LossOwned {
    loss(place, LossKind::Rounded, "Times are rounded to the nanosecond.")
}

/// Dates are written as text, which keeps the nanoseconds.
pub fn date_as_text(place: Place) -> LossOwned {
    let text = "Dates are written as text: a spreadsheet's own dates would lose the nanoseconds.";
    loss(place, LossKind::AsText, text)
}

/// Times are given in steps of so much, such as `1 µs`.
pub fn time_steps(place: Place, step: &str) -> LossOwned {
    loss(place, LossKind::Rounded, format!("Times are given in steps of {step}."))
}

/// Whole numbers beyond 2^53 are exact in the file, but many programs read them rounded.
pub fn read_rounded(place: Place) -> LossOwned {
    let text = "Whole numbers beyond 2^53 are written in full, but many programs read them rounded.";
    loss(place, LossKind::ReadRounded, text)
}

/// Frames that were not recorded are written as silence; how many, where known.
pub fn missing_as_silence(place: Place, frames: Option<u64>) -> LossOwned {
    let text = match frames {
        None => "Frames that were not recorded are written as silence.".to_owned(),
        Some(1) => "1 frame that was not recorded is written as silence.".to_owned(),
        Some(n) => format!("{n} frames that were not recorded are written as silence."),
    };
    loss(place, LossKind::Filled, text)
}

/// The format has no place for `what`, such as `the unit`.
pub fn not_held(place: Place, what: &str) -> LossOwned {
    loss(place, LossKind::NotHeld, format!("The format has no place for {what}."))
}

/// The format asks for `what`, which is not recorded, such as `the checksum`.
pub fn asked_as_zero(place: Place, what: &str) -> LossOwned {
    let text = format!("The format asks for {what}, which is not recorded. It is written as 0.");
    loss(place, LossKind::Filled, text)
}

/// Names are changed to what the format allows.
pub fn names_changed(place: Place) -> LossOwned {
    let text = "Names are changed where the format does not allow their characters or length.";
    loss(place, LossKind::Renamed, text)
}
