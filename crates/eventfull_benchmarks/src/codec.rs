//! Candidate representations of one sealed chunk of non-decreasing ticks.

use crate::bits::{PAD, bits_needed, get_uvar, pack, put_uvar, read_bits, unzigzag, zigzag};

pub(crate) trait Codec: Sized + Send + Sync + 'static {
    const NAME: &'static str;
    /// `v` is non-decreasing and not empty.
    fn encode(v: &[i64]) -> Self;
    fn len(&self) -> usize;
    /// Bytes of the chunk as it would be stored, skip index and chunk header included.
    fn bytes(&self) -> usize;
    fn get(&self, i: usize) -> i64;
    /// First index with `v[i] >= t`, `len()` when none.
    fn lower_bound(&self, t: i64) -> usize;
    /// Calls `f` for items `a..b` in order.
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64));
    /// Calls `f` for items `a..b` in reverse order.
    fn for_each_rev(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let mut buf = [0i64; 128];
        let mut end = b;
        while end > a {
            let start = end.saturating_sub(128).max(a);
            let mut k = 0;
            self.for_each(start, end, &mut |v| {
                buf[k] = v;
                k += 1;
            });
            for &v in buf[..k].iter().rev() {
                f(v);
            }
            end = start;
        }
    }
}

// ---------------------------------------------------------------- raw i64

pub(crate) struct Raw(Vec<i64>);

impl Codec for Raw {
    const NAME: &'static str = "raw-i64";
    fn encode(v: &[i64]) -> Self {
        Self(v.to_vec())
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn bytes(&self) -> usize {
        self.0.len() * 8
    }
    #[inline]
    fn get(&self, i: usize) -> i64 {
        self.0[i]
    }
    #[inline]
    fn lower_bound(&self, t: i64) -> usize {
        self.0.partition_point(|&x| x < t)
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        for &x in &self.0[a..b] {
            f(x);
        }
    }
    fn for_each_rev(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        for &x in self.0[a..b].iter().rev() {
            f(x);
        }
    }
}

// ---------------------------------------------------------------- base + fixed-width offsets

pub(crate) enum Offs {
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
}

pub(crate) struct Fixed {
    base: i64,
    max: u64,
    offs: Offs,
}

impl Codec for Fixed {
    const NAME: &'static str = "base+fixed-width";
    fn encode(v: &[i64]) -> Self {
        let base = v[0];
        let max = (v[v.len() - 1] - base) as u64;
        let it = v.iter().map(|&x| (x - base) as u64);
        let offs = if u16::try_from(max).is_ok() {
            Offs::U16(it.map(|x| x as u16).collect())
        } else if u32::try_from(max).is_ok() {
            Offs::U32(it.map(|x| x as u32).collect())
        } else {
            Offs::U64(it.collect())
        };
        Self { base, max, offs }
    }
    fn len(&self) -> usize {
        match &self.offs {
            Offs::U16(o) => o.len(),
            Offs::U32(o) => o.len(),
            Offs::U64(o) => o.len(),
        }
    }
    fn bytes(&self) -> usize {
        9 + match &self.offs {
            Offs::U16(o) => o.len() * 2,
            Offs::U32(o) => o.len() * 4,
            Offs::U64(o) => o.len() * 8,
        }
    }
    #[inline]
    fn get(&self, i: usize) -> i64 {
        self.base
            + match &self.offs {
                Offs::U16(o) => o[i] as i64,
                Offs::U32(o) => o[i] as i64,
                Offs::U64(o) => (o[i]).cast_signed(),
            }
    }
    #[inline]
    fn lower_bound(&self, t: i64) -> usize {
        if t <= self.base {
            return 0;
        }
        let off = (t - self.base) as u64;
        if off > self.max {
            return self.len();
        }
        match &self.offs {
            Offs::U16(o) => o.partition_point(|&x| (x as u64) < off),
            Offs::U32(o) => o.partition_point(|&x| (x as u64) < off),
            Offs::U64(o) => o.partition_point(|&x| x < off),
        }
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let base = self.base;
        match &self.offs {
            Offs::U16(o) => o[a..b].iter().for_each(|&x| f(base + x as i64)),
            Offs::U32(o) => o[a..b].iter().for_each(|&x| f(base + x as i64)),
            Offs::U64(o) => o[a..b].iter().for_each(|&x| f(base + x.cast_signed())),
        }
    }
}

// ---------------------------------------------------------------- linear frame of reference, bit-packed blocks

/// Per block of `B` items: the first tick, a slope (Q16 ticks per item) and residuals against
/// `first + i * slope`, offset by their minimum and bit-packed at one width per block. Slope 0 is plain
/// frame-of-reference. A chunk that is exactly `first + i * period` stores no blocks at all.
/// Block header as held in memory: interleaved, so a read touches one line besides the search key.
struct Hdr {
    base: i64,
    slope: i64,
    off: u32,
    width: u8,
}

pub(crate) struct Lin<const B: usize, const MODE: u8> {
    n: usize,
    implicit: Option<(i64, i64)>,
    first: Vec<i64>,
    hdr: Vec<Hdr>,
    data: Vec<u8>,
}

/// MODE 0: plain frame of reference; 1: a slope per block; 2: one slope per chunk, used or not per block.
pub(crate) type For128 = Lin<128, 0>;
pub(crate) type Lin128 = Lin<128, 1>;
pub(crate) type Lin256 = Lin<256, 1>;
pub(crate) type Lin64 = Lin<64, 1>;
pub(crate) type LinC128 = Lin<128, 2>;
pub(crate) type LinC256 = Lin<256, 2>;

const SLOPE_MAX: i64 = 1 << 39;
/// Narrow the in-block search by the slope before bisecting.
const INTERP: bool = true;

impl<const B: usize, const MODE: u8> Lin<B, MODE> {
    const SLOPE: bool = MODE > 0;
    #[inline(always)]
    fn pred(slope: i64, j: usize) -> i64 {
        ((j as u64).cast_signed() * slope) >> 16
    }

    /// Block meta as stored. MODE 0: first i64, width u8, offset u32 (the minimum residual is 0).
    /// MODE 1: first i64, slope i64, residual minimum i64, width u8, offset u32.
    /// MODE 2: first i64, residual minimum i32, width and slope flag u8, offset u32; the slope once per chunk.
    pub(crate) const META: usize = match MODE {
        0 => 8 + 1 + 4,
        1 => 8 + 8 + 8 + 1 + 4,
        _ => 8 + 4 + 1 + 4,
    };

    fn encode_any(v: &[i64]) -> Self {
        let mut s = Self {
            n: v.len(),
            implicit: None,
            first: vec![],
            hdr: vec![],
            data: vec![],
        };
        if Self::SLOPE && v.len() >= 2 {
            let p = v[1] - v[0];
            if v.windows(2).all(|w| w[1] - w[0] == p) {
                s.implicit = Some((v[0], p));
                return s;
            }
        }
        let fit = |blk: &[i64]| -> i64 {
            if blk.len() < 2 {
                return 0;
            }
            let sl = (((blk[blk.len() - 1] - blk[0]) as i128) << 16) / (blk.len() as i128 - 1);
            if sl > 0 && sl < (SLOPE_MAX as i128) << 16 { sl as i64 } else { 0 }
        };
        // the median delta: a gap or a burst inside the chunk does not tilt it
        let chunk_slope = if MODE == 2 && v.len() >= 2 {
            let mut d: Vec<i64> = v.windows(2).map(|w| w[1] - w[0]).collect();
            let mid = d.len() / 2;
            let m = *d.select_nth_unstable(mid).1;
            if m > 0 && m < SLOPE_MAX { m << 16 } else { 0 }
        } else {
            0
        };
        for blk in v.chunks(B) {
            let f = blk[0];
            let mut best = (u32::MAX, 0i64, 0i64);
            let mut cands = [0i64; 2];
            let mut nc = 1;
            let sl = if MODE == 1 {
                fit(blk)
            } else if MODE == 2 {
                chunk_slope
            } else {
                0
            };
            if sl != 0 {
                cands[1] = sl;
                nc = 2;
            }
            for &sl in &cands[..nc] {
                let mut lo = i64::MAX;
                let mut hi = i64::MIN;
                for (j, &x) in blk.iter().enumerate() {
                    let r = x - f - Self::pred(sl, j);
                    lo = lo.min(r);
                    hi = hi.max(r);
                }
                let w = bits_needed((hi - lo) as u64);
                if w < best.0 && (MODE != 2 || lo >= i32::MIN as i64) {
                    best = (w, sl, lo);
                }
            }
            let (w, sl, lo) = best;
            s.first.push(f);
            s.hdr.push(Hdr {
                base: f + lo,
                slope: sl,
                off: s.data.len() as u32,
                width: w as u8,
            });
            pack(&mut s.data, blk.iter().enumerate().map(|(j, &x)| (x - f - Self::pred(sl, j) - lo) as u64), w);
        }
        s.data.extend_from_slice(&[0; PAD]);
        s
    }

    /// Bit width of every group; empty for an implicit chunk.
    pub(crate) fn widths(&self) -> impl Iterator<Item = u8> + '_ {
        self.hdr.iter().map(|h| h.width)
    }

    #[inline(always)]
    fn get_in(&self, b: usize, j: usize) -> i64 {
        let h = &self.hdr[b];
        let w = h.width as u32;
        let r = read_bits(&self.data, h.off as usize * 8 + j * w as usize, w);
        h.base + Self::pred(h.slope, j) + r.cast_signed()
    }

    fn decode_block(&self, b: usize, j0: usize, j1: usize, f: &mut impl FnMut(i64)) {
        let h = &self.hdr[b];
        let w = h.width as u32;
        let base = h.base;
        let sl = h.slope;
        let bit0 = h.off as usize * 8;
        if w == 0 {
            for j in j0..j1 {
                f(base + Self::pred(sl, j));
            }
        } else {
            for j in j0..j1 {
                f(base + Self::pred(sl, j) + (read_bits(&self.data, bit0 + j * w as usize, w)).cast_signed());
            }
        }
    }
}

impl<const B: usize, const MODE: u8> Codec for Lin<B, MODE> {
    const NAME: &'static str = match (B, MODE) {
        (128, 0) => "for-bp128",
        (128, 1) => "linfor-bp128",
        (256, 1) => "linfor-bp256",
        (64, 1) => "linfor-bp64",
        (128, 2) => "linfor-c128",
        (256, 2) => "linfor-c256",
        _ => "lin?",
    };
    fn encode(v: &[i64]) -> Self {
        Self::encode_any(v)
    }
    fn len(&self) -> usize {
        self.n
    }
    fn bytes(&self) -> usize {
        // chunk header: mode u8, count u32; implicit: first i64 and period i64
        5 + if self.implicit.is_some() {
            16
        } else {
            self.first.len() * Self::META + self.data.len() - PAD + if MODE == 2 { 8 } else { 0 }
        }
    }
    #[inline]
    fn get(&self, i: usize) -> i64 {
        if let Some((f, p)) = self.implicit {
            return f + (i as u64).cast_signed() * p;
        }
        self.get_in(i / B, i % B)
    }
    #[inline]
    fn lower_bound(&self, t: i64) -> usize {
        if let Some((f, p)) = self.implicit {
            if t <= f {
                return 0;
            }
            if p == 0 {
                return self.n;
            }
            return (((t - f) + p - 1) / p).min((self.n as u64).cast_signed()) as usize;
        }
        let nb = self.first.partition_point(|&x| x < t);
        if nb == 0 {
            return 0;
        }
        let b = nb - 1;
        let blen = if b == self.first.len() - 1 { self.n - b * B } else { B };
        let (mut lo, mut hi) = (1usize, blen);
        let h = &self.hdr[b];
        let sl = h.slope;
        if INTERP && sl > 0 {
            // v_j lies in [c + pred(j), c + pred(j) + 2^w - 1] with c = first + rmin: narrow [lo, hi] to the
            // indices whose band contains t
            let c = h.base;
            let span = (1i64 << h.width) - 1;
            let below = ((t - c - span) as i128) << 16;
            let atleast = ((t - c) as i128) << 16;
            if below > 0 {
                lo = lo.max(((below / sl as i128) as usize).min(blen));
            }
            if atleast >= 0 {
                hi = hi.min((atleast / sl as i128) as usize + 2);
            }
            lo = lo.min(hi);
        }
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            if self.get_in(b, mid) < t { lo = mid + 1 } else { hi = mid }
        }
        b * B + lo
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        if let Some((s, p)) = self.implicit {
            for i in a..b {
                f(s + (i as u64).cast_signed() * p);
            }
            return;
        }
        let mut i = a;
        while i < b {
            let blk = i / B;
            let j0 = i % B;
            let j1 = (b - blk * B).min(B);
            self.decode_block(blk, j0, j1, f);
            i = blk * B + j1;
        }
    }
}

// ---------------------------------------------------------------- delta (order 1 or 2), bit-packed blocks

/// Per block: first tick, first delta (order 2), minimum of the packed differences, width, offset.
pub(crate) struct DeltaBp<const ORDER: usize> {
    n: usize,
    first: Vec<i64>,
    d0: Vec<i64>,
    dmin: Vec<i64>,
    width: Vec<u8>,
    off: Vec<u32>,
    data: Vec<u8>,
}

pub(crate) type Delta128 = DeltaBp<1>;
pub(crate) type Dod128 = DeltaBp<2>;

impl<const ORDER: usize> DeltaBp<ORDER> {
    const META: usize = 8 + if ORDER == 2 { 8 } else { 0 } + 8 + 1 + 4;

    #[inline(always)]
    fn decode_block(&self, b: usize, upto: usize, f: &mut impl FnMut(usize, i64) -> bool) {
        let w = self.width[b] as u32;
        let bit0 = self.off[b] as usize * 8;
        let mut x = self.first[b];
        let mut d = self.d0[b];
        let m = self.dmin[b];
        if !f(0, x) {
            return;
        }
        for j in 1..upto {
            let r = (read_bits(&self.data, bit0 + (j - 1) * w as usize, w)).cast_signed() + m;
            if ORDER == 1 {
                x += r;
            } else {
                d += r;
                x += d;
            }
            if !f(j, x) {
                return;
            }
        }
    }
    fn blen(&self, b: usize) -> usize {
        if b == self.first.len() - 1 { self.n - b * 128 } else { 128 }
    }
}

impl<const ORDER: usize> Codec for DeltaBp<ORDER> {
    const NAME: &'static str = if ORDER == 1 { "delta-bp128" } else { "dod-bp128" };
    fn encode(v: &[i64]) -> Self {
        let mut s = Self {
            n: v.len(),
            first: vec![],
            d0: vec![],
            dmin: vec![],
            width: vec![],
            off: vec![],
            data: vec![],
        };
        for blk in v.chunks(128) {
            let deltas: Vec<i64> = blk.windows(2).map(|w| w[1] - w[0]).collect();
            let (d0, diffs): (i64, Vec<i64>) = if ORDER == 1 {
                (0, deltas)
            } else {
                // packed values are delta[j] - delta[j-1]; delta[-1] is d0 = 0 so the first is delta[0] itself
                let mut prev = 0;
                let dd = deltas
                    .iter()
                    .map(|&d| {
                        let r = d - prev;
                        prev = d;
                        r
                    })
                    .collect();
                (0, dd)
            };
            let lo = diffs.iter().copied().min().unwrap_or(0);
            let hi = diffs.iter().copied().max().unwrap_or(0);
            let w = bits_needed((hi - lo) as u64);
            s.first.push(blk[0]);
            s.d0.push(d0);
            s.dmin.push(lo);
            s.width.push(w as u8);
            s.off.push(s.data.len() as u32);
            pack(&mut s.data, diffs.iter().map(|&d| (d - lo) as u64), w);
        }
        s.data.extend_from_slice(&[0; PAD]);
        s
    }
    fn len(&self) -> usize {
        self.n
    }
    fn bytes(&self) -> usize {
        5 + self.first.len() * Self::META + self.data.len() - PAD
    }
    fn get(&self, i: usize) -> i64 {
        let b = i / 128;
        let j = i % 128;
        let mut out = 0;
        self.decode_block(b, j + 1, &mut |k, x| {
            out = x;
            k < j
        });
        out
    }
    fn lower_bound(&self, t: i64) -> usize {
        let nb = self.first.partition_point(|&x| x < t);
        if nb == 0 {
            return 0;
        }
        let b = nb - 1;
        let blen = self.blen(b);
        let mut res = blen;
        self.decode_block(b, blen, &mut |k, x| {
            if x >= t {
                res = k;
                false
            } else {
                true
            }
        });
        b * 128 + res
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let mut i = a;
        while i < b {
            let blk = i / 128;
            let j0 = i % 128;
            let j1 = (b - blk * 128).min(self.blen(blk));
            self.decode_block(blk, j1, &mut |k, x| {
                if k >= j0 {
                    f(x);
                }
                true
            });
            i = blk * 128 + j1;
        }
    }
}

// ---------------------------------------------------------------- zigzag varints (order 1 or 2) with a skip index

/// Varint stream of deltas (ww_tape v1 style) or delta of deltas (the plan's chunk column), with a skip entry
/// every 128 items: the tick, the previous delta (order 2) and the byte offset.
pub(crate) struct Varint<const ORDER: usize> {
    n: usize,
    data: Vec<u8>,
    skip_x: Vec<i64>,
    skip_d: Vec<i64>,
    skip_off: Vec<u32>,
}

pub(crate) type DeltaVar = Varint<1>;
pub(crate) type DodVar = Varint<2>;

impl<const ORDER: usize> Varint<ORDER> {
    /// Size of the skip index as stored.
    pub(crate) fn skip_bytes(&self) -> usize {
        self.skip_x.len() * (8 + 4 + if ORDER == 2 { 8 } else { 0 })
    }
    #[inline(always)]
    fn walk(&self, b: usize, f: &mut impl FnMut(usize, i64) -> bool) {
        let mut pos = self.skip_off[b] as usize;
        let mut x = self.skip_x[b];
        let mut d = self.skip_d[b];
        let end = ((b + 1) * 128).min(self.n);
        let mut i = b * 128;
        if !f(i, x) {
            return;
        }
        i += 1;
        while i < end {
            let r = unzigzag(get_uvar(&self.data, &mut pos));
            if ORDER == 1 {
                x += r;
            } else {
                d += r;
                x += d;
            }
            if !f(i, x) {
                return;
            }
            i += 1;
        }
    }
}

impl<const ORDER: usize> Codec for Varint<ORDER> {
    const NAME: &'static str = if ORDER == 1 { "delta-varint+skip" } else { "dod-varint+skip" };
    fn encode(v: &[i64]) -> Self {
        let mut s = Self {
            n: v.len(),
            data: vec![],
            skip_x: vec![],
            skip_d: vec![],
            skip_off: vec![],
        };
        let mut prev_d = 0i64;
        for (i, &x) in v.iter().enumerate() {
            if i % 128 == 0 {
                s.skip_x.push(x);
                s.skip_d.push(prev_d);
                s.skip_off.push(s.data.len() as u32);
                if i > 0 {
                    prev_d = x - v[i - 1];
                    *s.skip_d.last_mut().expect("pushed") = prev_d;
                }
                continue;
            }
            let d = x - v[i - 1];
            let r = if ORDER == 1 { d } else { d - prev_d };
            prev_d = d;
            put_uvar(&mut s.data, zigzag(r));
        }
        s.data.extend_from_slice(&[0; PAD]);
        s
    }
    fn len(&self) -> usize {
        self.n
    }
    fn bytes(&self) -> usize {
        5 + self.data.len() - PAD + self.skip_bytes()
    }
    fn get(&self, i: usize) -> i64 {
        let mut out = 0;
        self.walk(i / 128, &mut |k, x| {
            out = x;
            k < i
        });
        out
    }
    fn lower_bound(&self, t: i64) -> usize {
        let nb = self.skip_x.partition_point(|&x| x < t);
        if nb == 0 {
            return 0;
        }
        let b = nb - 1;
        let mut res = ((b + 1) * 128).min(self.n);
        self.walk(b, &mut |k, x| {
            if x >= t {
                res = k;
                false
            } else {
                true
            }
        });
        res
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let mut blk = a / 128;
        while blk * 128 < b {
            self.walk(blk, &mut |k, x| {
                if k >= b {
                    return false;
                }
                if k >= a {
                    f(x);
                }
                true
            });
            blk += 1;
        }
    }
}

// ---------------------------------------------------------------- Elias-Fano

/// Ones (and zeros) between select samples.
const EF_SELECT_EVERY: usize = 256;

/// Elias-Fano over `v - v[0]` per chunk, with select samples every 256 ones and every 256 zeros.
pub(crate) struct EliasFano {
    n: usize,
    base: i64,
    max: u64,
    l: u32,
    low: Vec<u8>,
    high: Vec<u64>,
    sel1: Vec<u32>,
    sel0: Vec<u32>,
}

impl EliasFano {
    /// Position of the `k`-th set bit at or after bit `pos` (k = 0: the first one at or after `pos`).
    #[inline(always)]
    fn select_from(&self, pos: usize, mut k: usize, ones: bool) -> usize {
        let mut w = pos / 64;
        let word = |w: usize| if ones { self.high[w] } else { !self.high[w] };
        let mut cur = word(w) & (u64::MAX << (pos % 64));
        loop {
            let c = cur.count_ones() as usize;
            if k < c {
                for _ in 0..k {
                    cur &= cur - 1;
                }
                return w * 64 + cur.trailing_zeros() as usize;
            }
            k -= c;
            w += 1;
            cur = word(w);
        }
    }
    fn select1(&self, i: usize) -> usize {
        let s = i / EF_SELECT_EVERY;
        self.select_from(self.sel1[s] as usize, i - s * EF_SELECT_EVERY, true)
    }
    fn select0(&self, i: usize) -> usize {
        let s = i / EF_SELECT_EVERY;
        self.select_from(self.sel0[s] as usize, i - s * EF_SELECT_EVERY, false)
    }
    #[inline(always)]
    fn low(&self, i: usize) -> u64 {
        read_bits(&self.low, i * self.l as usize, self.l)
    }
}

impl Codec for EliasFano {
    const NAME: &'static str = "elias-fano";
    fn encode(v: &[i64]) -> Self {
        let n = v.len();
        let base = v[0];
        let max = (v[n - 1] - base) as u64;
        let l = if max / n as u64 > 0 { (max / n as u64).ilog2() } else { 0 };
        let nbits = n + (max >> l) as usize + 1;
        let mut high = vec![0u64; nbits.div_ceil(64) + 2];
        let mut low = Vec::new();
        pack(&mut low, v.iter().map(|&x| ((x - base) as u64) & crate::bits::mask(l)), l);
        low.extend_from_slice(&[0; PAD]);
        let mut sel1 = Vec::new();
        for (i, &x) in v.iter().enumerate() {
            let p = (((x - base) as u64) >> l) as usize + i;
            high[p / 64] |= 1 << (p % 64);
            if i % EF_SELECT_EVERY == 0 {
                sel1.push(p as u32);
            }
        }
        let mut sel0 = Vec::new();
        let mut zeros = 0usize;
        for p in 0..nbits {
            if high[p / 64] >> (p % 64) & 1 == 0 {
                if zeros.is_multiple_of(EF_SELECT_EVERY) {
                    sel0.push(p as u32);
                }
                zeros += 1;
            }
        }
        // terminating zeros so select0 always finds one
        let last = high.len() - 1;
        high[last] = 0;
        Self { n, base, max, l, low, high, sel1, sel0 }
    }
    fn len(&self) -> usize {
        self.n
    }
    fn bytes(&self) -> usize {
        let hb = (self.n + (self.max >> self.l) as usize + 1).div_ceil(8);
        5 + 8 + 1 + (self.n * self.l as usize).div_ceil(8) + hb + (self.sel1.len() + self.sel0.len()) * 4
    }
    fn get(&self, i: usize) -> i64 {
        let p = self.select1(i);
        let hi = (p - i) as u64;
        self.base + ((hi << self.l) | self.low(i)).cast_signed()
    }
    fn lower_bound(&self, t: i64) -> usize {
        if t <= self.base {
            return 0;
        }
        let x = (t - self.base) as u64;
        if x > self.max {
            return self.n;
        }
        let h = (x >> self.l) as usize;
        let xl = x & crate::bits::mask(self.l);
        // start of bucket h in the bit vector: after the h-th zero
        let pos = if h == 0 { 0 } else { self.select0(h - 1) + 1 };
        let mut i = pos - h;
        let mut p = pos;
        loop {
            if self.high[p / 64] >> (p % 64) & 1 == 0 {
                return i; // bucket ended: next item is in a higher bucket, so > x
            }
            if self.low(i) >= xl {
                return i;
            }
            i += 1;
            p += 1;
        }
    }
    fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        if a >= b {
            return;
        }
        let mut p = self.select1(a);
        let mut w = p / 64;
        let mut cur = self.high[w] & (u64::MAX << (p % 64));
        for i in a..b {
            while cur == 0 {
                w += 1;
                cur = self.high[w];
            }
            p = w * 64 + cur.trailing_zeros() as usize;
            cur &= cur - 1;
            let hi = (p - i) as u64;
            f(self.base + ((hi << self.l) | self.low(i)).cast_signed());
        }
    }
}

// ---------------------------------------------------------------- ends, beside the starts

/// Bytes of an end column for `starts` and `ends` (both of one chunk) in each mode.
pub(crate) struct EndSizes {
    pub raw: usize,
    pub durations: usize,
    pub same_as_next: Option<usize>,
    pub absent: Option<usize>,
}

/// Packs durations with plain frame-of-reference per 128 (durations are not sorted).
pub(crate) struct Durations {
    min: Vec<i64>,
    width: Vec<u8>,
    off: Vec<u32>,
    data: Vec<u8>,
}

impl Durations {
    pub(crate) fn encode(d: &[i64]) -> Self {
        let mut s = Self { min: vec![], width: vec![], off: vec![], data: vec![] };
        for blk in d.chunks(128) {
            let lo = *blk.iter().min().expect("non-empty");
            let hi = *blk.iter().max().expect("non-empty");
            let w = bits_needed((hi - lo) as u64);
            s.min.push(lo);
            s.width.push(w as u8);
            s.off.push(s.data.len() as u32);
            pack(&mut s.data, blk.iter().map(|&x| (x - lo) as u64), w);
        }
        s.data.extend_from_slice(&[0; PAD]);
        s
    }
    pub(crate) fn bytes(&self) -> usize {
        1 + self.min.len() * (8 + 1 + 4) + self.data.len() - PAD
    }
    #[inline]
    pub(crate) fn get(&self, i: usize) -> i64 {
        let b = i / 128;
        let w = self.width[b] as u32;
        self.min[b] + (read_bits(&self.data, self.off[b] as usize * 8 + (i % 128) * w as usize, w)).cast_signed()
    }
}

pub(crate) fn end_sizes(starts: &[i64], ends: &[i64]) -> EndSizes {
    let d: Vec<i64> = starts.iter().zip(ends).map(|(s, e)| e - s).collect();
    let same = starts.windows(2).zip(ends).all(|(w, &e)| e == w[1]);
    let absent = d.iter().all(|&x| x == 0);
    EndSizes {
        raw: ends.len() * 8,
        durations: Durations::encode(&d).bytes(),
        same_as_next: same.then_some(1 + 8),
        absent: absent.then_some(1),
    }
}
