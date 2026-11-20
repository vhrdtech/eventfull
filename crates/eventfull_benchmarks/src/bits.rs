//! Bit packing helpers: LSB-first packing into bytes, read with one unaligned load.

/// Bytes of padding after packed data, so a read never runs past the buffer.
pub(crate) const PAD: usize = 16;

pub(crate) fn bits_needed(x: u64) -> u32 {
    64 - x.leading_zeros()
}

/// Appends `vals` packed at `width` bits each, LSB first, padded to a whole byte.
pub(crate) fn pack(out: &mut Vec<u8>, vals: impl Iterator<Item = u64>, width: u32) {
    if width == 0 {
        return;
    }
    let mut acc: u128 = 0;
    let mut n: u32 = 0;
    for v in vals {
        debug_assert!(width == 64 || v < (1u64 << width), "value wider than width");
        acc |= (v as u128) << n;
        n += width;
        while n >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            n -= 8;
        }
    }
    if n > 0 {
        out.push(acc as u8);
    }
}

#[inline(always)]
pub(crate) fn mask(width: u32) -> u64 {
    if width >= 64 { u64::MAX } else { (1u64 << width) - 1 }
}

/// Reads `width` bits at bit position `bitpos`. `buf` must have [PAD] bytes after the data.
#[inline(always)]
pub(crate) fn read_bits(buf: &[u8], bitpos: usize, width: u32) -> u64 {
    let byte = bitpos >> 3;
    let sh = (bitpos & 7) as u32;
    debug_assert!(byte + 16 <= buf.len(), "read past padding");
    if width <= 56 {
        let w = u64::from_le_bytes(buf[byte..byte + 8].try_into().expect("PAD bytes follow the data"));
        (w >> sh) & mask(width)
    } else {
        let w = u128::from_le_bytes(buf[byte..byte + 16].try_into().expect("PAD bytes follow the data"));
        ((w >> sh) as u64) & mask(width)
    }
}

pub(crate) fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

pub(crate) fn unzigzag(v: u64) -> i64 {
    (v >> 1).cast_signed() ^ -(v & 1).cast_signed()
}

pub(crate) fn put_uvar(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline(always)]
pub(crate) fn get_uvar(buf: &[u8], pos: &mut usize) -> u64 {
    let mut v = 0u64;
    let mut sh = 0;
    loop {
        let b = buf[*pos];
        *pos += 1;
        v |= ((b & 0x7f) as u64) << sh;
        if b < 0x80 {
            return v;
        }
        sh += 7;
    }
}
