#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Ty {
    Unit,
    Number {
        is_signed: bool,
        bits: u8,
        is_big_endian: bool,
        // unit: Option<SI>
    },
    FloatingPoint {
        bits: u8,
        //     unit: Option<SI>
    },
    Utf8String,
    ByteBuffer {
        format: BinaryFormat,
    },
    // List {
    //     ty: Box<Ty>,
    // },
    // FixedByteBuffer,
    // Option(Box<Ty>),
    // Result(Box<Ty>, Box<Ty>),
    // Struct {},
    // Map {},
    // Array {},
    // Vec {},
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum BinaryFormat {
    Raw,
    ShrinkWrap {
        global_type_id: u32,
        version_major: u32,
        version_minor: u32,
    },
    User {
        ty: &'static str,
    },
}

impl Ty {
    pub fn u8() -> Self {
        Ty::Number { is_signed: false, bits: 8, is_big_endian: false }
    }

    pub fn u32_be() -> Self {
        Ty::Number { is_signed: false, bits: 32, is_big_endian: true }
    }

    pub fn is_variable_size(&self) -> bool {
        match self {
            Ty::Unit => false,
            Ty::Number { .. } => false,
            Ty::FloatingPoint { .. } => false,
            Ty::Utf8String => true,
            Ty::ByteBuffer { .. } => true,
            // Ty::List { .. } => true,
        }
    }

    pub fn fixed_len(&self) -> Option<usize> {
        match self {
            Ty::Unit => Some(0),
            Ty::Number { bits, .. } | Ty::FloatingPoint { bits, .. } => Some(*bits as usize / 8),
            Ty::Utf8String => None,
            Ty::ByteBuffer { .. } => None,
            // Ty::List { .. } => None,
        }
    }
}
