//! Channel mixing between interleaved buffers.

use core::cmp::Ordering;

/// Mix the samples of `src`, `from` channels each, into `dst`, `to` channels each, as many samples as both hold.
///
/// To fewer channels, output channel `c` is the mean of input channels `c`, `c + to`, ...; to more, it repeats
/// input channel `c % from`.
pub(super) fn mix(src: &[f32], from: usize, dst: &mut [f32], to: usize) {
    for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
        match to.cmp(&from) {
            Ordering::Equal => d.copy_from_slice(s),
            Ordering::Less => {
                for (c, v) in d.iter_mut().enumerate() {
                    let (sum, n) = s.iter().skip(c).step_by(to).fold((0.0f32, 0u16), |(sum, n), x| (sum + x, n + 1));
                    *v = sum / f32::from(n);
                }
            }
            Ordering::Greater => {
                for (v, x) in d.iter_mut().zip(s.iter().cycle()) {
                    *v = *x;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mix;

    #[test]
    fn mixes_down_by_mean_and_up_by_repeat() {
        let mut mono = [0.0; 2];
        mix(&[0.2, 0.4, -1.0, 1.0], 2, &mut mono, 1);
        assert_eq!(mono, [0.3, 0.0]);
        let mut stereo = [0.0; 4];
        mix(&[0.5, -0.5], 1, &mut stereo, 2);
        assert_eq!(stereo, [0.5, 0.5, -0.5, -0.5]);
        let mut two = [0.0; 2];
        mix(&[1.0, 2.0, 3.0, 4.0], 4, &mut two, 2);
        assert_eq!(two, [2.0, 3.0]);
    }
}
