//! Hand-written NEON kernels for the two layouts of `simd`: unpack of a group of 128 residuals and the full
//! decode to i64 ticks (base + running-sum slope + residual), each with run-time and const widths 1..=32.
//!
//! Both layouts yield 8 consecutive residuals per step as two u32x4. Interleaved: one row of the 8 lanes, the
//! word holding its first bit and the next word shifted and or-ed together. Horizontal: 8 residuals take exactly
//! `w` bytes, so every step starts byte aligned and one table per width (tbl indices and shifts) serves all 16
//! steps: a tbl gathers the 4 bytes from a residual's first byte into its lane, a variable shift drops the bits
//! before it, and for residuals that span 5 bytes (`w` >= 26) a second tbl brings in the 5th byte.
#![expect(unsafe_code, reason = "core::arch loads, stores and calls into target_feature functions")]
#![warn(clippy::undocumented_unsafe_blocks)]

use crate::data::Rng;
use crate::simd::{self, HGroup, LANES, N, ROWS, VGroup, mask32, time_groups};
use std::arch::aarch64::{
    int32x4_t, int64x2_t, int64x2x4_t, uint8x16_t, uint8x16x2_t, uint32x4_t, uint32x4x2_t, vaddq_s64, vaddw_high_u32, vaddw_u32, vandq_u32,
    vdupq_n_s32, vdupq_n_s64, vdupq_n_u32, vget_low_u32, vld1q_s32, vld1q_s64, vld1q_u8, vld1q_u8_x2, vld1q_u32_x4, vorrq_u32, vqtbl2q_u8,
    vreinterpretq_s64_u64, vreinterpretq_u32_u8, vreinterpretq_u64_s64, vshlq_u32, vsraq_n_s64, vst1q_s64_x4, vst1q_u32_x2,
};
use std::hint::black_box;

/// Residuals per step: two u32x4.
const STEP: usize = 8;
const STEPS: usize = N / STEP;
/// Bytes a horizontal step may read: 8 residuals at width 32.
const WINDOW: usize = 32;
/// tbl index that yields 0.
const NONE: u8 = 0xff;

/// tbl indices and shifts that turn the `WINDOW` bytes of one horizontal step into two u32x4.
#[derive(Clone, Copy)]
struct HTable {
    /// Bytes b..b+4 of each residual, lanes 0..4 and 4..8.
    lo: [[u8; 16]; 2],
    /// Bytes b+1..b+5 of each residual.
    hi: [[u8; 16]; 2],
    /// Right shift of `lo` by the residual's bit in its first byte, as a negative left shift.
    lo_sh: [[i32; 4]; 2],
    /// Left shift of `hi`: 8 less that bit.
    hi_sh: [[i32; 4]; 2],
    /// Some residual spans 5 bytes, so `hi` is needed.
    hi_needed: bool,
}

const fn window_index(b: usize) -> u8 {
    if b < WINDOW { b as u8 } else { NONE }
}

const fn h_table(w: u32) -> HTable {
    let mut t = HTable {
        lo: [[NONE; 16]; 2],
        hi: [[NONE; 16]; 2],
        lo_sh: [[0; 4]; 2],
        hi_sh: [[0; 4]; 2],
        hi_needed: false,
    };
    // counted in u32, so the shifts are exact as i32: `s` is below 8
    let mut i: u32 = 0;
    while (i as usize) < STEP {
        let (b, s) = ((i * w / 8) as usize, i * w % 8);
        let (reg, lane) = ((i / 4) as usize, (i % 4) as usize);
        let mut k = 0;
        while k < 4 {
            t.lo[reg][lane * 4 + k] = window_index(b + k);
            t.hi[reg][lane * 4 + k] = window_index(b + 1 + k);
            k += 1;
        }
        t.lo_sh[reg][lane] = -s.cast_signed();
        t.hi_sh[reg][lane] = 8 - s.cast_signed();
        if s + w > 32 {
            t.hi_needed = true;
        }
        i += 1;
    }
    t
}

/// `H_TABLES[w]` for widths 0..=32 (0 unpacks to zeros).
static H_TABLES: [HTable; 33] = {
    let mut t = [h_table(0); 33];
    let mut w: u32 = 1;
    while w <= 32 {
        t[w as usize] = h_table(w);
        w += 1;
    }
    t
};

#[target_feature(enable = "neon")]
#[inline]
fn load_u8x16(b: &[u8; 16]) -> uint8x16_t {
    // SAFETY: `b` is 16 readable bytes; vld1q_u8 reads 16 and has no alignment requirement.
    unsafe { vld1q_u8(b.as_ptr()) }
}

#[target_feature(enable = "neon")]
#[inline]
fn load_i32x4(v: &[i32; 4]) -> int32x4_t {
    // SAFETY: `v` is 4 readable i32; vld1q_s32 reads 4 and needs only i32 alignment.
    unsafe { vld1q_s32(v.as_ptr()) }
}

/// Calls `f(step, lanes 0..4, lanes 4..8)` for the 16 steps of a horizontal group.
#[target_feature(enable = "neon")]
#[inline]
fn h_steps(src: &HGroup, w: u32, f: impl FnMut(usize, uint32x4_t, uint32x4_t)) {
    debug_assert!((1..=32).contains(&w), "width {w} outside 1..=32");
    let t = &H_TABLES[w as usize];
    if t.hi_needed {
        h_steps_with::<true>(src, w, t, f);
    } else {
        h_steps_with::<false>(src, w, t, f);
    }
}

#[target_feature(enable = "neon")]
#[inline]
fn h_steps_with<const HI: bool>(src: &HGroup, w: u32, t: &HTable, mut f: impl FnMut(usize, uint32x4_t, uint32x4_t)) {
    let m = vdupq_n_u32(mask32(w));
    let (lo0, lo1) = (load_u8x16(&t.lo[0]), load_u8x16(&t.lo[1]));
    let (hi0, hi1) = (load_u8x16(&t.hi[0]), load_u8x16(&t.hi[1]));
    let (ls0, ls1) = (load_i32x4(&t.lo_sh[0]), load_i32x4(&t.lo_sh[1]));
    let (hs0, hs1) = (load_i32x4(&t.hi_sh[0]), load_i32x4(&t.hi_sh[1]));
    let lane = |win: uint8x16x2_t, lo, ls, hi, hs| {
        let mut v = vshlq_u32(vreinterpretq_u32_u8(vqtbl2q_u8(win, lo)), ls);
        if HI {
            v = vorrq_u32(v, vshlq_u32(vreinterpretq_u32_u8(vqtbl2q_u8(win, hi)), hs));
        }
        vandq_u32(v, m)
    };
    for s in 0..STEPS {
        let b = s * w as usize;
        let win = &src[b..b + WINDOW];
        // SAFETY: `win` is WINDOW = 32 readable bytes; vld1q_u8_x2 reads 32 with no alignment requirement.
        let win = unsafe { vld1q_u8_x2(win.as_ptr()) };
        f(s, lane(win, lo0, ls0, hi0, hs0), lane(win, lo1, ls1, hi1, hs1));
    }
}

/// Calls `f(step, lanes 0..4, lanes 4..8)` for the 16 rows of an interleaved group.
#[target_feature(enable = "neon")]
#[inline]
fn v_steps(src: &VGroup, w: u32, mut f: impl FnMut(usize, uint32x4_t, uint32x4_t)) {
    debug_assert!((1..=32).contains(&w), "width {w} outside 1..=32");
    let m = vdupq_n_u32(mask32(w));
    for r in 0..ROWS {
        let bit = r as u32 * w;
        let (k, sh) = ((bit / 32) as usize, (bit % 32).cast_signed());
        let words = &src[k * LANES..(k + 2) * LANES];
        // SAFETY: `words` is 16 readable u32 (word k and k + 1 of all 8 lanes); vld1q_u32_x4 reads 16.
        let x = unsafe { vld1q_u32_x4(words.as_ptr()) };
        // a shift by 32 (sh = 0) yields 0, and when the residual ends in word k the mask drops word k + 1's bits
        let (rs, ls) = (vdupq_n_s32(-sh), vdupq_n_s32(32 - sh));
        let a = vandq_u32(vorrq_u32(vshlq_u32(x.0, rs), vshlq_u32(x.2, ls)), m);
        let b = vandq_u32(vorrq_u32(vshlq_u32(x.1, rs), vshlq_u32(x.3, ls)), m);
        f(r, a, b);
    }
}

#[target_feature(enable = "neon")]
#[inline]
fn store8(out: &mut [u32; N], s: usize, a: uint32x4_t, b: uint32x4_t) {
    let o = &mut out[s * STEP..(s + 1) * STEP];
    // SAFETY: `o` is 8 writable u32; vst1q_u32_x2 writes 8.
    unsafe { vst1q_u32_x2(o.as_mut_ptr(), uint32x4x2_t(a, b)) }
}

/// The group's line as a running sum: lane pairs hold the slope sums of 8 consecutive values.
struct Line {
    base: int64x2_t,
    p: [int64x2_t; 4],
    inc: int64x2_t,
}

impl Line {
    #[target_feature(enable = "neon")]
    #[inline]
    fn new(base: i64, slope: i64) -> Self {
        let pair = |j: i64| {
            let v = [j * slope, (j + 1) * slope];
            // SAFETY: `v` is 2 readable i64; vld1q_s64 reads 2.
            unsafe { vld1q_s64(v.as_ptr()) }
        };
        Self {
            base: vdupq_n_s64(base),
            p: [pair(0), pair(2), pair(4), pair(6)],
            inc: vdupq_n_s64(8 * slope),
        }
    }

    /// Writes base + (p >> 16) + r for the 8 residuals of step `s`.
    #[target_feature(enable = "neon")]
    #[inline]
    fn put(&mut self, out: &mut [i64; N], s: usize, a: uint32x4_t, b: uint32x4_t) {
        let at = |p| vreinterpretq_u64_s64(vsraq_n_s64::<16>(self.base, p));
        let o = int64x2x4_t(
            vreinterpretq_s64_u64(vaddw_u32(at(self.p[0]), vget_low_u32(a))),
            vreinterpretq_s64_u64(vaddw_high_u32(at(self.p[1]), a)),
            vreinterpretq_s64_u64(vaddw_u32(at(self.p[2]), vget_low_u32(b))),
            vreinterpretq_s64_u64(vaddw_high_u32(at(self.p[3]), b)),
        );
        for p in &mut self.p {
            *p = vaddq_s64(*p, self.inc);
        }
        let dst = &mut out[s * STEP..(s + 1) * STEP];
        // SAFETY: `dst` is 8 writable i64; vst1q_s64_x4 writes 8.
        unsafe { vst1q_s64_x4(dst.as_mut_ptr(), o) }
    }
}

#[inline(always)]
fn unpack_h_rt(src: &HGroup, w: u32, out: &mut [u32; N]) {
    // SAFETY: neon is a baseline feature of every aarch64 target, so the CPU running this has it.
    unsafe { h_steps(src, w, |s, a, b| store8(out, s, a, b)) }
}

#[inline(always)]
fn unpack_h<const W: u32>(src: &HGroup, out: &mut [u32; N]) {
    unpack_h_rt(src, W, out);
}

#[inline(always)]
fn unpack_v_rt(src: &VGroup, w: u32, out: &mut [u32; N]) {
    // SAFETY: neon is a baseline feature of every aarch64 target, so the CPU running this has it.
    unsafe { v_steps(src, w, |s, a, b| store8(out, s, a, b)) }
}

#[inline(always)]
fn unpack_v<const W: u32>(src: &VGroup, out: &mut [u32; N]) {
    unpack_v_rt(src, W, out);
}

#[inline(always)]
fn decode_h_rt(src: &HGroup, w: u32, base: i64, slope: i64, out: &mut [i64; N]) {
    // SAFETY: neon is a baseline feature of every aarch64 target, so the CPU running this has it.
    unsafe {
        let mut line = Line::new(base, slope);
        h_steps(src, w, |s, a, b| line.put(out, s, a, b));
    }
}

#[inline(always)]
fn decode_h<const W: u32>(src: &HGroup, base: i64, slope: i64, out: &mut [i64; N]) {
    decode_h_rt(src, W, base, slope, out);
}

#[inline(always)]
fn decode_v_rt(src: &VGroup, w: u32, base: i64, slope: i64, out: &mut [i64; N]) {
    // SAFETY: neon is a baseline feature of every aarch64 target, so the CPU running this has it.
    unsafe {
        let mut line = Line::new(base, slope);
        v_steps(src, w, |s, a, b| line.put(out, s, a, b));
    }
}

#[inline(always)]
fn decode_v<const W: u32>(src: &VGroup, base: i64, slope: i64, out: &mut [i64; N]) {
    decode_v_rt(src, W, base, slope, out);
}

/// Calls the const-width kernel `$f::<w>` for a run-time `w` in 1..=32.
macro_rules! dispatch_all {
    ($f:ident, $w:expr, $($a:expr),+) => {
        match $w {
            1 => $f::<1>($($a),+), 2 => $f::<2>($($a),+), 3 => $f::<3>($($a),+), 4 => $f::<4>($($a),+),
            5 => $f::<5>($($a),+), 6 => $f::<6>($($a),+), 7 => $f::<7>($($a),+), 8 => $f::<8>($($a),+),
            9 => $f::<9>($($a),+), 10 => $f::<10>($($a),+), 11 => $f::<11>($($a),+), 12 => $f::<12>($($a),+),
            13 => $f::<13>($($a),+), 14 => $f::<14>($($a),+), 15 => $f::<15>($($a),+), 16 => $f::<16>($($a),+),
            17 => $f::<17>($($a),+), 18 => $f::<18>($($a),+), 19 => $f::<19>($($a),+), 20 => $f::<20>($($a),+),
            21 => $f::<21>($($a),+), 22 => $f::<22>($($a),+), 23 => $f::<23>($($a),+), 24 => $f::<24>($($a),+),
            25 => $f::<25>($($a),+), 26 => $f::<26>($($a),+), 27 => $f::<27>($($a),+), 28 => $f::<28>($($a),+),
            29 => $f::<29>($($a),+), 30 => $f::<30>($($a),+), 31 => $f::<31>($($a),+), 32 => $f::<32>($($a),+),
            _ => unreachable!("width outside 1..=32"),
        }
    };
}

/// Times the NEON kernels next to the autovectorised ones of `simd`, on the same groups and widths.
pub(crate) fn run(ng: usize) {
    println!("simd neon: hand-written NEON kernels; ns per value, hot | stream as above");
    println!("  h / v: horizontal / interleaved, -rt run-time width, -c const width; i64: decode to final ticks");
    println!("  (i64 auto: the scalar kernels of the table above with add_line, autovectorised)");
    let (base, slope) = (1_000_000_000, 65_535_938);
    for w in simd::WIDTHS {
        let mut r = Rng::new(w as u64);
        let vals: Vec<[u32; N]> = (0..ng).map(|_| std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w))).collect();
        let hs: Vec<HGroup> = vals.iter().map(|v| simd::pack_h(v, w)).collect();
        let vs: Vec<VGroup> = vals.iter().map(|v| simd::pack_v(v, w)).collect();
        for g in 0..64 {
            let mut o = [0u32; N];
            unpack_h_rt(&hs[g], w, &mut o);
            assert_eq!(o, vals[g], "neon h-rt w {w}");
            unpack_v_rt(&vs[g], w, &mut o);
            assert_eq!(o, vals[g], "neon v-rt w {w}");
        }
        let ww = black_box(w);
        let (bb, sl) = (black_box(base), black_box(slope));
        let sum = |o: &[u32; N]| o.iter().map(|&x| x as u64).sum::<u64>();
        let sum64 = |o: &[i64; N]| o.iter().fold(0u64, |a, &x| a.wrapping_add(x as u64));
        let mut o = [0u32; N];
        let mut o64 = [0i64; N];
        let hot_h_rt = time_groups(ng, |_| {
            unpack_h_rt(&hs[0], ww, &mut o);
            sum(&o)
        });
        let hot_h = time_groups(ng, |_| {
            dispatch_all!(unpack_h, ww, &hs[0], &mut o);
            sum(&o)
        });
        let hot_v_rt = time_groups(ng, |_| {
            unpack_v_rt(&vs[0], ww, &mut o);
            sum(&o)
        });
        let hot_v = time_groups(ng, |_| {
            dispatch_all!(unpack_v, ww, &vs[0], &mut o);
            sum(&o)
        });
        let st_h_rt = time_groups(ng, |g| {
            unpack_h_rt(&hs[g], ww, &mut o);
            sum(&o)
        });
        let st_v_rt = time_groups(ng, |g| {
            unpack_v_rt(&vs[g], ww, &mut o);
            sum(&o)
        });
        let auto_h64 = time_groups(ng, |_| {
            simd::unpack_h_rt(&hs[0], ww, &mut o);
            simd::add_line(bb, sl, &o, &mut o64);
            sum64(&o64)
        });
        let auto_v64 = time_groups(ng, |_| {
            dispatch_all!(auto_v, ww, &vs[0], &mut o);
            simd::add_line(bb, sl, &o, &mut o64);
            sum64(&o64)
        });
        let hot_h64_rt = time_groups(ng, |_| {
            decode_h_rt(&hs[0], ww, bb, sl, &mut o64);
            sum64(&o64)
        });
        let hot_h64 = time_groups(ng, |_| {
            dispatch_all!(decode_h, ww, &hs[0], bb, sl, &mut o64);
            sum64(&o64)
        });
        let hot_v64_rt = time_groups(ng, |_| {
            decode_v_rt(&vs[0], ww, bb, sl, &mut o64);
            sum64(&o64)
        });
        let hot_v64 = time_groups(ng, |_| {
            dispatch_all!(decode_v, ww, &vs[0], bb, sl, &mut o64);
            sum64(&o64)
        });
        let st_h64_rt = time_groups(ng, |g| {
            decode_h_rt(&hs[g], ww, bb, sl, &mut o64);
            sum64(&o64)
        });
        let st_v64_rt = time_groups(ng, |g| {
            decode_v_rt(&vs[g], ww, bb, sl, &mut o64);
            sum64(&o64)
        });
        println!(
            "  w {w:>2}: hot h-rt {hot_h_rt:.3} h-c {hot_h:.3} v-rt {hot_v_rt:.3} v-c {hot_v:.3} | stream h-rt {st_h_rt:.3} v-rt {st_v_rt:.3} | i64 hot auto h-rt {auto_h64:.3} v-c {auto_v64:.3}, neon h-rt {hot_h64_rt:.3} h-c {hot_h64:.3} v-rt {hot_v64_rt:.3} v-c {hot_v64:.3} | i64 stream h-rt {st_h64_rt:.3} v-rt {st_v64_rt:.3}"
        );
    }
}

/// The autovectorised const-width interleaved kernel of `simd`, callable through `dispatch_all!`.
#[inline(always)]
fn auto_v<const W: u32>(src: &VGroup, out: &mut [u32; N]) {
    simd::unpack_v::<W>(src, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random residuals, then all ones (every straddle set), then a single high bit per residual.
    fn cases(w: u32) -> Vec<[u32; N]> {
        let mut r = Rng::new(w as u64 + 100);
        let m = mask32(w);
        vec![
            std::array::from_fn(|_| (r.next_u64() as u32) & m),
            [m; N],
            std::array::from_fn(|j| if j % 3 == 0 { 1 << (w - 1) } else { 0 }),
        ]
    }

    #[test]
    fn every_kernel_equals_the_scalar_decode_for_every_width() {
        for w in 1..=32u32 {
            for vals in cases(w) {
                let (h, v) = (simd::pack_h(&vals, w), simd::pack_v(&vals, w));
                let mut want = [0u32; N];
                simd::unpack_h_rt(&h, w, &mut want);
                assert_eq!(want, vals, "scalar w {w}");
                let mut o = [0u32; N];
                unpack_h_rt(&h, w, &mut o);
                assert_eq!(o, want, "h-rt w {w}");
                dispatch_all!(unpack_h, w, &h, &mut o);
                assert_eq!(o, want, "h-const w {w}");
                unpack_v_rt(&v, w, &mut o);
                assert_eq!(o, want, "v-rt w {w}");
                dispatch_all!(unpack_v, w, &v, &mut o);
                assert_eq!(o, want, "v-const w {w}");
                decodes_as_the_scalar_line(&h, &v, w, &want);
            }
        }
    }

    /// The decode kernels of width `w` on `h` and `v`, which hold `want`, equal the scalar line on it for a few bases
    /// and slopes.
    fn decodes_as_the_scalar_line(h: &HGroup, v: &VGroup, w: u32, want: &[u32; N]) {
        for (base, slope) in [(1_000_000_000, 65_535_938), (-5_000_000_000, -1_234_567), (0, 0), (7, 1 << 40)] {
            let mut want64 = [0i64; N];
            simd::add_line(base, slope, want, &mut want64);
            let mut o64 = [0i64; N];
            decode_h_rt(h, w, base, slope, &mut o64);
            assert_eq!(o64, want64, "i64 h-rt w {w} slope {slope}");
            dispatch_all!(decode_h, w, h, base, slope, &mut o64);
            assert_eq!(o64, want64, "i64 h-const w {w} slope {slope}");
            decode_v_rt(v, w, base, slope, &mut o64);
            assert_eq!(o64, want64, "i64 v-rt w {w} slope {slope}");
            dispatch_all!(decode_v, w, v, base, slope, &mut o64);
            assert_eq!(o64, want64, "i64 v-const w {w} slope {slope}");
        }
    }
}
