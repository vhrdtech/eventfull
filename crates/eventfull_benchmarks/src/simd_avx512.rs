//! Hand-written AVX-512 kernels for the group layouts of `simd`: interleaved over 8 u32 lanes, interleaved over
//! 16 u32 lanes (one row per 512-bit register), and horizontal (VBMI byte permute plus VBMI2 funnel shift).
//! Each unpacks to u32 residuals and decodes to i64 ticks with the running-sum line, for widths 0..=32, with a
//! run-time width or a const width. The CPU is checked at run time; without the features the scalar code runs.
#![expect(unsafe_code, reason = "core::arch loads, stores and calls into target_feature functions")]
#![warn(clippy::undocumented_unsafe_blocks)]

use crate::data::Rng;
use crate::simd::{
    HBYTES, HGroup, LANES, N, VGroup, VWORDS, add_line, mask32, pack_h, pack_v, time_groups, unpack_h_rt, unpack_v, unpack_v_rt,
};
use std::hint::black_box;

const LANES16: usize = 16;
const ROWS16: usize = N / LANES16;
/// Words of a 16-lane interleaved group at width 32, plus one row so a straddling read stays in bounds.
const V16WORDS: usize = (ROWS16 + 1) * LANES16;
/// Blocks of 16 consecutive residuals in a group: what one 512-bit register holds.
const BLOCKS: usize = N / 16;
/// Widest residual the kernels handle; wider groups take the horizontal u64 fallback of the format.
const WIDTH_MAX: u32 = 32;

type V16Group = [u32; V16WORDS];

/// A packed group in one of the three layouts.
#[derive(Clone, Copy)]
enum Src<'a> {
    V8(&'a VGroup),
    V16(&'a V16Group),
    H(&'a HGroup),
}

/// Whether the kernel takes the width at run time or as a const parameter (33 monomorphised versions).
#[derive(Clone, Copy, Debug)]
enum Width {
    Run,
    Const,
}

fn pack_v16(vals: &[u32; N], w: u32) -> V16Group {
    let mut out = [0u32; V16WORDS];
    for l in 0..LANES16 {
        let mut acc: u64 = 0;
        let mut n = 0u32;
        let mut k = 0;
        for r in 0..ROWS16 {
            acc |= u64::from(vals[r * LANES16 + l]) << n;
            n += w;
            if n >= 32 {
                out[k * LANES16 + l] = acc as u32;
                k += 1;
                acc >>= 32;
                n -= 32;
            }
        }
        if n > 0 {
            out[k * LANES16 + l] = acc as u32;
        }
    }
    out
}

fn unpack_v16_scalar(src: &V16Group, w: u32, out: &mut [u32; N]) {
    let m = mask32(w);
    for r in 0..ROWS16 {
        let bit = r as u32 * w;
        let (k, sh) = ((bit / 32) as usize, bit % 32);
        for l in 0..LANES16 {
            let lo = src[k * LANES16 + l] >> sh;
            let v = if sh + w > 32 {
                lo | (src[(k + 1) * LANES16 + l] << (32 - sh))
            } else {
                lo
            };
            out[r * LANES16 + l] = v & m;
        }
    }
}

/// Whether the AVX-512 kernels of this layout can run on this CPU.
fn has_avx512(src: Src<'_>) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let f = std::arch::is_x86_feature_detected!("avx512f");
        match src {
            Src::V8(_) | Src::V16(_) => f,
            Src::H(_) => {
                f && std::arch::is_x86_feature_detected!("avx512bw")
                    && std::arch::is_x86_feature_detected!("avx512vbmi")
                    && std::arch::is_x86_feature_detected!("avx512vbmi2")
            }
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = src;
        false
    }
}

fn unpack_scalar(src: Src<'_>, w: u32, out: &mut [u32; N]) {
    match src {
        Src::V8(s) => unpack_v_rt(s, w, out),
        Src::V16(s) => unpack_v16_scalar(s, w, out),
        Src::H(s) => unpack_h_rt(s, w, out),
    }
}

/// Picks the const-width instance for `w`; width 0 and the run-time path share instance 0.
macro_rules! by_width {
    ($w:expr, $f:ident ( $($a:expr),* )) => {
        match $w {
            1 => $f::<1>($($a),*), 2 => $f::<2>($($a),*), 3 => $f::<3>($($a),*), 4 => $f::<4>($($a),*),
            5 => $f::<5>($($a),*), 6 => $f::<6>($($a),*), 7 => $f::<7>($($a),*), 8 => $f::<8>($($a),*),
            9 => $f::<9>($($a),*), 10 => $f::<10>($($a),*), 11 => $f::<11>($($a),*), 12 => $f::<12>($($a),*),
            13 => $f::<13>($($a),*), 14 => $f::<14>($($a),*), 15 => $f::<15>($($a),*), 16 => $f::<16>($($a),*),
            17 => $f::<17>($($a),*), 18 => $f::<18>($($a),*), 19 => $f::<19>($($a),*), 20 => $f::<20>($($a),*),
            21 => $f::<21>($($a),*), 22 => $f::<22>($($a),*), 23 => $f::<23>($($a),*), 24 => $f::<24>($($a),*),
            25 => $f::<25>($($a),*), 26 => $f::<26>($($a),*), 27 => $f::<27>($($a),*), 28 => $f::<28>($($a),*),
            29 => $f::<29>($($a),*), 30 => $f::<30>($($a),*), 31 => $f::<31>($($a),*), 32 => $f::<32>($($a),*),
            _ => $f::<0>($($a),*),
        }
    };
}

/// Unpacks a group to its residuals, with the AVX-512 kernel where the CPU has it.
///
/// # Panics
///
/// If `w` is over 32.
fn unpack(src: Src<'_>, w: u32, width: Width, out: &mut [u32; N]) {
    assert!(w <= WIDTH_MAX, "width {w} over {WIDTH_MAX}");
    #[cfg(target_arch = "x86_64")]
    if has_avx512(src) {
        use x86::*;
        let w0 = match width {
            Width::Run => 0,
            Width::Const => w,
        };
        // SAFETY: has_avx512 checked the features each kernel enables for this layout.
        unsafe {
            match src {
                Src::V8(s) => by_width!(w0, unpack_v8(s, w, out)),
                Src::V16(s) => by_width!(w0, unpack_v16(s, w, out)),
                Src::H(s) => by_width!(w0, unpack_h(s, w, out)),
            }
        }
        return;
    }
    let _ = width;
    unpack_scalar(src, w, out);
}

/// Decodes a group to i64 ticks, base + (j * slope >> 16) + residual, with the AVX-512 kernel where the CPU has it.
///
/// # Panics
///
/// If `w` is over 32.
fn decode(src: Src<'_>, w: u32, width: Width, base: i64, slope: i64, out: &mut [i64; N]) {
    assert!(w <= WIDTH_MAX, "width {w} over {WIDTH_MAX}");
    #[cfg(target_arch = "x86_64")]
    if has_avx512(src) {
        use x86::*;
        let w0 = match width {
            Width::Run => 0,
            Width::Const => w,
        };
        let line = (base, slope);
        // SAFETY: has_avx512 checked the features each kernel enables for this layout.
        unsafe {
            match src {
                Src::V8(s) => by_width!(w0, decode_v8(s, w, line, out)),
                Src::V16(s) => by_width!(w0, decode_v16(s, w, line, out)),
                Src::H(s) => by_width!(w0, decode_h(s, w, line, out)),
            }
        }
        return;
    }
    let _ = width;
    let mut r = [0u32; N];
    unpack_scalar(src, w, &mut r);
    add_line(base, slope, &r, out);
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{BLOCKS, HGroup, LANES16, N, V16Group, VGroup};
    use crate::simd::{HBYTES, LANES, VWORDS, mask32};
    use std::arch::x86_64::*;

    // Every block reads whole registers at word k and k + 1 of its rows; the padding row keeps them in bounds.
    const _: () = assert!(VWORDS >= (N / LANES) * LANES + LANES, "8-lane group lacks its padding row");
    const _: () = assert!(super::V16WORDS >= N + LANES16, "16-lane group lacks its padding row");
    // Horizontal block b loads 64 bytes at byte 2 * b * w, at most 2 * 7 * 32 = 448.
    const _: () = assert!(HBYTES >= 2 * (BLOCKS - 1) * 32 + 64, "horizontal group too short for a 64-byte load");

    /// Word and bit offset of row `r` in an interleaved layout.
    #[inline(always)]
    fn pos(r: usize, w: u32) -> (usize, u32) {
        let bit = r as u32 * w;
        ((bit / 32) as usize, bit % 32)
    }

    /// The width to use: the const one, or the run-time one in instance 0.
    #[inline(always)]
    fn width<const W: u32>(w_rt: u32) -> u32 {
        if W == 0 { w_rt } else { W }
    }

    #[target_feature(enable = "avx512f")]
    #[inline]
    fn mask(w: u32) -> __m512i {
        _mm512_set1_epi32(mask32(w) as i32)
    }

    /// Residuals 16 b .. 16 b + 16 of an 8-lane group: rows 2 b and 2 b + 1 in one register.
    #[target_feature(enable = "avx512f")]
    #[inline]
    fn block_v8(src: &VGroup, b: usize, w: u32, m: __m512i) -> __m512i {
        debug_assert!(b < BLOCKS && w <= 32, "block {b} width {w} out of range");
        let (k0, s0) = pos(2 * b, w);
        let (k1, s1) = pos(2 * b + 1, w);
        let p = src.as_ptr();
        // SAFETY: k1 <= 15 * 32 / 32 = 15, so the last word read is (k1 + 2) * LANES - 1 = 135 < VWORDS (asserted
        // above); 256-bit loads have no alignment requirement.
        let (l0, l1, h0, h1) = unsafe {
            (
                _mm256_loadu_si256(p.add(k0 * LANES).cast()),
                _mm256_loadu_si256(p.add(k1 * LANES).cast()),
                _mm256_loadu_si256(p.add((k0 + 1) * LANES).cast()),
                _mm256_loadu_si256(p.add((k1 + 1) * LANES).cast()),
            )
        };
        let lo = _mm512_inserti64x4::<1>(_mm512_castsi256_si512(l0), l1);
        let hi = _mm512_inserti64x4::<1>(_mm512_castsi256_si512(h0), h1);
        let s = _mm512_inserti64x4::<1>(_mm512_set1_epi32(s0 as i32), _mm256_set1_epi32(s1 as i32));
        // a left shift by 32 (s = 0) gives 0, so no branch on straddling
        let t = _mm512_sub_epi32(_mm512_set1_epi32(32), s);
        _mm512_and_si512(_mm512_or_si512(_mm512_srlv_epi32(lo, s), _mm512_sllv_epi32(hi, t)), m)
    }

    /// Residuals 16 b .. 16 b + 16 of a 16-lane group: row b.
    #[target_feature(enable = "avx512f")]
    #[inline]
    fn block_v16(src: &V16Group, b: usize, w: u32, m: __m512i) -> __m512i {
        debug_assert!(b < BLOCKS && w <= 32, "block {b} width {w} out of range");
        let (k, s) = pos(b, w);
        let p = src.as_ptr();
        // SAFETY: k <= 7 * 32 / 32 = 7, so the last word read is (k + 2) * 16 - 1 = 143 < V16WORDS (asserted above);
        // loadu has no alignment requirement.
        let (lo, hi) = unsafe { (_mm512_loadu_si512(p.add(k * LANES16).cast()), _mm512_loadu_si512(p.add((k + 1) * LANES16).cast())) };
        let v = _mm512_srl_epi32(lo, _mm_cvtsi32_si128(s as i32));
        if s + w > 32 {
            _mm512_and_si512(_mm512_or_si512(v, _mm512_sll_epi32(hi, _mm_cvtsi32_si128((32 - s) as i32))), m)
        } else {
            _mm512_and_si512(v, m)
        }
    }

    /// Per-width constants of the horizontal kernel: for residual i of a block, which bytes hold it and by how
    /// many bits to shift.
    #[derive(Clone, Copy)]
    struct HCtx {
        w: usize,
        lo: __m512i,
        hi: __m512i,
        sh: __m512i,
        m: __m512i,
    }

    #[target_feature(enable = "avx512f")]
    #[inline]
    fn h_ctx(w: u32) -> HCtx {
        let iw = _mm512_mullo_epi32(_mm512_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15), _mm512_set1_epi32(w as i32));
        // first byte of residual i, copied into the 4 bytes of its lane, plus 0..3 (lo) and 4..7 (hi)
        let first = _mm512_mullo_epi32(_mm512_srli_epi32::<3>(iw), _mm512_set1_epi32(0x0101_0101));
        // bytes past 2 w hold no bits of the block, so an index wrapped to 0..63 only fills discarded bits
        let wrap = _mm512_set1_epi32(0x3f3f_3f3f);
        HCtx {
            w: w as usize,
            lo: _mm512_and_si512(_mm512_add_epi32(first, _mm512_set1_epi32(0x0302_0100)), wrap),
            hi: _mm512_and_si512(_mm512_add_epi32(first, _mm512_set1_epi32(0x0706_0504)), wrap),
            sh: _mm512_and_si512(iw, _mm512_set1_epi32(7)),
            m: mask(w),
        }
    }

    /// Residuals 16 b .. 16 b + 16 of a horizontal group: 2 w bytes from byte 2 b w, byte-aligned since 16 w bits
    /// are 2 w bytes.
    #[target_feature(enable = "avx512f,avx512bw,avx512vbmi,avx512vbmi2")]
    #[inline]
    fn block_h(src: &HGroup, b: usize, c: &HCtx) -> __m512i {
        debug_assert!(b < BLOCKS && c.w <= 32, "block {b} width {} out of range", c.w);
        // SAFETY: 2 b w + 64 <= 2 * 7 * 32 + 64 = 512 <= HBYTES (asserted above); loadu has no alignment requirement.
        let x = unsafe { _mm512_loadu_si512(src.as_ptr().add(2 * b * c.w).cast()) };
        let lo = _mm512_permutexvar_epi8(c.lo, x);
        let hi = _mm512_permutexvar_epi8(c.hi, x);
        _mm512_and_si512(_mm512_shrdv_epi32(lo, hi, c.sh), c.m)
    }

    #[target_feature(enable = "avx512f")]
    #[inline]
    fn store16(out: &mut [u32; N], b: usize, v: __m512i) {
        debug_assert!(b < BLOCKS, "block {b} out of range");
        // SAFETY: b < BLOCKS, so words 16 b .. 16 b + 16 lie inside out; storeu has no alignment requirement.
        unsafe { _mm512_storeu_si512(out.as_mut_ptr().add(16 * b).cast(), v) };
    }

    /// The group's line as a running sum: lane l of `p` holds (16 b + l) * slope, no 64-bit multiply.
    struct Line {
        base: __m512i,
        p: __m512i,
        step: __m512i,
    }

    impl Line {
        #[target_feature(enable = "avx512f")]
        #[inline]
        fn new((base, slope): (i64, i64)) -> Self {
            let s = |k: i64| slope.wrapping_mul(k);
            Self {
                base: _mm512_set1_epi64(base),
                p: _mm512_setr_epi64(0, s(1), s(2), s(3), s(4), s(5), s(6), s(7)),
                step: _mm512_set1_epi64(s(8)),
            }
        }

        /// Writes ticks 16 b .. 16 b + 16 from the residuals of block b; blocks come in order.
        #[target_feature(enable = "avx512f")]
        #[inline]
        fn emit16(&mut self, v: __m512i, out: &mut [i64; N], b: usize) {
            debug_assert!(b < BLOCKS, "block {b} out of range");
            let r0 = _mm512_cvtepu32_epi64(_mm512_castsi512_si256(v));
            let r1 = _mm512_cvtepu32_epi64(_mm512_extracti64x4_epi64::<1>(v));
            let t0 = _mm512_add_epi64(_mm512_add_epi64(self.base, _mm512_srai_epi64::<16>(self.p)), r0);
            self.p = _mm512_add_epi64(self.p, self.step);
            let t1 = _mm512_add_epi64(_mm512_add_epi64(self.base, _mm512_srai_epi64::<16>(self.p)), r1);
            self.p = _mm512_add_epi64(self.p, self.step);
            let o = out.as_mut_ptr();
            // SAFETY: b < BLOCKS, so i64s 16 b .. 16 b + 16 lie inside out; storeu has no alignment requirement.
            unsafe {
                _mm512_storeu_si512(o.add(16 * b).cast(), t0);
                _mm512_storeu_si512(o.add(16 * b + 8).cast(), t1);
            }
        }
    }

    #[target_feature(enable = "avx512f")]
    pub(super) fn unpack_v8<const W: u32>(src: &VGroup, w_rt: u32, out: &mut [u32; N]) {
        let w = width::<W>(w_rt);
        let m = mask(w);
        for b in 0..BLOCKS {
            store16(out, b, block_v8(src, b, w, m));
        }
    }

    #[target_feature(enable = "avx512f")]
    pub(super) fn unpack_v16<const W: u32>(src: &V16Group, w_rt: u32, out: &mut [u32; N]) {
        let w = width::<W>(w_rt);
        let m = mask(w);
        for b in 0..BLOCKS {
            store16(out, b, block_v16(src, b, w, m));
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vbmi,avx512vbmi2")]
    pub(super) fn unpack_h<const W: u32>(src: &HGroup, w_rt: u32, out: &mut [u32; N]) {
        let c = h_ctx(width::<W>(w_rt));
        for b in 0..BLOCKS {
            store16(out, b, block_h(src, b, &c));
        }
    }

    #[target_feature(enable = "avx512f")]
    pub(super) fn decode_v8<const W: u32>(src: &VGroup, w_rt: u32, line: (i64, i64), out: &mut [i64; N]) {
        let w = width::<W>(w_rt);
        let m = mask(w);
        let mut l = Line::new(line);
        for b in 0..BLOCKS {
            l.emit16(block_v8(src, b, w, m), out, b);
        }
    }

    #[target_feature(enable = "avx512f")]
    pub(super) fn decode_v16<const W: u32>(src: &V16Group, w_rt: u32, line: (i64, i64), out: &mut [i64; N]) {
        let w = width::<W>(w_rt);
        let m = mask(w);
        let mut l = Line::new(line);
        for b in 0..BLOCKS {
            l.emit16(block_v16(src, b, w, m), out, b);
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vbmi,avx512vbmi2")]
    pub(super) fn decode_h<const W: u32>(src: &HGroup, w_rt: u32, line: (i64, i64), out: &mut [i64; N]) {
        let c = h_ctx(width::<W>(w_rt));
        let mut l = Line::new(line);
        for b in 0..BLOCKS {
            l.emit16(block_h(src, b, &c), out, b);
        }
    }
}

/// Groups of one width stored back to back, as in a chunk, plus the padding a kernel's last read needs.
struct Packed {
    v8: Vec<u32>,
    v16: Vec<u32>,
    h: Vec<u8>,
    /// Words per 8-lane group: a lane holds 16 w bits, rounded up to whole words.
    v8_words: usize,
    /// Words per 16-lane group: a lane holds 8 w bits, rounded up to whole words.
    v16_words: usize,
    /// Bytes per horizontal group: 128 w bits, always whole bytes.
    h_bytes: usize,
}

impl Packed {
    fn new(vals: &[[u32; N]], w: u32) -> Self {
        let w = w as usize;
        let (v8_words, v16_words, h_bytes) = (LANES * w.div_ceil(2), LANES16 * w.div_ceil(4), 16 * w);
        let mut p = Self {
            v8: Vec::new(),
            v16: Vec::new(),
            h: Vec::new(),
            v8_words,
            v16_words,
            h_bytes,
        };
        for v in vals {
            p.v8.extend_from_slice(&pack_v(v, w as u32)[..v8_words]);
            p.v16.extend_from_slice(&pack_v16(v, w as u32)[..v16_words]);
            p.h.extend_from_slice(&pack_h(v, w as u32)[..h_bytes]);
        }
        p.v8.extend_from_slice(&[0; VWORDS]);
        p.v16.extend_from_slice(&[0; V16WORDS]);
        p.h.extend_from_slice(&[0; HBYTES]);
        p
    }

    // A kernel reads past the group's end into the next group or the padding; those bits are discarded.
    fn v8(&self, g: usize) -> &VGroup {
        self.v8[g * self.v8_words..][..VWORDS].try_into().expect("padded")
    }

    fn src(&self, k: usize, g: usize) -> Src<'_> {
        match k {
            0 => Src::V8(self.v8(g)),
            1 => Src::V16(self.v16[g * self.v16_words..][..V16WORDS].try_into().expect("padded")),
            _ => Src::H(self.h[g * self.h_bytes..][..HBYTES].try_into().expect("padded")),
        }
    }
}

/// Times every kernel at the bench widths, hot (one group in L1) and streaming over `ng` groups stored back to back.
pub(crate) fn run(ng: usize) {
    let mut r = Rng::new(7);
    let probe = [0u32; N];
    let (v8, h) = (pack_v(&probe, 1), pack_h(&probe, 1));
    let on = |b: bool| if b { "on" } else { "off, scalar fallback" };
    println!(
        "simd avx512 (hand-written, run-time detection): 8/16-lane kernels {}, horizontal (VBMI, VBMI2) kernels {}",
        on(has_avx512(Src::V8(&v8))),
        on(has_avx512(Src::H(&h)))
    );
    println!("  ns per value, hot/stream/+line; groups back to back; v8, v16: interleaved over 8 or 16 lanes, h: horizontal;");
    println!("  -rt: run-time width, -const: const width; auto: simd's v-const and add_line as compiled for this target");
    let (base, slope) = (1_000_000_000i64, 65_535_938i64);
    for w in crate::simd::WIDTHS {
        let vals: Vec<[u32; N]> = (0..ng).map(|_| std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w))).collect();
        let p = Packed::new(&vals, w);
        drop(vals);
        let ww = black_box(w);
        let mut o = [0u32; N];
        let mut o64 = [0i64; N];
        let sum = |o: &[u32; N]| o.iter().map(|&x| u64::from(x)).sum::<u64>();
        let sum64 = |o: &[i64; N]| o.iter().fold(0u64, |a, &x| a.wrapping_add(x as u64));
        let mut cols = Vec::new();
        {
            let mut un = |g: usize| {
                by_width!(ww, unpack_v(p.v8(g), &mut o));
                sum(&o)
            };
            let hot = time_groups(ng, |_| un(0));
            let st = time_groups(ng, &mut un);
            let line = time_groups(ng, |g| {
                by_width!(ww, unpack_v(p.v8(g), &mut o));
                add_line(black_box(base), black_box(slope), &o, &mut o64);
                sum64(&o64)
            });
            cols.push(format!("auto-v8 {hot:.3}/{st:.3}/{line:.3}"));
        }
        for (name, width) in [("rt", Width::Run), ("const", Width::Const)] {
            for k in 0..3 {
                let mut un = |g: usize| {
                    unpack(p.src(k, g), ww, width, &mut o);
                    sum(&o)
                };
                let hot = time_groups(ng, |_| un(0));
                let st = time_groups(ng, &mut un);
                let line = time_groups(ng, |g| {
                    decode(p.src(k, g), ww, width, black_box(base), black_box(slope), &mut o64);
                    sum64(&o64)
                });
                cols.push(format!("{}-{name} {hot:.3}/{st:.3}/{line:.3}", ["v8", "v16", "h"][k]));
            }
        }
        println!(
            "  w {w:>2} (B/group v8 {} v16 {} h {}): {}",
            4 * p.v8_words,
            4 * p.v16_words,
            p.h_bytes,
            cols.join("  ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_matches_scalar_every_width() {
        let probe = [0u32; N];
        let (v8, h) = (pack_v(&probe, 1), pack_h(&probe, 1));
        if !has_avx512(Src::V8(&v8)) || !has_avx512(Src::H(&h)) {
            eprintln!("note: this CPU lacks AVX-512F/BW/VBMI/VBMI2; only the scalar fallback is checked");
        }
        let mut r = Rng::new(3);
        for w in 0..=WIDTH_MAX {
            for _ in 0..4 {
                let vals: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
                let (v8, v16, h) = (pack_v(&vals, w), pack_v16(&vals, w), pack_h(&vals, w));
                for (base, slope) in [(1_000_000_000, 65_535_938), (-5, -70_000), (i64::MAX / 2, 1 << 40), (0, 0)] {
                    let mut want = [0i64; N];
                    add_line(base, slope, &vals, &mut want);
                    for width in [Width::Run, Width::Const] {
                        for (name, src) in [("v8", Src::V8(&v8)), ("v16", Src::V16(&v16)), ("h", Src::H(&h))] {
                            let mut o = [0u32; N];
                            unpack(src, w, width, &mut o);
                            assert_eq!(o, vals, "unpack {name} {width:?} w {w}");
                            let mut o64 = [0i64; N];
                            decode(src, w, width, base, slope, &mut o64);
                            assert_eq!(o64, want, "decode {name} {width:?} w {w} line {base} {slope}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn scalar_16_lane_round_trips_every_width() {
        let mut r = Rng::new(4);
        for w in 0..=WIDTH_MAX {
            let vals: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
            let mut o = [0u32; N];
            unpack_v16_scalar(&pack_v16(&vals, w), w, &mut o);
            assert_eq!(o, vals, "w {w}");
        }
    }
    #[test]
    fn kernels_ignore_the_next_group_back_to_back() {
        let mut r = Rng::new(5);
        for w in 0..=WIDTH_MAX {
            let first: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
            let p = Packed::new(&[first, [mask32(w); N]], w);
            for width in [Width::Run, Width::Const] {
                for k in 0..3 {
                    let mut o = [0u32; N];
                    unpack(p.src(k, 0), w, width, &mut o);
                    assert_eq!(o, first, "layout {k} {width:?} w {w}");
                }
            }
        }
    }
}
