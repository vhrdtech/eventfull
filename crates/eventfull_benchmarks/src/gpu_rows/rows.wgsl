// The direct path's shaders: shapes (rects with corners, inner strokes and hatching, segments with dashes, diamonds)
// and a series envelope's columns and mean line read straight from (along, min, max, mean) per column.
//
// Positions are screen pixels (one pixel a point). Coverage is a one pixel box filter of each edge, which is what
// egui's one pixel feathering gives. Colours are egui's: premultiplied, gamma space, blended One, OneMinusSrcAlpha.

struct Globals {
    screen: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

fn ndc(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(2.0 * p.x / g.screen.x - 1.0, 1.0 - 2.0 * p.y / g.screen.y, 0.0, 1.0);
}

fn unpack(c: u32) -> vec4<f32> {
    return vec4<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u), f32(c >> 24u)) / 255.0;
}

// The share of the pixel [d - 0.5, d + 0.5] inside [-half, half].
fn box1(d: f32, half: f32) -> f32 {
    return max(0.0, min(d + 0.5, half) - max(d - 0.5, -half));
}

// Signed distance to a box of half size `b` with corner radius `r`, centred at 0.
fn rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// A box's coverage: exact box filter when square cornered, a distance ramp when rounded.
fn box_cover(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>, r: f32) -> f32 {
    let c = (lo + hi) * 0.5;
    let h = max((hi - lo) * 0.5, vec2<f32>(0.0));
    if r <= 0.0 {
        return box1(p.x - c.x, h.x) * box1(p.y - c.y, h.y);
    }
    return clamp(0.5 - rounded_box(p - c, h, min(r, min(h.x, h.y))), 0.0, 1.0);
}

const KIND_RECT: u32 = 0u;
const KIND_SEGMENT: u32 = 1u;
const KIND_DIAMOND: u32 = 2u;
const KIND_HATCH: u32 = 3u;
const HATCH_STEP: f32 = 4.0;

struct ShapeIn {
    // rect: x0 y0 x1 y1; segment: x0 y0 x1 y1; diamond: cx cy half 0; hatch: the hatched rect
    @location(0) a: vec4<f32>,
    @location(1) clip: vec4<f32>,
    // rect: stroke width, corner radius; segment: width, 0, dash, gap; hatch: width, phase, slant k
    @location(2) p: vec4<f32>,
    // kind, fill, stroke, unused
    @location(3) c: vec4<u32>,
};

struct ShapeOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) a: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) p: vec4<f32>,
    @location(3) @interpolate(flat) c: vec4<u32>,
    @location(4) px: vec2<f32>,
};

fn corner(i: u32) -> vec2<f32> {
    // two triangles: 0 1 2, 2 1 3
    let k = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0));
    return k[i];
}

@vertex
fn vs_shape(@builtin(vertex_index) vi: u32, s: ShapeIn) -> ShapeOut {
    var lo: vec2<f32>;
    var hi: vec2<f32>;
    if s.c.x == KIND_DIAMOND {
        lo = s.a.xy - vec2<f32>(s.a.z + 2.0);
        hi = s.a.xy + vec2<f32>(s.a.z + 2.0);
    } else {
        let m = s.p.x * 0.5 + 1.5;
        lo = min(s.a.xy, s.a.zw) - vec2<f32>(m);
        hi = max(s.a.xy, s.a.zw) + vec2<f32>(m);
    }
    lo = max(lo, s.clip.xy);
    hi = min(hi, s.clip.zw);
    let px = mix(lo, hi, corner(vi));
    var o: ShapeOut;
    o.pos = ndc(px);
    o.a = s.a;
    o.clip = s.clip;
    o.p = s.p;
    o.c = s.c;
    o.px = px;
    return o;
}

fn segment_cover(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, w: f32, dash: f32, gap: f32) -> f32 {
    let d = b - a;
    let len = length(d);
    if len <= 0.0 {
        return 0.0;
    }
    let u = d / len;
    let t = dot(p - a, u);
    let n = dot(p - a, vec2<f32>(-u.y, u.x));
    // butt ends half a pixel past each end point, as egui's caps
    var along = box1(t - len * 0.5, len * 0.5 + 0.5);
    if dash > 0.0 {
        let m = t - floor(t / (dash + gap)) * (dash + gap);
        along = min(along, box1(m - dash * 0.5, dash * 0.5) + box1(m - (dash + gap) - dash * 0.5, dash * 0.5));
    }
    return along * box1(n, w * 0.5);
}

@fragment
fn fs_shape(i: ShapeOut) -> @location(0) vec4<f32> {
    let p = i.px;
    if p.x < i.clip.x || p.y < i.clip.y || p.x > i.clip.z || p.y > i.clip.w {
        discard;
    }
    let fill = unpack(i.c.y);
    let stroke = unpack(i.c.z);
    var out = vec4<f32>(0.0);
    switch i.c.x {
        case KIND_RECT: {
            let outer = box_cover(p, i.a.xy, i.a.zw, i.p.y);
            let w = i.p.x;
            if w > 0.0 {
                let inner = box_cover(p, i.a.xy + vec2<f32>(w), i.a.zw - vec2<f32>(w), max(i.p.y - w, 0.0));
                out = fill * inner + stroke * (outer - inner);
            } else {
                out = fill * outer;
            }
        }
        case KIND_SEGMENT: {
            out = stroke * segment_cover(p, i.a.xy, i.a.zw, i.p.x, i.p.z, i.p.w);
        }
        case KIND_DIAMOND: {
            let q = abs(p - i.a.xy);
            // a filled diamond with a one pixel stroke on its edge: half a pixel past it
            let sd = (q.x + q.y - i.a.z) * 0.70710678 - 0.5;
            out = fill * clamp(0.5 - sd, 0.0, 1.0);
        }
        case KIND_HATCH: {
            // the painter's bands of whole pixels: x + k y of the pixel centre within the width past an edge, the
            // edges half a pixel before the phase and every step from it
            let s = (p.x + i.p.z * p.y) - (i.p.y - 0.5);
            let m = s - floor(s / HATCH_STEP) * HATCH_STEP;
            out = stroke * select(0.0, 1.0, m < i.p.x);
        }
        default: {}
    }
    if out.a <= 0.0 {
        discard;
    }
    return out;
}

// One envelope: where its row is, its lane's clip across, its value map and colours.
struct Env {
    // body left, top; lane across0, across1
    place: vec4<f32>,
    // value lo, hi; across_lo, across_hi
    map: vec4<f32>,
    // band colour, mean colour
    colours: vec4<u32>,
    // mean line width
    widths: vec4<f32>,
};
@group(1) @binding(0) var<uniform> env: Env;

fn across(v: f32) -> f32 {
    return env.map.z + (v - env.map.x) / (env.map.y - env.map.x) * (env.map.w - env.map.z);
}

// Rust's round, half away from zero (WGSL's round is half to even), to a pixel centre.
fn rpc(v: f32) -> f32 {
    let u = v - 0.5;
    return sign(u) * floor(abs(u) + 0.5) + 0.5;
}

struct BandOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) y: f32,
};

// A column: a vertical one pixel line from its min to its max, at least a point long, on pixel centres as egui
// rounds a vertical line segment.
@vertex
fn vs_band(@builtin(vertex_index) vi: u32, @location(0) col: vec4<f32>) -> BandOut {
    let a = across(col.y);
    let b = across(col.z);
    let lo = min(min(a, b), (a + b) * 0.5 - 0.5);
    let hi = max(max(a, b), (a + b) * 0.5 + 0.5);
    let x = rpc(env.place.x + col.x);
    let y0 = rpc(env.place.y + lo + 0.25) - 0.5;
    let y1 = rpc(env.place.y + hi - 0.25) + 0.5;
    let k = corner(vi);
    let px = vec2<f32>(x - 0.5 + k.x, mix(y0, y1, k.y));
    var o: BandOut;
    o.pos = ndc(px);
    o.y = px.y;
    return o;
}

@fragment
fn fs_band(i: BandOut) -> @location(0) vec4<f32> {
    let y = i.pos.y;
    if y < env.place.y + env.place.z || y > env.place.y + env.place.w {
        discard;
    }
    return unpack(env.colours.x);
}

struct MeanOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) px: vec2<f32>,
    @location(1) @interpolate(flat) ab: vec4<f32>,
};

// A piece of the mean line between a column and the next.
@vertex
fn vs_mean(@builtin(vertex_index) vi: u32, @location(0) c0: vec4<f32>, @location(1) c1: vec4<f32>) -> MeanOut {
    let a = env.place.xy + vec2<f32>(c0.x, across(c0.w));
    let b = env.place.xy + vec2<f32>(c1.x, across(c1.w));
    let m = env.widths.x * 0.5 + 1.5;
    let px = mix(min(a, b) - vec2<f32>(m), max(a, b) + vec2<f32>(m), corner(vi));
    var o: MeanOut;
    o.pos = ndc(px);
    o.px = px;
    o.ab = vec4<f32>(a, b);
    return o;
}

@fragment
fn fs_mean(i: MeanOut) -> @location(0) vec4<f32> {
    let y = i.pos.y;
    if y < env.place.y + env.place.z || y > env.place.y + env.place.w {
        discard;
    }
    let c = segment_cover(i.px, i.ab.xy, i.ab.zw, env.widths.x, 0.0, 0.0);
    if c <= 0.0 {
        discard;
    }
    return unpack(env.colours.y) * c;
}
