//! Bands: their shapes, their parameters, and what follows from these.

use alloc::vec;
use alloc::vec::Vec;

use crate::faddeeva::{Complex, faddeeva};

/// The most parameters of one band.
const PARAMETERS_MAX: usize = 4;

/// √(ln 2).
const SQRT_LN_2: f64 = 0.832_554_611_157_697_7;

/// √(π / ln 2) / 2: the area of a Gauss band of height 1 and full width 1 at half its height.
const GAUSS_AREA: f64 = 1.064_467_019_431_226_2;

/// The shape of a band. Every width is a full width at half the height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `1 / (1 + 4 u²)`, `u` the distance from the centre in widths.
    Lorentz,
    /// `exp(-4 ln 2 u²)`.
    Gauss,
    /// A sum of both with the same width.
    PseudoVoigt,
    /// A Lorentz band widened by a Gauss one: their convolution.
    Voigt,
}

/// What a parameter of a band or of the baseline is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The height of the band at its centre, above the baseline.
    Height,
    /// The x of its centre.
    Centre,
    /// Its full width at half its height.
    Width,
    /// The share of the Lorentz shape in a pseudo-Voigt band, 0 to 1.
    LorentzShare,
    /// The width of the Gauss part of a Voigt band.
    GaussWidth,
    /// The width of the Lorentz part of a Voigt band.
    LorentzWidth,
    /// The factor of the baseline's Chebyshev polynomial of this degree, over the fitted range scaled to -1..1.
    Baseline(usize),
}

impl Shape {
    /// What its parameters are, in their order.
    pub fn roles(self) -> &'static [Role] {
        match self {
            Self::Lorentz | Self::Gauss => &[Role::Height, Role::Centre, Role::Width],
            Self::PseudoVoigt => &[Role::Height, Role::Centre, Role::Width, Role::LorentzShare],
            Self::Voigt => &[Role::Height, Role::Centre, Role::GaussWidth, Role::LorentzWidth],
        }
    }
}

/// The start of one parameter of a fit, and where it may go.
///
/// ```
/// use eventfull_curve::Parameter;
///
/// let width = Parameter::from(12.0).between(5.0, 40.0);
/// let centre = Parameter::held(1580.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Parameter {
    pub(crate) start: f64,
    pub(crate) bounds: Option<[f64; 2]>,
    pub(crate) held: bool,
}

impl From<f64> for Parameter {
    /// A parameter that starts here, with the bounds of its role: a centre inside the fitted range, a width from a
    /// hundredth of the points' spacing to twice the range, a share from 0 to 1, a height without bounds.
    fn from(start: f64) -> Self {
        Self { start, bounds: None, held: false }
    }
}

impl Parameter {
    /// A parameter that stays at `value`.
    pub fn held(value: f64) -> Self {
        Self { start: value, bounds: None, held: true }
    }

    /// Bounds of its own, both included; one may be infinite.
    pub fn between(self, least: f64, most: f64) -> Self {
        Self { bounds: Some([least, most]), ..self }
    }
}

/// A band to fit: its shape and the start of its parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    pub(crate) shape: Shape,
    pub(crate) parameters: Vec<Parameter>,
}

impl Band {
    /// A Lorentz band.
    pub fn lorentz(height: impl Into<Parameter>, centre: impl Into<Parameter>, width: impl Into<Parameter>) -> Self {
        Self {
            shape: Shape::Lorentz,
            parameters: vec![height.into(), centre.into(), width.into()],
        }
    }

    /// A Gauss band.
    pub fn gauss(height: impl Into<Parameter>, centre: impl Into<Parameter>, width: impl Into<Parameter>) -> Self {
        Self {
            shape: Shape::Gauss,
            parameters: vec![height.into(), centre.into(), width.into()],
        }
    }

    /// A pseudo-Voigt band.
    pub fn pseudo_voigt(
        height: impl Into<Parameter>,
        centre: impl Into<Parameter>,
        width: impl Into<Parameter>,
        lorentz_share: impl Into<Parameter>,
    ) -> Self {
        Self {
            shape: Shape::PseudoVoigt,
            parameters: vec![height.into(), centre.into(), width.into(), lorentz_share.into()],
        }
    }

    /// A Voigt band with the widths of its Gauss and its Lorentz part.
    pub fn voigt(
        height: impl Into<Parameter>,
        centre: impl Into<Parameter>,
        gauss_width: impl Into<Parameter>,
        lorentz_width: impl Into<Parameter>,
    ) -> Self {
        Self {
            shape: Shape::Voigt,
            parameters: vec![height.into(), centre.into(), gauss_width.into(), lorentz_width.into()],
        }
    }

    /// A band of `shape` from what a look at the curve gives: a pseudo-Voigt starts half and half, a Voigt with parts
    /// that make up `width`.
    pub fn of(shape: Shape, height: f64, centre: f64, width: f64) -> Self {
        match shape {
            Shape::Lorentz => Self::lorentz(height, centre, width),
            Shape::Gauss => Self::gauss(height, centre, width),
            Shape::PseudoVoigt => Self::pseudo_voigt(height, centre, width, 0.5),
            Shape::Voigt => Self::voigt(height, centre, 0.6 * width, 0.6 * width),
        }
    }

    /// Its shape.
    pub fn shape(&self) -> Shape {
        self.shape
    }
}

/// A band at certain parameters, ready to be read at many places.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Ready {
    /// Height, centre, width and the share of the Lorentz shape.
    Mixed {
        height: f64,
        centre: f64,
        width: f64,
        share: f64,
    },
    Voigt(ReadyVoigt),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadyVoigt {
    height: f64,
    centre: f64,
    gauss: f64,
    /// The imaginary part of the argument, √(ln 2) times Lorentz over Gauss width.
    depth: f64,
    /// The function at the centre, and its slope along the depth.
    top: f64,
    top_slope: f64,
}

impl Ready {
    /// The band of `shape` at `parameters`, in the order of [Shape::roles].
    pub fn new(shape: Shape, parameters: &[f64]) -> Self {
        let at = |i: usize| parameters.get(i).copied().unwrap_or(0.0);
        let (height, centre, width) = (at(0), at(1), at(2));
        let share = match shape {
            Shape::Lorentz => 1.0,
            Shape::Gauss => 0.0,
            Shape::PseudoVoigt => at(3),
            Shape::Voigt => {
                let depth = SQRT_LN_2 * at(3) / width;
                let (top, slope) = faddeeva(Complex::new(0.0, depth));
                return Self::Voigt(ReadyVoigt {
                    height,
                    centre,
                    gauss: width,
                    depth,
                    top: top.re,
                    top_slope: -slope.im,
                });
            }
        };
        Self::Mixed { height, centre, width, share }
    }

    /// The band at `x`, and its slope along each parameter; a shape with three leaves the last alone.
    pub fn read(&self, x: f64, slopes: &mut [f64]) -> f64 {
        let (value, all) = match self {
            Self::Mixed { height, centre, width, share } => {
                let u = (x - centre) / width;
                let lorentz = 1.0 / (1.0 + 4.0 * u * u);
                let gauss = libm::exp(-4.0 * core::f64::consts::LN_2 * u * u);
                let shape = share * lorentz + (1.0 - share) * gauss;
                let along = -8.0 * u * (share * lorentz * lorentz + (1.0 - share) * core::f64::consts::LN_2 * gauss);
                let by_u = height * along / width;
                (height * shape, [shape, -by_u, -by_u * u, height * (lorentz - gauss)])
            }
            Self::Voigt(voigt) => voigt.read(x),
        };
        slopes.iter_mut().zip(all).for_each(|(slope, new)| *slope = new);
        value
    }
}

impl ReadyVoigt {
    fn read(&self, x: f64) -> (f64, [f64; PARAMETERS_MAX]) {
        let scale = 2.0 * SQRT_LN_2 / self.gauss;
        let across = scale * (x - self.centre);
        let (w, slope) = faddeeva(Complex::new(across, self.depth));
        let shape = w.re / self.top;
        // The share by which the band's top moves goes off each slope, as the height stays the height.
        let by_depth = (-slope.im - shape * self.top_slope) / self.top;
        let by_across = slope.re / self.top;
        let slopes = [
            shape,
            -self.height * by_across * scale,
            -self.height * (by_across * across + by_depth * self.depth) / self.gauss,
            self.height * by_depth * SQRT_LN_2 / self.gauss,
        ];
        (self.height * shape, slopes)
    }
}

/// The area under a whole band.
pub(crate) fn area(shape: Shape, parameters: &[f64]) -> f64 {
    let lorentz = core::f64::consts::FRAC_PI_2;
    match Ready::new(shape, parameters) {
        Ready::Mixed { height, width, share, .. } => height * width * (share * lorentz + (1.0 - share) * GAUSS_AREA),
        Ready::Voigt(voigt) => voigt.height * voigt.gauss * GAUSS_AREA / voigt.top,
    }
}

/// The full width of a band at half its height.
pub(crate) fn full_width(shape: Shape, parameters: &[f64]) -> f64 {
    let Ready::Voigt(voigt) = Ready::new(shape, parameters) else {
        return parameters.get(2).copied().unwrap_or(0.0);
    };
    let lorentz = voigt.depth * voigt.gauss / SQRT_LN_2;
    // Olivero and Longbothum's formula is right to 0.02 %; a few steps of Newton make it exact.
    let mut width = 0.5346 * lorentz + libm::sqrt(0.2166 * lorentz * lorentz + voigt.gauss * voigt.gauss);
    let unit = ReadyVoigt { height: 1.0, centre: 0.0, ..voigt };
    for _ in 0..6 {
        let (value, [_, by_centre, ..]) = unit.read(width / 2.0);
        if by_centre.abs() > 0.0 {
            width += 2.0 * (value - 0.5) / by_centre;
        }
    }
    width
}

/// The slope of a figure of a band along each of its parameters.
///
/// By central differences: both figures are smooth and cheap, so eight digits are left.
pub(crate) fn slopes_of(figure: impl Fn(&[f64]) -> f64, parameters: &[f64]) -> Vec<f64> {
    (0..parameters.len())
        .map(|i| {
            let moved = |by: f64| {
                let mut moved = parameters.to_vec();
                if let Some(parameter) = moved.get_mut(i) {
                    *parameter += by;
                }
                figure(&moved)
            };
            let size = parameters.get(i).copied().unwrap_or(0.0).abs();
            let step = if size > 0.0 { size * 1e-5 } else { 1e-5 };
            (moved(step) - moved(-step)) / (2.0 * step)
        })
        .collect()
}
