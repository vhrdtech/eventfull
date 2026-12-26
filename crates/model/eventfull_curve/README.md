# eventfull_curve

Steps on curves: y over a rising x, evenly spaced or not, such as a spectrum. Each step takes a `Curve` and checked settings and gives the new curve with what was taken away.

- `remove_spikes`: a few points far above their neighbours, listed with place and height. A band at least one row wider than a spike survives.
- `remove_baseline`: asymmetric least squares (asls, arpls) or a polynomial, with regions left out.
- `smooth`: Savitzky-Golay with derivatives, on the real places of uneven points.
- `remove_ripple`: a periodic ripple in a region, with period and amplitude, both of which may change along x.
- `normalise`, `area`, `cut`, `resample`.
- `find_bands` and `fit_bands`: Lorentz, Gauss, pseudo-Voigt and Voigt bands with an optional baseline, standard errors, correlations, and ratios of heights and areas with their errors.
- `known_band`: a band of a known place, shape and width. It gives the height with its error, or the greatest height that can hide in the curve there.
- `combine_scans`: one curve out of 3 to 64 repeated scans, with the error of each point. A cosmic ray in one scan is left out and listed.

A step that can take long also runs in short turns: `fit_bands_in_turns` and its like give a `Run`, which says how much is done and stops when it is dropped. The result has the same bits.

A missing cell is NaN and stays missing. Limits are named constants; a step refuses what is past one and never cuts it short.

## Errors of a fit

The errors hold for noise that is independent from point to point. Without a given noise the fit takes it from the residuals, and the result says so. Smoothed or resampled data gives errors that are too small; `Fit::cautions` says so where the residuals show it.

## A band that hardly shows

A search or a free fit finds nothing in a weak curve, or follows its noise. `known_band` asks a narrower question: how high is a band of this width at this place? Its answer is one of two:

- `Answer::Stands`: the height with its error.
- `Answer::AtMost`: a limit. A higher band would have shown, with the confidence asked for.

The error comes from the noise and from the same question at places beside the band. The more cautious of the two counts. A ripple or smoothed noise therefore raises the limit and passes for no band. Other bands nearby have to be left out.

The tests count over 1000 made curves how often a limit lies below the true height.

## Repeated scans

`combine_scans` reads the noise from the differences between the scans. Its error therefore needs no guess of what is a band and what is noise. `known_band` and `fit_bands` take it as `Noise::PerRow`.

What is the same in each scan stays in the curve: a ripple of the optics, a background. The error does not count it.

A level and a slope of its own are taken off each scan. A strength of its own is only for curves far above their noise.

## Why the solvers are the crate's own

The crate has its own banded solver, bounded Levenberg-Marquardt fit and Faddeeva function, on `libm` alone:

| Crate looked at | Why not |
|---|---|
| `levenberg-marquardt` 0.15 | no bounds; brings in nalgebra |
| `chifit` 0.3 | built on it, no bounds |
| `rslmfit` 0.4 | GPL-3.0 |
| `errorfunctions` 0.2 | takes `exp` from the platform, so results differ between platforms |

Every result has the same bits on every platform. `tests/it/reference.rs` holds the numbers of scipy and pybaselines to compare with. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
