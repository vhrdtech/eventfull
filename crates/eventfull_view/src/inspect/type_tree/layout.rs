//! Where the parts of a value lie in its bytes, while everything before them has a fixed length.
//!
//! The rules are `shrink_wrap`'s: bits and nibbles pack, whole bytes align, lengths go to the back as nibbles, and an
//! evolvable (`Unsized`) value inside another has its own bytes and its length at the back of the outer one.

use eventfull_field::StoredAt;
use exact_units::{Bytes, Count, units};
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::NumericAnyTypeOwned;
use ww_self::{
    ApiBundleOwned, FieldOwned, FieldsOwned, GenericArgOwned, ItemEnumOwned, ItemStructOwned, Length, NumericBaseType, Repr, TypeOwned,
};

use super::structure::wrapper_by_name;

/// A length in bits.
pub type Bits = Count<units::Bit, u64>;

/// The most types and variants laid out for one tree; past it a size is [Size::Unknown].
pub const LAYOUT_STEPS_MAX: u32 = 1 << 20;

/// The deepest nesting laid out: a level of the tree is up to three here.
const DEPTH_MAX: u32 = 128;

/// The furthest end laid out: 32 TiB in bits, past any item, and far from the end of a `u64`.
const END_MAX: u64 = 1 << 48;

/// How long a value of a type is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// The same for every value.
    Fixed(Bits),
    /// It depends on the value.
    Varies,
    /// A definition it needs is not at hand, or the type is too large to lay out.
    Unknown,
}

impl Size {
    /// The whole bytes a fixed size takes.
    pub fn bytes(self) -> Option<Bytes<u64>> {
        match self {
            Self::Fixed(bits) => Some(Bytes::new(bits.get().div_ceil(8))),
            Self::Varies | Self::Unknown => None,
        }
    }
}

/// Why the end of a part is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Loose {
    Varies,
    Unknown,
}

/// How far a value is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Pos {
    /// Bits from the front.
    pub front: u64,
    /// Nibbles of lengths collected for the back.
    pub back: u64,
}

impl Pos {
    /// The bytes of a value that ends here.
    fn closed(self) -> u64 {
        let front = if self.back == 0 {
            self.front
        } else {
            self.front.next_multiple_of(4)
        };
        (front + 4 * self.back).div_ceil(8)
    }
}

/// Lays types of one prepared bundle out.
pub(super) struct Layout<'a> {
    bundle: &'a ApiBundleOwned,
    stored: Option<StoredAt>,
    steps_left: u32,
    /// Where the first bit written since it was cleared lies.
    pub first: Option<u64>,
}

type Laid = Result<Pos, Loose>;

impl<'a> Layout<'a> {
    pub fn new(bundle: &'a ApiBundleOwned, stored: Option<StoredAt>) -> Self {
        Self { bundle, stored, steps_left: LAYOUT_STEPS_MAX, first: None }
    }

    /// The size of a value of `ty` by itself.
    pub fn size(&mut self, ty: &TypeOwned) -> Size {
        let laid = self.inner(Pos::default(), ty, 0);
        let evolves = self.is_unsized(ty, 0);
        match (laid, evolves) {
            (Ok(end), Ok(true)) => Size::Fixed(Bits::new(end.closed() * 8)),
            (Ok(end), Ok(false)) => Size::Fixed(Bits::new(end.front + 4 * end.back)),
            (Err(Loose::Varies), _) => Size::Varies,
            (Err(Loose::Unknown), _) | (_, Err(_)) => Size::Unknown,
        }
    }

    /// The size of an item of type `ty` in its track: whole bytes, the lengths at its back among them.
    pub fn item_size(&mut self, ty: &TypeOwned) -> Size {
        match self.inner(Pos::default(), ty, 0) {
            Ok(end) => Size::Fixed(Bits::new(end.closed() * 8)),
            Err(Loose::Varies) => Size::Varies,
            Err(Loose::Unknown) => Size::Unknown,
        }
    }

    /// Whether the file surely holds `field` of a type of crate `owner`.
    pub fn holds(&self, owner: UNib32, field: &FieldOwned) -> bool {
        self.stored.is_none_or(|at| at.holds(owner, field))
    }

    /// `field`, one of `of` at `index`, written at `pos`.
    pub fn field(&mut self, pos: Pos, of: &[FieldOwned], index: usize, owner: UNib32, depth: u32) -> Laid {
        let field = of.get(index).ok_or(Loose::Unknown)?;
        if !self.holds(owner, field) {
            return Err(Loose::Unknown);
        }
        if let TypeOwned::Result { ok_ty, err_ty } = &field.ty {
            // the search for its flag goes over the fields before it
            self.spend(u32::try_from(index).map_err(|_too_many| Loose::Unknown)?)?;
            if has_flag_before(of, index) {
                return self.either(pos, ok_ty, err_ty, depth);
            }
        }
        self.value(pos, &field.ty, depth)
    }

    /// A value of `ty` as a part of another, written at `pos`.
    pub fn value(&mut self, pos: Pos, ty: &TypeOwned, depth: u32) -> Laid {
        if !self.is_unsized(ty, 0)? {
            return self.inner(pos, ty, depth);
        }
        let front = pos.front.next_multiple_of(8);
        let first = self.first.or(Some(front));
        let own = self.inner(Pos::default(), ty, depth);
        self.first = first;
        let bytes = own?.closed();
        let length = u32::try_from(bytes).map_err(|_too_long| Loose::Unknown)?;
        Ok(Pos {
            front: front + 8 * bytes,
            back: pos.back + UNib32(length).len_nibbles() as u64,
        })
    }

    /// The discriminant of a variant of `def`.
    pub fn discriminant(&mut self, pos: Pos, def: &ItemEnumOwned, discriminant: UNib32) -> Pos {
        let (align, width) = match def.repr {
            Repr::Nibble => (4, 4),
            Repr::BitAligned(bits) => (1, u64::from(bits)),
            Repr::UNib32 => (4, 4 * discriminant.len_nibbles() as u64),
            Repr::ByteAlignedU8 => (8, 8),
            Repr::ByteAlignedU16 => (8, 16),
            Repr::ByteAlignedU32 => (8, 32),
        };
        self.put(pos, align, width)
    }

    /// Whether `ty` keeps its own length inside another value.
    ///
    /// As `TypeOwned::is_unsized`, which follows a transparent struct that holds itself without an end.
    pub fn is_unsized(&self, ty: &TypeOwned, depth: u32) -> Result<bool, Loose> {
        if depth > DEPTH_MAX {
            return Err(Loose::Unknown);
        }
        match ty {
            TypeOwned::OutOfLine { type_idx } => self.is_unsized(self.defined(*type_idx)?, depth + 1),
            TypeOwned::Instance { .. } => wrapper_by_name(ty, self.bundle).map(|_wrapper| false).ok_or(Loose::Unknown),
            TypeOwned::Struct(def) if def.is_transparent() => self.is_unsized(&transparent(def)?.ty, depth + 1),
            TypeOwned::Struct(ItemStructOwned { size, .. }) | TypeOwned::Enum(ItemEnumOwned { size, .. }) => {
                Ok(*size == ElementSize::Unsized)
            }
            TypeOwned::Box(_) | TypeOwned::Series(_) | TypeOwned::RawUnsized => Ok(true),
            _ => Ok(false),
        }
    }

    fn spend(&mut self, steps: u32) -> Result<(), Loose> {
        self.steps_left = self.steps_left.checked_sub(steps).ok_or(Loose::Unknown)?;
        Ok(())
    }

    fn defined(&self, no: UNib32) -> Result<&'a TypeOwned, Loose> {
        self.bundle.get_ty(no.0).map(|(ty, _)| ty).map_err(|_not_defined| Loose::Unknown)
    }

    fn put(&mut self, pos: Pos, align: u64, width: u64) -> Pos {
        let start = pos.front.next_multiple_of(align);
        if width > 0 {
            self.first = self.first.or(Some(start));
        }
        Pos { front: start + width, back: pos.back }
    }

    /// A value of `ty` without its own length.
    fn inner(&mut self, pos: Pos, ty: &TypeOwned, depth: u32) -> Laid {
        self.spend(1)?;
        if depth > DEPTH_MAX {
            return Err(Loose::Unknown);
        }
        let deeper = depth + 1;
        match ty {
            TypeOwned::Bool | TypeOwned::Flag => Ok(self.put(pos, 1, 1)),
            TypeOwned::NumericAny(_) | TypeOwned::Range(_) | TypeOwned::RangeInclusive(_) => self.numbers(pos, ty),
            TypeOwned::OutOfLine { type_idx } => self.inner(pos, self.defined(*type_idx)?, deeper),
            TypeOwned::Instance { .. } => {
                let wrapper = wrapper_by_name(ty, self.bundle).ok_or(Loose::Unknown)?;
                self.inner(pos, wrapper.storage, deeper)
            }
            TypeOwned::Struct(def) => self.structure(pos, def, deeper),
            TypeOwned::Enum(def) => self.enumeration(pos, def, deeper),
            TypeOwned::Tuple(parts) => parts.iter().try_fold(pos, |pos, part| self.value(pos, part, deeper)),
            TypeOwned::Array { len: Length::Fixed(len), ty } => self.array(pos, len.0, ty, deeper),
            TypeOwned::Result { ok_ty, err_ty } => {
                let flagged = self.put(pos, 1, 1);
                self.either(flagged, ok_ty, err_ty, deeper)
            }
            // its length is the outer one's to write
            TypeOwned::Box(boxed) => self.inner(pos, boxed, deeper),
            TypeOwned::Array { len: Length::Param(_), .. } | TypeOwned::Param(_) => Err(Loose::Unknown),
            TypeOwned::Option { .. }
            | TypeOwned::String
            | TypeOwned::Vec(_)
            | TypeOwned::MaxLen { .. }
            | TypeOwned::Series(_)
            | TypeOwned::RawUnsized
            | TypeOwned::Char
            | TypeOwned::EnumSet(_) => Err(Loose::Varies),
        }
    }

    fn numbers(&mut self, pos: Pos, ty: &TypeOwned) -> Laid {
        let (base, times) = match ty {
            TypeOwned::NumericAny(number) => (base_of(number), 1),
            TypeOwned::Range(base) | TypeOwned::RangeInclusive(base) => (&**base, 2),
            _ => return Err(Loose::Unknown),
        };
        let (align, width) = width_of(base).ok_or(Loose::Varies)?;
        Ok((0..times).fold(pos, |pos, _nth| self.put(pos, align, width)))
    }

    fn structure(&mut self, pos: Pos, def: &ItemStructOwned, depth: u32) -> Laid {
        if def.is_transparent() {
            return self.inner(pos, &transparent(def)?.ty, depth);
        }
        if def.sparse {
            return Err(Loose::Varies);
        }
        self.fields(pos, &def.fields, def.crate_idx, depth)
    }

    fn fields(&mut self, pos: Pos, fields: &FieldsOwned, owner: UNib32, depth: u32) -> Laid {
        let fields = fields_of(fields);
        (0..fields.len()).try_fold(pos, |pos, index| self.field(pos, fields, index, owner, depth))
    }

    fn enumeration(&mut self, pos: Pos, def: &ItemEnumOwned, depth: u32) -> Laid {
        let mut end = None;
        for variant in &def.variants {
            self.spend(1)?;
            let start = self.discriminant(pos, def, variant.discriminant);
            let laid = self.fields(start, &variant.fields, def.crate_idx, depth)?;
            if end.is_some_and(|end| end != laid) {
                return Err(Loose::Varies);
            }
            end = Some(laid);
        }
        end.ok_or(Loose::Unknown)
    }

    fn either(&mut self, pos: Pos, ok: &TypeOwned, err: &TypeOwned, depth: u32) -> Laid {
        let ok = self.value(pos, ok, depth)?;
        let err = self.value(pos, err, depth)?;
        if ok == err { Ok(ok) } else { Err(Loose::Varies) }
    }

    /// `len` values of `ty`. How far one reaches depends only on where in a byte it starts, so once a start comes
    /// again, the rest is that many times the same.
    fn array(&mut self, start: Pos, len: u32, ty: &TypeOwned, depth: u32) -> Laid {
        // the end of the element before the one that starts at each bit of a byte
        let mut seen: [Option<(u32, Pos)>; 8] = [None; 8];
        let mut pos = start;
        let mut done = 0;
        while done < len {
            let bit = (pos.front % 8) as usize;
            let before = seen.get_mut(bit).ok_or(Loose::Unknown)?;
            if let Some((from, then)) = before.replace((done, pos)) {
                let round = done - from;
                let rounds = (len - done) / round;
                pos = Pos {
                    front: further(pos.front, pos.front - then.front, rounds)?,
                    back: further(pos.back, pos.back - then.back, rounds)?,
                };
                // fewer elements than a round are left
                return (0..(len - done) % round).try_fold(pos, |pos, _nth| self.value(pos, ty, depth));
            }
            pos = self.value(pos, ty, depth)?;
            done += 1;
        }
        Ok(pos)
    }
}

/// `at` and `times` times `step` more.
fn further(at: u64, step: u64, times: u32) -> Result<u64, Loose> {
    let end = step.checked_mul(u64::from(times)).and_then(|more| at.checked_add(more));
    end.filter(|&end| end <= END_MAX).ok_or(Loose::Unknown)
}

/// The fields of a struct or a variant.
pub(super) fn fields_of(fields: &FieldsOwned) -> &[FieldOwned] {
    match fields {
        FieldsOwned::Named(fields) | FieldsOwned::Unnamed(fields) => fields,
        FieldsOwned::Unit => &[],
    }
}

/// Whether the presence bit of field `index` stands before it, as a field of its own of the same name.
pub(super) fn has_flag_before(of: &[FieldOwned], index: usize) -> bool {
    let Some(name) = of.get(index).and_then(|field| field.ident.as_ref()) else {
        return false;
    };
    of.iter().take(index).any(|before| before.is_flag() && before.ident.as_ref() == Some(name))
}

fn transparent(def: &ItemStructOwned) -> Result<&FieldOwned, Loose> {
    def.transparent_field().map_err(|_malformed| Loose::Unknown)
}

fn base_of(number: &NumericAnyTypeOwned) -> &NumericBaseType {
    match number {
        NumericAnyTypeOwned::Base(base) | NumericAnyTypeOwned::SubType { base, .. } | NumericAnyTypeOwned::ShiftScale { base, .. } => base,
    }
}

/// The alignment and width of a number in bits, None for one whose length is in its value.
fn width_of(base: &NumericBaseType) -> Option<(u64, u64)> {
    Some(match base {
        NumericBaseType::Nibble => (4, 4),
        NumericBaseType::U8 | NumericBaseType::I8 => (8, 8),
        NumericBaseType::U16 | NumericBaseType::I16 | NumericBaseType::F16 => (8, 16),
        NumericBaseType::U32 | NumericBaseType::I32 | NumericBaseType::F32 => (8, 32),
        NumericBaseType::U64 | NumericBaseType::I64 | NumericBaseType::F64 => (8, 64),
        NumericBaseType::U128 | NumericBaseType::I128 => (8, 128),
        NumericBaseType::UB(bits) => (1, u64::from(bits.0)),
        NumericBaseType::IB(bits) => (1, u64::from(bits.0)),
        NumericBaseType::UQ { m, n } => (1, u64::from(*m) + u64::from(*n)),
        NumericBaseType::IQ { m, n } => (1, 1 + u64::from(*m) + u64::from(*n)),
        _ => return None,
    })
}

/// The type arguments among `args`.
pub(super) fn type_args(args: &[GenericArgOwned]) -> impl Iterator<Item = &TypeOwned> {
    args.iter().filter_map(|arg| match arg {
        GenericArgOwned::Type(ty) => Some(ty),
        GenericArgOwned::Const(_) | GenericArgOwned::ConstParam(_) => None,
    })
}
