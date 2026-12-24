//! A table as a group: a channel for each column.

use std::borrow::Cow;

use eventfull_export_module::api::{ColumnOwned, DataOwned, IntType, Kind, LossKind, LossOwned, Place, Role};
use eventfull_export_module::settings::{DecimalSign, ValueSettings};
use eventfull_export_module::text::Wording;
use eventfull_export_module::{Cell, Result, bad_block, failed, losses, unfit};

use crate::blocks::{Blocks, shown};
use crate::group::{About, Channel, Form, Group};
use crate::plan::{Draft, Exact, Names, WHOLE_MAX};

/// The most digits of a decimal number that every double keeps.
const DIGITS_MAX: u8 = 15;

/// A table being written.
pub(crate) struct Table {
    pub(crate) group: Group,
    track: u16,
    /// The start of the track in ticks.
    start: i64,
    words: Wording,
    fields: Vec<Field>,
    axis: Axis,
    seen: Seen,
    exact: Exact,
}

/// The column behind a channel.
struct Field {
    column: usize,
    kind: Kind,
    form: Form,
    /// Which stream has its values.
    stream: usize,
}

/// Whether the first channel can be the time axis.
struct Axis {
    /// The last time.
    last: Option<i64>,
    /// There is a time column, and so far every row has a time that is not before the last.
    holds: bool,
}

/// What only the cells can show.
#[derive(Default)]
struct Seen {
    empty: bool,
    far: bool,
    nul: bool,
}

/// What a cell is in the record.
enum Written<'a> {
    /// Its first bytes, as many as the channel has.
    Bytes([u8; 16]),
    Beside(Cow<'a, [u8]>),
    Nothing,
}

impl Table {
    pub(crate) fn plan(draft: &mut Draft<'_>, columns: &[ColumnOwned]) -> Result<Self> {
        let time = |column: &ColumnOwned| column.kind == Kind::Time;
        let starts = columns.iter().position(|column| time(column) && column.role == Role::Start);
        let axis = starts.or_else(|| columns.iter().position(time));
        let mut order: Vec<_> = columns.iter().enumerate().collect();
        // the time axis stands first
        order.sort_by_key(|(n, _)| Some(*n) != axis);
        let (mut names, mut streams) = (Names::default(), 0);
        let (mut channels, mut fields) = (Vec::new(), Vec::new());
        for (n, column) in order {
            let place = Place::Part { track: draft.n, part: n as u16 };
            let form = form(draft, column.kind, place)?;
            let time = column.kind == Kind::Time;
            channels.push(Channel {
                name: names.name(&column.name, n),
                unit: if time { "s".to_owned() } else { column.unit.clone() },
                description: column.description.clone(),
                form,
                scale: time.then(|| draft.ticks(place)),
                parts: Vec::new(),
            });
            fields.push(Field { column: n, kind: column.kind, form, stream: streams });
            streams += usize::from(form.is_beside());
        }
        names.tell(draft);
        let about = About {
            name: draft.track.name.clone(),
            comment: core::mem::take(&mut draft.comment),
            channels,
            timed: axis.is_some(),
            marked: true,
            bus: false,
        };
        Ok(Self {
            group: Group::new(about),
            track: draft.n,
            start: draft.track.clock.start,
            words: Wording::new(draft.track.clock, ValueSettings::default(), DecimalSign::Point).exact(),
            fields,
            axis: Axis { last: None, holds: axis.is_some() },
            seen: Seen::default(),
            exact: draft.exact_ticks(),
        })
    }

    pub(crate) fn take(&mut self, data: &DataOwned, blocks: &mut Blocks) -> Result<()> {
        let DataOwned::Table(columns) = data else {
            return Err(bad_block("The block holds no rows of a table."));
        };
        let rows = columns.first().map_or(0, |cells| cells.values.len());
        for row in 0..rows {
            for (n, field) in self.fields.iter().enumerate() {
                let cells = columns.get(field.column).ok_or_else(|| bad_block("The block has fewer columns than the table."))?;
                let cell = Cell::of(field.kind, cells, row);
                let written = self.seen.write(field, cell, self.start, &self.words)?;
                if let (Cell::Time(at), Written::Bytes(_)) = (cell, &written) {
                    self.exact.see(at - self.start);
                }
                if n == 0 && self.axis.holds {
                    self.axis.see(cell, &written);
                }
                put(&mut self.group, n, field, &written)?;
            }
            self.group.end(blocks)?;
        }
        Ok(())
    }

    /// Ends the table: no row follows. What only its cells could show goes to `told`.
    pub(crate) fn close(&mut self, blocks: &mut Blocks, told: &mut Vec<LossOwned>) -> Result<()> {
        self.group.close(blocks)?;
        let had_axis = core::mem::replace(&mut self.group.about.timed, self.axis.holds);
        let Seen { empty, far, nul } = self.seen;
        let losses = [
            (empty, "Empty cells are written like ones that were not recorded."),
            (far, "Times of more than 2^63 ticks from the start are written like ones that were not recorded."),
            (nul, "The character NUL ends a text in this format. It is written as \u{2400}."),
            (
                had_axis && !self.axis.holds,
                "The table has no time axis: a row has no time, or one before the row above.",
            ),
        ];
        let place = Place::Track(self.track);
        let found = losses.into_iter().filter(|(found, _)| *found);
        told.extend(found.map(|(_, text)| LossOwned { place, kind: LossKind::NotHeld, text: text.to_owned() }));
        told.extend(self.exact.loss());
        Ok(())
    }
}

/// How the values of a column stand in the record. Tells what they lose.
fn form(draft: &mut Draft<'_>, kind: Kind, place: Place) -> Result<Form> {
    let long = "The numbers may have more digits than a number of the format holds. They are written as text, to stay exact.";
    Ok(match kind {
        Kind::Bool => Form::Unsigned(1),
        Kind::Int { min, max } => {
            let form = whole(IntType::of(min, max));
            if form == Form::Text {
                draft.lose(place, LossKind::AsText, long);
            } else if min.unsigned_abs().max(max.unsigned_abs()) > WHOLE_MAX {
                draft.losses.push(losses::read_rounded(place));
            }
            form
        }
        Kind::Decimal { digits_max } if digits_max <= DIGITS_MAX => {
            let text = "Decimal numbers are written as doubles, which keep their digits but not how many decimals they had.";
            draft.lose(place, LossKind::Rounded, text);
            Form::Float(8)
        }
        Kind::Decimal { .. } => {
            draft.lose(place, LossKind::AsText, long);
            Form::Text
        }
        Kind::Ratio { .. } => {
            draft.losses.push(losses::ratio_to_double(place));
            Form::Float(8)
        }
        Kind::F32 => Form::Float(4),
        Kind::F64 => Form::Float(8),
        Kind::Text { .. } => Form::Text,
        Kind::Bytes { .. } => Form::Bytes,
        Kind::Time => Form::Signed(8),
        Kind::Unknown(_) => return Err(unfit(place, "This version does not know the type of the column.")),
    })
}

/// The channel of whole numbers of `kind`: text where they are wider than any the format has.
const fn whole(kind: IntType) -> Form {
    match kind {
        IntType::U8 => Form::Unsigned(1),
        IntType::I8 => Form::Signed(1),
        IntType::U16 => Form::Unsigned(2),
        IntType::I16 => Form::Signed(2),
        IntType::U32 => Form::Unsigned(4),
        IntType::I32 => Form::Signed(4),
        IntType::U64 => Form::Unsigned(8),
        IntType::I64 => Form::Signed(8),
        IntType::I128 => Form::Text,
    }
}

impl Axis {
    fn see(&mut self, cell: Cell<'_>, written: &Written<'_>) {
        match (cell, written) {
            (Cell::Time(at), Written::Bytes(_)) if self.last.is_none_or(|last| last <= at) => self.last = Some(at),
            _ => self.holds = false,
        }
    }
}

impl Seen {
    /// What `cell` is in the record. Times count from `start`.
    fn write<'a>(&mut self, field: &Field, cell: Cell<'a>, start: i64, words: &Wording) -> Result<Written<'a>> {
        Ok(match (field.form, cell) {
            // a fraction over 0 is no number
            (_, Cell::NotRecorded | Cell::Ratio { den: 0, .. }) => Written::Nothing,
            (_, Cell::Empty) => {
                self.empty = true;
                Written::Nothing
            }
            (Form::Bytes, Cell::Bytes(bytes)) => Written::Beside(Cow::Borrowed(bytes)),
            (Form::Text, Cell::Text(text)) => {
                self.nul |= text.contains('\0');
                Written::Beside(ended(shown(text).into_owned()))
            }
            (Form::Text, cell) => Written::Beside(ended(words.text(cell).ok_or_else(foreign)?)),
            (Form::Signed(8), Cell::Time(at)) => {
                if let Some(at) = at.checked_sub(start) {
                    Written::Bytes(i128::from(at).to_le_bytes())
                } else {
                    self.far = true;
                    Written::Nothing
                }
            }
            // the low bytes of a number that fits are the number
            (Form::Unsigned(_) | Form::Signed(_), Cell::Int(n)) => Written::Bytes(n.to_le_bytes()),
            (Form::Unsigned(_), Cell::Bool(yes)) => Written::Bytes(u128::from(yes).to_le_bytes()),
            (Form::Float(4), Cell::F32(v)) => Written::Bytes(u128::from(v.to_bits()).to_le_bytes()),
            (Form::Float(8), cell) => Written::Bytes(u128::from(double(cell)?.to_bits()).to_le_bytes()),
            _ => return Err(foreign()),
        })
    }
}

/// The nearest double of a number.
fn double(cell: Cell<'_>) -> Result<f64> {
    match cell {
        Cell::F64(v) => Ok(v),
        Cell::Decimal { mantissa, exponent } => format!("{mantissa}e{exponent}").parse().map_err(failed),
        Cell::Ratio { num, den } => Ok(num as f64 / den as f64),
        _ => Err(foreign()),
    }
}

/// `text` with the zero that ends it.
fn ended(text: String) -> Cow<'static, [u8]> {
    let mut bytes = text.into_bytes();
    bytes.push(0);
    Cow::Owned(bytes)
}

fn foreign() -> eventfull_export_module::api::ExportErrorOwned {
    bad_block("A cell is not of its column's type.")
}

/// Adds the cell of channel `n` to the record.
fn put(group: &mut Group, n: usize, field: &Field, written: &Written<'_>) -> Result<()> {
    let width = field.form.width() as usize;
    match written {
        Written::Bytes(bytes) => group.put(bytes.get(..width).ok_or_else(foreign)?),
        Written::Beside(bytes) => group.beside(field.stream, bytes)?,
        Written::Nothing => {
            group.mark(n);
            match field.form {
                Form::Text => group.beside(field.stream, &[0])?,
                Form::Bytes => group.beside(field.stream, &[])?,
                _ => group.zeros(width),
            }
        }
    }
    Ok(())
}
