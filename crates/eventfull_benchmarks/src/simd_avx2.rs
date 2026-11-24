//! Hand-written AVX2 kernels for the horizontal group layout of `simd` (residual j at bit j * w): pshufb byte
//! gathers plus vpsrlvd/vpsllvd variable shifts, 8 residuals per 256-bit register. Each unpacks to u32 residuals
//! and decodes to i64 ticks with the running-sum line, for widths 0..=32, with a run-time width or a const width.
//! The CPU is checked at run time; without AVX2 the scalar code runs.
#![cfg_attr(
    target_arch = "x86_64",
    expect(unsafe_code, reason = "core::arch loads, stores and calls into target_feature functions")
)]
#![warn(clippy::undocumented_unsafe_blocks)]

use crate::data::Rng;
use crate::simd::{HGroup, N, Width, add_line, by_width, mask32, time_groups, unpack_h_rt, unpack_v};
use crate::simd_avx512::Packed;
use std::hint::black_box;

/// Blocks of 8 consecutive residuals in a group: what one 256-bit register holds.
#[cfg(target_arch = "x86_64")]
const BLOCKS: usize = N / 8;
/// Widest residual the kernels handle; wider groups take the horizontal u64 fallback of the format.
const WIDTH_MAX: u32 = 32;
/// Widest residual whose 4 gathered bytes always hold it: bit offset in its first byte (at most 7) plus w is at
/// most 32. Wider ones gather a fifth byte with a second shuffle.
#[cfg(any(target_arch = "x86_64", test))]
const WIDTH_ONE_SHUFFLE_MAX: u32 = 25;

/// Per-width shuffle and shift tables, one row per width 0..=32.
///
/// A block of 8 residuals is 8 w bits, so it starts on byte b w. Its low 128-bit half holds residuals 0..4 from
/// byte b w, its high half residuals 4..8 from byte b w + 4 w / 8, each within 16 bytes (4 w bits plus a nibble
/// offset at odd widths is at most 128 bits). Byte t of lane i takes byte `first + t` (`lo`) and `first + 1 + t`
/// (`hi`) of its half; an index past the half is 0x80, which pshufb turns into 0.
#[cfg(target_arch = "x86_64")]
struct Tables {
    lo: [[u8; 32]; 33],
    hi: [[u8; 32]; 33],
    /// Bit offset of each lane's residual in its first byte.
    sh: [[u32; 8]; 33],
    /// 8 minus `sh`: where the `hi` bytes go.
    sh_hi: [[u32; 8]; 33],
}

#[cfg(target_arch = "x86_64")]
const fn tables() -> Tables {
    let mut t = Tables {
        lo: [[0; 32]; 33],
        hi: [[0; 32]; 33],
        sh: [[0; 8]; 33],
        sh_hi: [[0; 8]; 33],
    };
    let mut w = 0;
    while w <= 32 {
        let mut i = 0;
        while i < 8 {
            let rel = (i % 4) * w + if i >= 4 { (4 * w) % 8 } else { 0 };
            let first = rel / 8;
            t.sh[w][i] = (rel % 8) as u32;
            t.sh_hi[w][i] = 8 - (rel % 8) as u32;
            let mut b = 0;
            while b < 4 {
                let byte = 4 * (i % 4) + b + 16 * (i / 4);
                t.lo[w][byte] = if first + b < 16 { (first + b) as u8 } else { 0x80 };
                t.hi[w][byte] = if first + 1 + b < 16 { (first + 1 + b) as u8 } else { 0x80 };
                b += 1;
            }
            i += 1;
        }
        w += 1;
    }
    t
}

#[cfg(target_arch = "x86_64")]
static TABLES: Tables = tables();

/// Whether the AVX2 kernels can run on this CPU.
fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Unpacks a horizontal group to its residuals, with the AVX2 kernel where the CPU has it.
///
/// # Panics
///
/// If `w` is over 32.
fn unpack(src: &HGroup, w: u32, width: Width, out: &mut [u32; N]) {
    assert!(w <= WIDTH_MAX, "width {w} over {WIDTH_MAX}");
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        use x86::{unpack_h_const, unpack_h_rt};
        // SAFETY: has_avx2 checked the feature the kernels enable.
        unsafe {
            match width {
                Width::Run if w <= WIDTH_ONE_SHUFFLE_MAX => unpack_h_rt::<false>(src, w, out),
                Width::Run => unpack_h_rt::<true>(src, w, out),
                Width::Const => by_width!(w, unpack_h_const(src, out)),
            }
        }
        return;
    }
    let _ = width;
    unpack_h_rt(src, w, out);
}

/// Decodes a horizontal group to i64 ticks, base + (j * slope >> 16) + residual, with the AVX2 kernel where the CPU
/// has it.
///
/// # Panics
///
/// If `w` is over 32.
fn decode(src: &HGroup, w: u32, width: Width, base: i64, slope: i64, out: &mut [i64; N]) {
    assert!(w <= WIDTH_MAX, "width {w} over {WIDTH_MAX}");
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        use x86::{decode_h_const, decode_h_rt};
        let line = (base, slope);
        // SAFETY: has_avx2 checked the feature the kernels enable.
        unsafe {
            match width {
                Width::Run if w <= WIDTH_ONE_SHUFFLE_MAX => decode_h_rt::<false>(src, w, line, out),
                Width::Run => decode_h_rt::<true>(src, w, line, out),
                Width::Const => by_width!(w, decode_h_const(src, line, out)),
            }
        }
        return;
    }
    let _ = width;
    let mut r = [0u32; N];
    unpack_h_rt(src, w, &mut r);
    add_line(base, slope, &r, out);
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{BLOCKS, HGroup, N, TABLES, WIDTH_ONE_SHUFFLE_MAX};
    use crate::simd::{HBYTES, mask32};
    use std::arch::x86_64::{
        __m256i, _mm256_add_epi64, _mm256_and_si256, _mm256_castsi256_si128, _mm256_cvtepu32_epi64, _mm256_extracti128_si256,
        _mm256_loadu_si256, _mm256_loadu2_m128i, _mm256_or_si256, _mm256_set1_epi32, _mm256_set1_epi64x, _mm256_setr_epi64x,
        _mm256_shuffle_epi8, _mm256_sllv_epi32, _mm256_srli_epi64, _mm256_srlv_epi32, _mm256_storeu_si256,
    };

    // Block b loads 16 bytes at byte b w + w / 2, at most 15 * 32 + 16 = 496.
    const _: () = assert!(HBYTES >= (BLOCKS - 1) * 32 + 16 + 16, "horizontal group too short for the last block's load");

    /// Per-width registers of the kernel: shuffle indices, shifts and the residual mask.
    #[derive(Clone, Copy)]
    struct Ctx {
        w: usize,
        lo: __m256i,
        hi: __m256i,
        sh: __m256i,
        sh_hi: __m256i,
        m: __m256i,
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn ctx(w: u32) -> Ctx {
        debug_assert!(w <= 32, "width {w} out of range");
        let w = w as usize;
        // SAFETY: each row is 32 bytes, one full 256-bit load; loadu has no alignment requirement.
        unsafe {
            Ctx {
                w,
                lo: _mm256_loadu_si256(TABLES.lo[w].as_ptr().cast()),
                hi: _mm256_loadu_si256(TABLES.hi[w].as_ptr().cast()),
                sh: _mm256_loadu_si256(TABLES.sh[w].as_ptr().cast()),
                sh_hi: _mm256_loadu_si256(TABLES.sh_hi[w].as_ptr().cast()),
                m: _mm256_set1_epi32((mask32(w as u32)).cast_signed()),
            }
        }
    }

    /// Residuals 8 b .. 8 b + 8: two 16-byte halves from byte b w and b w + 4 w / 8, gathered and shifted per lane.
    /// `WIDE` adds the fifth byte a residual over 25 bits can need.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn block<const WIDE: bool>(src: &HGroup, b: usize, c: &Ctx) -> __m256i {
        debug_assert!(b < BLOCKS, "block {b} out of range");
        debug_assert!(c.w <= 32, "block {b} width {} out of range", c.w);
        debug_assert!(WIDE || c.w <= WIDTH_ONE_SHUFFLE_MAX as usize, "width {} needs the wide kernel", c.w);
        let p = src.as_ptr();
        // SAFETY: b w + w / 2 + 16 <= 15 * 32 + 16 + 16 = 512 <= HBYTES (asserted above); loadu has no alignment
        // requirement.
        let x = unsafe { _mm256_loadu2_m128i(p.add(b * c.w + c.w / 2).cast(), p.add(b * c.w).cast()) };
        let lo = _mm256_srlv_epi32(_mm256_shuffle_epi8(x, c.lo), c.sh);
        if WIDE {
            let hi = _mm256_sllv_epi32(_mm256_shuffle_epi8(x, c.hi), c.sh_hi);
            _mm256_and_si256(_mm256_or_si256(lo, hi), c.m)
        } else {
            _mm256_and_si256(lo, c.m)
        }
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn store8(out: &mut [u32; N], b: usize, v: __m256i) {
        debug_assert!(b < BLOCKS, "block {b} out of range");
        // SAFETY: b < BLOCKS, so words 8 b .. 8 b + 8 lie inside out; storeu has no alignment requirement.
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().add(8 * b).cast(), v) };
    }

    /// The group's line as a running sum, without the 64-bit arithmetic shift AVX2 lacks: `p` holds
    /// (8 b + l) * slope + 2^63, whose logical shift by 16 is (p >> 16) + 2^47, and `base` has 2^47 taken off.
    struct Line {
        base: __m256i,
        p0: __m256i,
        p1: __m256i,
        step: __m256i,
    }

    impl Line {
        #[target_feature(enable = "avx2")]
        #[inline]
        fn new((base, slope): (i64, i64)) -> Self {
            let s = |k: i64| slope.wrapping_mul(k).wrapping_add(i64::MIN);
            Self {
                base: _mm256_set1_epi64x(base.wrapping_sub(1 << 47)),
                p0: _mm256_setr_epi64x(s(0), s(1), s(2), s(3)),
                p1: _mm256_setr_epi64x(s(4), s(5), s(6), s(7)),
                step: _mm256_set1_epi64x(slope.wrapping_mul(8)),
            }
        }

        /// Writes ticks 8 b .. 8 b + 8 from the residuals of block b; blocks come in order.
        #[target_feature(enable = "avx2")]
        #[inline]
        fn emit8(&mut self, v: __m256i, out: &mut [i64; N], b: usize) {
            debug_assert!(b < BLOCKS, "block {b} out of range");
            let r0 = _mm256_cvtepu32_epi64(_mm256_castsi256_si128(v));
            let r1 = _mm256_cvtepu32_epi64(_mm256_extracti128_si256::<1>(v));
            let t0 = _mm256_add_epi64(_mm256_add_epi64(self.base, _mm256_srli_epi64::<16>(self.p0)), r0);
            let t1 = _mm256_add_epi64(_mm256_add_epi64(self.base, _mm256_srli_epi64::<16>(self.p1)), r1);
            self.p0 = _mm256_add_epi64(self.p0, self.step);
            self.p1 = _mm256_add_epi64(self.p1, self.step);
            let o = out.as_mut_ptr();
            // SAFETY: b < BLOCKS, so i64s 8 b .. 8 b + 8 lie inside out; storeu has no alignment requirement.
            unsafe {
                _mm256_storeu_si256(o.add(8 * b).cast(), t0);
                _mm256_storeu_si256(o.add(8 * b + 4).cast(), t1);
            }
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn unpack_h_rt<const WIDE: bool>(src: &HGroup, w: u32, out: &mut [u32; N]) {
        let c = ctx(w);
        for b in 0..BLOCKS {
            store8(out, b, block::<WIDE>(src, b, &c));
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn decode_h_rt<const WIDE: bool>(src: &HGroup, w: u32, line: (i64, i64), out: &mut [i64; N]) {
        let c = ctx(w);
        let mut l = Line::new(line);
        for b in 0..BLOCKS {
            l.emit8(block::<WIDE>(src, b, &c), out, b);
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn unpack_h_const<const W: u32>(src: &HGroup, out: &mut [u32; N]) {
        if W <= WIDTH_ONE_SHUFFLE_MAX {
            unpack_h_rt::<false>(src, W, out);
        } else {
            unpack_h_rt::<true>(src, W, out);
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn decode_h_const<const W: u32>(src: &HGroup, line: (i64, i64), out: &mut [i64; N]) {
        if W <= WIDTH_ONE_SHUFFLE_MAX {
            decode_h_rt::<false>(src, W, line, out);
        } else {
            decode_h_rt::<true>(src, W, line, out);
        }
    }
}

/// Times the AVX2 horizontal kernels at the bench widths against the autovectorised 8-lane interleaved code, hot
/// (one group in L1) and streaming over `ng` groups stored back to back.
pub(crate) fn run(ng: usize) {
    let mut r = Rng::new(8);
    println!(
        "simd avx2 (hand-written, run-time detection): horizontal kernels {}",
        if has_avx2() { "on" } else { "off, scalar fallback" }
    );
    println!("  ns per value, hot/stream/+line; groups back to back; auto-v8: simd's v-const and add_line as compiled");
    println!("  for this target; h-rt, h-const: horizontal, pshufb + vpsrlvd, run-time or const width");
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
            let mut un = |g: usize| {
                unpack(p.h(g), ww, width, &mut o);
                sum(&o)
            };
            let hot = time_groups(ng, |_| un(0));
            let st = time_groups(ng, &mut un);
            let line = time_groups(ng, |g| {
                decode(p.h(g), ww, width, black_box(base), black_box(slope), &mut o64);
                sum64(&o64)
            });
            cols.push(format!("h-{name} {hot:.3}/{st:.3}/{line:.3}"));
        }
        println!("  w {w:>2}: {}", cols.join("  "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::pack_h;

    #[test]
    fn kernels_match_scalar_every_width() {
        if !has_avx2() {
            eprintln!("note: this CPU lacks AVX2; only the scalar fallback is checked");
        }
        let mut r = Rng::new(3);
        for w in 0..=WIDTH_MAX {
            for _ in 0..4 {
                let vals: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
                let h = pack_h(&vals, w);
                for (base, slope) in [(1_000_000_000, 65_535_938), (-5, -70_000), (i64::MAX / 2, 1 << 40), (0, 0)] {
                    let mut want = [0i64; N];
                    add_line(base, slope, &vals, &mut want);
                    for width in [Width::Run, Width::Const] {
                        let mut o = [0u32; N];
                        unpack(&h, w, width, &mut o);
                        assert_eq!(o, vals, "unpack {width:?} w {w}");
                        let mut o64 = [0i64; N];
                        decode(&h, w, width, base, slope, &mut o64);
                        assert_eq!(o64, want, "decode {width:?} w {w} line {base} {slope}");
                    }
                }
            }
        }
    }

    #[test]
    fn kernels_ignore_the_next_group_back_to_back() {
        let mut r = Rng::new(5);
        for w in 0..=WIDTH_MAX {
            let first: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
            let p = Packed::new(&[first, [mask32(w); N]], w);
            for width in [Width::Run, Width::Const] {
                let mut o = [0u32; N];
                unpack(p.h(0), w, width, &mut o);
                assert_eq!(o, first, "{width:?} w {w}");
            }
        }
    }

    #[test]
    fn every_needed_byte_is_inside_its_half() {
        // the highest bit of lane i's residual must sit in byte first + 3 (or + 4 with the second shuffle) <= 15
        for w in 0..=WIDTH_MAX as usize {
            for i in 0..8 {
                let rel = (i % 4) * w + if i >= 4 { (4 * w) % 8 } else { 0 };
                let last = (rel + w).saturating_sub(1) / 8;
                assert!(last < 16, "w {w} lane {i}: byte {last}");
                let gathered = if w as u32 <= WIDTH_ONE_SHUFFLE_MAX {
                    rel / 8 + 3
                } else {
                    rel / 8 + 4
                };
                assert!(w == 0 || last <= gathered, "w {w} lane {i}: byte {last} past {gathered}");
            }
        }
    }
}
