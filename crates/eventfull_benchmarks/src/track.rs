//! A track of sealed chunks of one codec, with a chunk directory (first tick and first ordinal per chunk).

use crate::codec::Codec;

pub(crate) struct Track<C: Codec> {
    pub(crate) chunk: usize,
    pub(crate) chunks: Vec<C>,
    pub(crate) firsts: Vec<i64>,
}

impl<C: Codec> Track<C> {
    pub(crate) fn build(v: &[i64], chunk: usize) -> Self {
        let chunks: Vec<C> = v.chunks(chunk).map(C::encode).collect();
        let firsts = v.chunks(chunk).map(|c| c[0]).collect();
        Track { chunk, chunks, firsts }
    }

    /// Bytes of all chunks plus the directory (first tick i64, offset u64, count u32 per chunk).
    pub(crate) fn bytes(&self) -> usize {
        self.chunks.iter().map(C::bytes).sum::<usize>() + self.chunks.len() * 20
    }

    #[inline]
    pub(crate) fn get(&self, i: usize) -> i64 {
        self.chunks[i / self.chunk].get(i % self.chunk)
    }

    #[inline]
    pub(crate) fn lower_bound(&self, t: i64) -> usize {
        let idx = self.firsts.partition_point(|&f| f < t);
        if idx == 0 {
            return 0;
        }
        let c = idx - 1;
        c * self.chunk + self.chunks[c].lower_bound(t)
    }

    /// Last item at or before `t`, as an ordinal.
    #[inline]
    pub(crate) fn last_at_or_before(&self, t: i64) -> Option<usize> {
        self.lower_bound(t.saturating_add(1)).checked_sub(1)
    }

    pub(crate) fn for_each(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let mut i = a;
        while i < b {
            let c = i / self.chunk;
            let end = ((c + 1) * self.chunk).min(b);
            self.chunks[c].for_each(i - c * self.chunk, end - c * self.chunk, f);
            i = end;
        }
    }

    pub(crate) fn for_each_rev(&self, a: usize, b: usize, f: &mut impl FnMut(i64)) {
        let mut end = b;
        while end > a {
            let c = (end - 1) / self.chunk;
            let start = (c * self.chunk).max(a);
            self.chunks[c].for_each_rev(start - c * self.chunk, end - c * self.chunk, f);
            end = start;
        }
    }
}
