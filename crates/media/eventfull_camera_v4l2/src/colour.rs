//! The kernel's numbers of colours (`enum v4l2_colorspace` and its three companions) as the contract's words.

use eventfull_camera_in::{Colour, ColourMatrix, ColourRange, ColourSpace, ColourTransfer};

/// The colours of a format: its space, then matrix, range and transfer.
pub(crate) fn colour(space: u32, [matrix, range, transfer]: [u32; 3]) -> Colour {
    Colour {
        space: self::space(space),
        matrix: self::matrix(matrix),
        range: self::range(range),
        transfer: self::transfer(transfer),
    }
}

fn space(code: u32) -> ColourSpace {
    match code {
        0 => ColourSpace::Unstated,
        1 => ColourSpace::Smpte170M,
        2 => ColourSpace::Smpte240M,
        3 => ColourSpace::Bt709,
        5 => ColourSpace::Bt470M,
        6 => ColourSpace::Bt470Bg,
        7 => ColourSpace::Jpeg,
        8 => ColourSpace::Srgb,
        9 => ColourSpace::OpRgb,
        10 => ColourSpace::Bt2020,
        11 => ColourSpace::Raw,
        12 => ColourSpace::DciP3,
        code => ColourSpace::Other { code },
    }
}

fn matrix(code: u32) -> ColourMatrix {
    match code {
        0 => ColourMatrix::Unstated,
        // 5 is the retired name of sYCC, the same matrix
        1 | 5 => ColourMatrix::Bt601,
        2 => ColourMatrix::Bt709,
        3 => ColourMatrix::Xv601,
        4 => ColourMatrix::Xv709,
        6 => ColourMatrix::Bt2020,
        7 => ColourMatrix::Bt2020Constant,
        8 => ColourMatrix::Smpte240M,
        code => ColourMatrix::Other { code },
    }
}

fn range(code: u32) -> ColourRange {
    match code {
        0 => ColourRange::Unstated,
        1 => ColourRange::Full,
        2 => ColourRange::Limited,
        code => ColourRange::Other { code },
    }
}

fn transfer(code: u32) -> ColourTransfer {
    match code {
        0 => ColourTransfer::Unstated,
        1 => ColourTransfer::Bt709,
        2 => ColourTransfer::Srgb,
        3 => ColourTransfer::OpRgb,
        4 => ColourTransfer::Smpte240M,
        5 => ColourTransfer::Linear,
        6 => ColourTransfer::DciP3,
        7 => ColourTransfer::Pq,
        code => ColourTransfer::Other { code },
    }
}
