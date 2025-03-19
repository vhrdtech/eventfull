#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Ty {
    Unit,
    Number {
        is_signed: bool,
        bits: u8,
        // unit: Option<SI>
    },
    // FloatingPoint {
    //     bits: u8,
    //     unit: Option<SI>
    // },
    Utf8String,
    ByteBuffer,
    // FixedByteBuffer,
    // Option(Box<Ty>),
    // Result(Box<Ty>, Box<Ty>),
    // Struct {},
    // Map {},
    // Array {},
    // Vec {},
}

impl Ty {
    pub fn u8() -> Self {
        Ty::Number {
            is_signed: false,
            bits: 8,
        }
    }

    pub fn u32() -> Self {
        Ty::Number {
            is_signed: false,
            bits: 32,
        }
    }

    pub fn is_variable_size(&self) -> bool {
        match self {
            Ty::Unit => false,
            Ty::Number { .. } => false,
            Ty::Utf8String => true,
            Ty::ByteBuffer => true,
        }
    }

    pub fn fixed_len(&self) -> Option<usize> {
        match self {
            Ty::Unit => Some(0),
            Ty::Number { bits, .. } => Some(*bits as usize / 8),
            Ty::Utf8String => None,
            Ty::ByteBuffer => None,
        }
    }
}
