//! Bit layouts of a group of 128 residuals: horizontal (residual j at bit j * w) against interleaved over 8
//! u32 lanes (SIMD-BP128 style), each unpacked with a run-time width and with a const width the compiler can
//! vectorise.

use crate::data::Rng;
use std::hint::black_box;
use std::time::Instant;

pub(crate) const N: usize = 128;
pub(crate) const LANES: usize = 8;
pub(crate) const ROWS: usize = N / LANES;
/// Words of an interleaved group at width 32, plus one row so a straddling read stays in bounds.
pub(crate) const VWORDS: usize = (ROWS + 1) * LANES;
/// Bytes of a horizontal group at width 32, plus padding for the 8-byte load.
pub(crate) const HBYTES: usize = N * 4 + 16;

pub(crate) type HGroup = [u8; HBYTES];
pub(crate) type VGroup = [u32; VWORDS];

pub(crate) fn mask32(w: u32) -> u32 {
    if w >= 32 { u32::MAX } else { (1u32 << w) - 1 }
}

pub(crate) fn pack_h(vals: &[u32; N], w: u32) -> HGroup {
    let mut out = [0u8; HBYTES];
    let mut acc: u128 = 0;
    let mut n = 0u32;
    let mut pos = 0;
    for &v in vals {
        acc |= (v as u128) << n;
        n += w;
        while n >= 8 {
            out[pos] = acc as u8;
            pos += 1;
            acc >>= 8;
            n -= 8;
        }
    }
    if n > 0 {
        out[pos] = acc as u8;
    }
    out
}

pub(crate) fn pack_v(vals: &[u32; N], w: u32) -> VGroup {
    let mut out = [0u32; VWORDS];
    for l in 0..LANES {
        let mut acc: u64 = 0;
        let mut n = 0u32;
        let mut k = 0;
        for r in 0..ROWS {
            acc |= (vals[r * LANES + l] as u64) << n;
            n += w;
            if n >= 32 {
                out[k * LANES + l] = acc as u32;
                k += 1;
                acc >>= 32;
                n -= 32;
            }
        }
        if n > 0 {
            out[k * LANES + l] = acc as u32;
        }
    }
    out
}

#[inline(always)]
pub(crate) fn unpack_h_rt(src: &HGroup, w: u32, out: &mut [u32; N]) {
    let m = mask32(w) as u64;
    for (j, o) in out.iter_mut().enumerate() {
        let bit = j * w as usize;
        let b = bit / 8;
        let word = u64::from_le_bytes(src[b..b + 8].try_into().expect("8 bytes"));
        *o = ((word >> (bit % 8)) & m) as u32;
    }
}

#[inline(always)]
fn unpack_h<const W: u32>(src: &HGroup, out: &mut [u32; N]) {
    let m = mask32(W) as u64;
    for (j, o) in out.iter_mut().enumerate() {
        let bit = j * W as usize;
        let b = bit / 8;
        let word = u64::from_le_bytes(src[b..b + 8].try_into().expect("8 bytes"));
        *o = ((word >> (bit % 8)) & m) as u32;
    }
}

#[inline(always)]
pub(crate) fn unpack_v_rt(src: &VGroup, w: u32, out: &mut [u32; N]) {
    let m = mask32(w);
    for r in 0..ROWS {
        let bit = r as u32 * w;
        let k = (bit / 32) as usize;
        let sh = bit % 32;
        for l in 0..LANES {
            let lo = src[k * LANES + l] >> sh;
            let v = if sh + w > 32 {
                lo | (src[(k + 1) * LANES + l] << (32 - sh))
            } else {
                lo
            };
            out[r * LANES + l] = v & m;
        }
    }
}

#[inline(always)]
pub(crate) fn unpack_v<const W: u32>(src: &VGroup, out: &mut [u32; N]) {
    let m = mask32(W);
    for r in 0..ROWS {
        let bit = r as u32 * W;
        let k = (bit / 32) as usize;
        let sh = bit % 32;
        for l in 0..LANES {
            let lo = src[k * LANES + l] >> sh;
            let v = if sh + W > 32 {
                lo | (src[(k + 1) * LANES + l] << (32 - sh))
            } else {
                lo
            };
            out[r * LANES + l] = v & m;
        }
    }
}

/// Residuals plus the group's line, as the time codec decodes: base + (j * slope >> 16) + r.
#[inline(always)]
pub(crate) fn add_line(base: i64, slope: i64, r: &[u32; N], out: &mut [i64; N]) {
    // a running sum of the slope: adds only, no 64-bit multiply (AVX2 has none)
    let mut p = 0i64;
    for (o, &x) in out.iter_mut().zip(r) {
        *o = base + (p >> 16) + x as i64;
        p += slope;
    }
}

/// Whether the kernel takes the width at run time or as a const parameter (33 monomorphised versions).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Width {
    Run,
    Const,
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
pub(crate) use by_width;

macro_rules! dispatch {
    ($f:ident, $w:expr, $src:expr, $out:expr) => {
        match $w {
            1 => $f::<1>($src, $out),
            4 => $f::<4>($src, $out),
            8 => $f::<8>($src, $out),
            10 => $f::<10>($src, $out),
            13 => $f::<13>($src, $out),
            16 => $f::<16>($src, $out),
            20 => $f::<20>($src, $out),
            27 => $f::<27>($src, $out),
            32 => $f::<32>($src, $out),
            _ => unreachable!("width not in the bench set"),
        }
    };
}

pub(crate) const WIDTHS: [u32; 9] = [1, 4, 8, 10, 13, 16, 20, 27, 32];

/// ns per value, best of three, over `groups` groups decoded in turn.
pub(crate) fn time_groups(groups: usize, mut f: impl FnMut(usize) -> u64) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..3 {
        let t = Instant::now();
        let mut acc = 0u64;
        for _ in 0..4 {
            for g in 0..groups {
                acc = acc.wrapping_add(f(g));
            }
        }
        black_box(acc);
        best = best.min(t.elapsed().as_nanos() as f64 / (4 * groups * N) as f64);
    }
    best
}

pub(crate) fn run() {
    let features = [
        ("sse2", cfg!(target_feature = "sse2")),
        ("avx2", cfg!(target_feature = "avx2")),
        ("avx512f", cfg!(target_feature = "avx512f")),
    ];
    println!("simd: target features {features:?}");
    println!("  ns per value; 'hot': one group of 128 in L1, 'stream': 100 000 groups (12.8 M values)");
    println!("  h-rt: horizontal, run-time width (as measured in the note); h-const: horizontal, const width;");
    println!("  v-rt / v-const: interleaved over 8 u32 lanes; +line: to final i64 ticks (const width)");
    let ng = 100_000;
    for w in WIDTHS {
        let mut r = Rng::new(w as u64);
        let vals: Vec<[u32; N]> = (0..ng).map(|_| std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w))).collect();
        let hs: Vec<HGroup> = vals.iter().map(|v| pack_h(v, w)).collect();
        let vs: Vec<VGroup> = vals.iter().map(|v| pack_v(v, w)).collect();
        // check every layout against the values
        for g in 0..64 {
            let mut o = [0u32; N];
            unpack_h_rt(&hs[g], w, &mut o);
            assert_eq!(o, vals[g], "h-rt w {w}");
            dispatch!(unpack_h, w, &hs[g], &mut o);
            assert_eq!(o, vals[g], "h-const w {w}");
            unpack_v_rt(&vs[g], w, &mut o);
            assert_eq!(o, vals[g], "v-rt w {w}");
            dispatch!(unpack_v, w, &vs[g], &mut o);
            assert_eq!(o, vals[g], "v-const w {w}");
        }
        let ww = black_box(w);
        let sum = |o: &[u32; N]| o.iter().map(|&x| x as u64).sum::<u64>();
        let sum64 = |o: &[i64; N]| o.iter().fold(0u64, |a, &x| a.wrapping_add(x as u64));
        let mut o = [0u32; N];
        let mut o64 = [0i64; N];
        let line = |d: &mut dyn FnMut(&mut [u32; N]), o: &mut [u32; N], o64: &mut [i64; N]| {
            d(o);
            add_line(black_box(1_000_000_000), black_box(65_535_938), o, o64);
        };
        let hot_h_rt = time_groups(ng, |_| {
            unpack_h_rt(&hs[0], ww, &mut o);
            sum(&o)
        });
        let hot_h = time_groups(ng, |_| {
            dispatch!(unpack_h, ww, &hs[0], &mut o);
            sum(&o)
        });
        let hot_v_rt = time_groups(ng, |_| {
            unpack_v_rt(&vs[0], ww, &mut o);
            sum(&o)
        });
        let hot_v = time_groups(ng, |_| {
            dispatch!(unpack_v, ww, &vs[0], &mut o);
            sum(&o)
        });
        let st_h_rt = time_groups(ng, |g| {
            unpack_h_rt(&hs[g], ww, &mut o);
            sum(&o)
        });
        let st_h = time_groups(ng, |g| {
            dispatch!(unpack_h, ww, &hs[g], &mut o);
            sum(&o)
        });
        let st_v = time_groups(ng, |g| {
            dispatch!(unpack_v, ww, &vs[g], &mut o);
            sum(&o)
        });
        let st_h_line = time_groups(ng, |g| {
            line(&mut |o| dispatch!(unpack_h, ww, &hs[g], o), &mut o, &mut o64);
            sum64(&o64)
        });
        let st_v_line = time_groups(ng, |g| {
            line(&mut |o| dispatch!(unpack_v, ww, &vs[g], o), &mut o, &mut o64);
            sum64(&o64)
        });
        println!(
            "  w {w:>2}: hot h-rt {hot_h_rt:.3} h-const {hot_h:.3} v-rt {hot_v_rt:.3} v-const {hot_v:.3} | stream h-rt {st_h_rt:.3} h-const {st_h:.3} v-const {st_v:.3} | +line h {st_h_line:.3} v {st_v_line:.3}"
        );
    }
    // one value by index, both layouts, hot
    let w = 13u32;
    let mut r = Rng::new(99);
    let vals: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
    let (h, v) = (pack_h(&vals, w), pack_v(&vals, w));
    let idx: Vec<usize> = (0..1 << 16).map(|_| (r.next_u64() % N as u64) as usize).collect();
    let get_h = |j: usize| {
        let bit = j * w as usize;
        let word = u64::from_le_bytes(h[bit / 8..bit / 8 + 8].try_into().expect("8 bytes"));
        ((word >> (bit % 8)) & mask32(w) as u64) as u32
    };
    let get_v = |j: usize| {
        let (row, lane) = (j / LANES, j % LANES);
        let bit = row as u32 * w;
        let (k, sh) = ((bit / 32) as usize, bit % 32);
        let lo = v[k * LANES + lane] >> sh;
        (if sh + w > 32 {
            lo | (v[(k + 1) * LANES + lane] << (32 - sh))
        } else {
            lo
        }) & mask32(w)
    };
    for &j in &idx[..256] {
        assert_eq!(get_h(j), vals[j]);
        assert_eq!(get_v(j), vals[j]);
    }
    let gh = time_groups(idx.len() / N, |g| idx[g * N..(g + 1) * N].iter().map(|&j| get_h(j) as u64).sum());
    let gv = time_groups(idx.len() / N, |g| idx[g * N..(g + 1) * N].iter().map(|&j| get_v(j) as u64).sum());
    println!("  get one value (w 13, hot): horizontal {gh:.2} ns, interleaved {gv:.2} ns");
    crate::simd_avx512::run(ng);
    crate::simd_avx2::run(ng);
    #[cfg(target_arch = "aarch64")]
    crate::simd_neon::run(ng);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_layout_round_trips_every_width() {
        let mut r = Rng::new(1);
        for w in WIDTHS {
            let vals: [u32; N] = std::array::from_fn(|_| (r.next_u64() as u32) & mask32(w));
            let (h, v) = (pack_h(&vals, w), pack_v(&vals, w));
            let mut o = [0u32; N];
            unpack_h_rt(&h, w, &mut o);
            assert_eq!(o, vals, "h-rt w {w}");
            dispatch!(unpack_h, w, &h, &mut o);
            assert_eq!(o, vals, "h-const w {w}");
            unpack_v_rt(&v, w, &mut o);
            assert_eq!(o, vals, "v-rt w {w}");
            dispatch!(unpack_v, w, &v, &mut o);
            assert_eq!(o, vals, "v-const w {w}");
        }
    }
}
