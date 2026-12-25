// A phosphor beam's light (TL-329): segments blended into a batch as a gaussian spot moving along them, batches added into
// a sum, a halo blurred from that at a lower resolution, and the two shown through a tone curve in the beam's colours.
// A line is blended into the batch alone and shown in one colour (TL-374). Prepended with ve_gpu's COMMON_WGSL.

struct Beam {
    // the view's corner in the target and its size, whole pixels
    origin_px: vec2<f32>,
    size_px: vec2<f32>,
    // the view's centre from that corner, pixels
    centre_px: vec2<f32>,
    pixels_per_point: f32,
    // turns light into the unit the batch, the sum and the halo keep it in
    light_scale: f32,
    // the spread of the core, pixels
    sigma_px: f32,
    // the spread of the halo, pixels, and the pixels under one of its texels each way
    halo_sigma_px: f32,
    halo_step_px: f32,
    // turns light in that unit into the path's median lights
    gain: f32,
    // the colours of the light, gamma, not premultiplied
    colour: vec4<f32>,
    hot: vec4<f32>,
    // the part of the light that spreads far in the glass, and the spread of that, texels of the halo
    spread: f32,
    spread_sigma: f32,
    // what the light there is still has to be multiplied by: how it faded, and from its unit into the one above
    fade: f32,
    // half the width of a line, pixels; 0 for light
    line_half_px: f32,
};
@group(1) @binding(0) var<uniform> beam: Beam;
@group(2) @binding(0) var light: texture_2d<f32>;
@group(2) @binding(1) var halo: texture_2d<f32>;
@group(2) @binding(2) var bilinear: sampler;
@group(2) @binding(3) var wide: texture_2d<f32>;

// The most a texel counts for, in that unit: a half float past it is no number. It shows as white as any light.
const LIGHT_MAX: f32 = 6e4;
// Spreads after which a gaussian is dark.
const REACH: f32 = 3.5;
// The part of the light the halo takes from the core.
const HALO_SHARE: f32 = 0.3;
// How bright the path's median light shows, in lights that show at half brightness: a line at an even speed glows, and
// slower stretches still have room to turn hot.
const EXPOSURE: f32 = 3.5;
// The tone curve's slope: below 1, faint light shows beside bright.
const TONE: f32 = 0.7;
// Texels of the halo under one of the wide blur's each way; gpu.rs has the same.
const SPREAD_STEP: f32 = 4.0;
// How bright light spread in a full glass shows beside the same light in the trace.
const SPREAD_SHARE: f32 = 0.35;

struct Segment {
    // from x, y, to x, y: points from the view's centre
    @location(0) ends: vec4<f32>,
    // the light at its start and end
    @location(1) light: vec2<f32>,
};

struct Stroke {
    @builtin(position) pos: vec4<f32>,
    // along the segment from its start and across it, in spreads of the core
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) len: f32,
    @location(2) @interpolate(flat) light: vec2<f32>,
};

@vertex
fn vs_segment(@builtin(vertex_index) i: u32, s: Segment) -> Stroke {
    let a = s.ends.xy * beam.pixels_per_point + beam.centre_px;
    let b = s.ends.zw * beam.pixels_per_point + beam.centre_px;
    let len = length(b - a);
    var u = vec2<f32>(1.0, 0.0);
    if len > 1e-6 {
        u = (b - a) / len;
    }
    let reach = max(REACH * beam.sigma_px, beam.line_half_px) + 0.5;
    let k = corner(i);
    let at = vec2<f32>(mix(-reach, len + reach, k.x), mix(-reach, reach, k.y));
    let px = a + u * at.x + vec2<f32>(-u.y, u.x) * at.y;
    var out: Stroke;
    out.pos = vec4<f32>(2.0 * px.x / beam.size_px.x - 1.0, 1.0 - 2.0 * px.y / beam.size_px.y, 0.0, 1.0);
    out.at = at / beam.sigma_px;
    out.len = len / beam.sigma_px;
    out.light = s.light * beam.light_scale;
    return out;
}

// The part of a gaussian of spread 1 below x (Abramowitz and Stegun 7.1.25, within 2.5e-5).
fn below(x: f32) -> f32 {
    let z = abs(x) * 0.70710678;
    let t = 1.0 / (1.0 + 0.47047 * z);
    let tail = 0.5 * t * (0.3480242 + t * (-0.0958798 + t * 0.7478556)) * exp(-z * z);
    return select(tail, 1.0 - tail, x > 0.0);
}

fn gauss(x: f32) -> f32 {
    return 0.39894228 * exp(-0.5 * x * x);
}

@fragment
fn fs_segment(in: Stroke) -> @location(0) vec4<f32> {
    var along = gauss(in.at.x);
    var k = 0.5;
    if in.len > 0.05 {
        along = (below(in.at.x) - below(in.at.x - in.len)) / in.len;
        k = clamp(in.at.x / in.len, 0.0, 1.0);
    }
    // light per square point
    let sigma = beam.sigma_px / beam.pixels_per_point;
    let v = mix(in.light.x, in.light.y, k) * max(along, 0.0) * gauss(in.at.y) / (sigma * sigma);
    return vec4<f32>(min(v, LIGHT_MAX), 0.0, 0.0, 1.0);
}

// How much of a pixel a line covers, its ends round.
@fragment
fn fs_line(in: Stroke) -> @location(0) vec4<f32> {
    let past = in.at.x - clamp(in.at.x, 0.0, in.len);
    let far = length(vec2<f32>(past, in.at.y)) * beam.sigma_px;
    return vec4<f32>(clamp(beam.line_half_px + 0.5 - far, 0.0, 1.0) * min(2.0 * beam.line_half_px, 1.0), 0.0, 0.0, 1.0);
}

// One triangle over the whole target.
@vertex
fn vs_whole(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// A texel of `light`: a sum is a half float and what it was rounded by; other textures have no second part, which reads 0.
fn lit(at: vec2<i32>) -> f32 {
    let parts = textureLoad(light, at, 0).rg;
    return parts.x + parts.y;
}

// The light there is, `left` of it, and the batch: `light` is the sum, `halo` the batch.
fn added(pos: vec4<f32>, left: f32) -> vec4<f32> {
    let at = vec2<i32>(pos.xy);
    let sum = min(lit(at) * left + min(textureLoad(halo, at, 0).r, LIGHT_MAX), LIGHT_MAX);
    let near = quantizeToF16(sum);
    return vec4<f32>(near, sum - near, 0.0, 1.0);
}

@fragment
fn fs_add(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return added(pos, 1.0);
}

@fragment
fn fs_fade_add(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return added(pos, beam.fade);
}

// The gaussian of spread `sigma` about `centre` along `axis`, the texel across it `across`; all in texels of `light`.
fn blurred(centre: f32, across: i32, axis: vec2<i32>, sigma: f32) -> f32 {
    let size = vec2<i32>(textureDimensions(light));
    let n = i32(ceil(3.0 * sigma));
    let c = i32(floor(centre));
    var sum = 0.0;
    var weight = 0.0;
    for (var i = -n; i <= n; i += 1) {
        let w = gauss((f32(c + i) + 0.5 - centre) / sigma);
        weight += w;
        let at = axis * (c + i) + (vec2<i32>(1, 1) - axis) * across;
        if all(at >= vec2<i32>(0, 0)) && all(at < size) {
            sum += w * lit(at);
        }
    }
    return sum / weight;
}

// The halo's first pass: along x, its texels wide, one row a pixel.
@fragment
fn fs_halo_x(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let v = blurred(pos.x * beam.halo_step_px, i32(pos.y), vec2<i32>(1, 0), beam.halo_sigma_px);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

// The second: along y.
@fragment
fn fs_halo_y(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let v = blurred(pos.y * beam.halo_step_px, i32(pos.x), vec2<i32>(0, 1), beam.halo_sigma_px);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

// The light spread in the glass, blurred from the halo as the halo is from the light: along x, then along y.
@fragment
fn fs_spread_x(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let v = blurred(pos.x * SPREAD_STEP, i32(pos.y), vec2<i32>(1, 0), beam.spread_sigma);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

@fragment
fn fs_spread_y(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let v = blurred(pos.y * SPREAD_STEP, i32(pos.x), vec2<i32>(0, 1), beam.spread_sigma);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

struct Shown {
    @builtin(position) pos: vec4<f32>,
    // pixels from the view's corner
    @location(0) at: vec2<f32>,
};

@vertex
fn vs_show(@builtin(vertex_index) i: u32) -> Shown {
    var out: Shown;
    out.at = corner(i) * beam.size_px;
    out.pos = ndc(beam.origin_px + out.at);
    return out;
}

@fragment
fn fs_show(in: Shown) -> @location(0) vec4<f32> {
    let core = lit(vec2<i32>(floor(in.at)));
    let around = textureSampleLevel(halo, bilinear, in.at / (vec2<f32>(textureDimensions(halo)) * beam.halo_step_px), 0.0).r;
    var x = pow(mix(core, around, HALO_SHARE) * beam.gain * EXPOSURE, TONE);
    if beam.spread > 0.0 {
        let size = vec2<f32>(textureDimensions(wide)) * beam.halo_step_px * SPREAD_STEP;
        let far = textureSampleLevel(wide, bilinear, in.at / size, 0.0).r;
        x += beam.spread * SPREAD_SHARE * pow(far * beam.gain * EXPOSURE, TONE);
    }
    let bright = x / (1.0 + x);
    let rgb = mix(beam.colour.rgb, beam.hot.rgb, smoothstep(0.6, 0.95, bright));
    return output(vec4<f32>(rgb * bright, bright));
}

// A line: `halo` is the batch it was blended into.
@fragment
fn fs_show_line(in: Shown) -> @location(0) vec4<f32> {
    let cover = textureLoad(halo, vec2<i32>(floor(in.at)), 0).r * beam.colour.a;
    return output(vec4<f32>(beam.colour.rgb * cover, cover));
}
