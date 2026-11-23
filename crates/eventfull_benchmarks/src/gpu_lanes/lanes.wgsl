// The direct path's shaders: shapes (rects with corners, inner strokes and hatching, segments with dashes, diamonds)
// and a series envelope's band of whole pixels, its edges as egui's mesh of them and its mean line, read straight
// from (along, min, max, mean) per column.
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

// One envelope: where its lane is, its lane's clip across, its value map and colours.
struct Env {
    // body left, top; lane across0, across1
    place: vec4<f32>,
    // value lo, hi; across_lo, across_hi
    map: vec4<f32>,
    // band colour, mean colour, edge colour
    colours: vec4<u32>,
    // mean line width, unused, unused, the envelope's column count (u32 bits)
    widths: vec4<f32>,
};
@group(1) @binding(0) var<uniform> env: Env;

fn across(v: f32) -> f32 {
    return env.map.z + (v - env.map.x) / (env.map.y - env.map.x) * (env.map.w - env.map.z);
}

struct BandOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) y: f32,
};

// A pixel of the band, (pixel along, lowest end, highest end, length) as the CPU folded it: a whole-pixel rect from
// the pixel the lowest end falls in to the one the highest end does, as the painter's mesh.
@vertex
fn vs_band(@builtin(vertex_index) vi: u32, @location(0) col: vec4<f32>) -> BandOut {
    let y0 = floor(env.place.y + col.y);
    let y1 = max(ceil(env.place.y + col.z), y0 + 1.0);
    let k = corner(vi);
    let px = vec2<f32>(col.x + k.x * col.w, mix(y0, y1, k.y));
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

// An edge, the line along the band's highest or lowest values, as egui tessellates a line one point wide with one
// pixel of feathering (`epaint::tessellator`, `Path::add_open_points` and `stroke_path`): no core, a ridge of the
// line's colour along the points fading out to a feathering either side, mitred at joins, a corner sharper than a
// right angle cut in two normals with a wedge between them, and a feathering of fade past each end. An instance is
// the piece from column k to k + 1, with columns k - 1 and k + 2 for its joins: eight triangles, unused ones empty.
struct EdgeOut {
    @builtin(position) pos: vec4<f32>,
    // the share of the line's colour, interpolated as egui interpolates its vertex colours
    @location(0) t: f32,
};

fn rot90(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(v.y, -v.x);
}

// emath's `normalized`: a zero vector stays zero.
fn normalized(v: vec2<f32>) -> vec2<f32> {
    let len = length(v);
    if len <= 0.0 {
        return v;
    }
    return v / len;
}

// The normals a join gives the piece arriving (xy) and the piece leaving (zw), and whether the corner was cut.
struct Join {
    n: vec4<f32>,
    cut: bool,
};

fn join(n0: vec2<f32>, n1: vec2<f32>) -> Join {
    let normal = (n0 + n1) / 2.0;
    let length_sq = dot(normal, normal);
    var j: Join;
    if length_sq < 0.5 {
        let centre = normalized(normal);
        let n0c = (n0 + centre) / 2.0;
        let n1c = (n1 + centre) / 2.0;
        j.n = vec4<f32>(n0c / dot(n0c, n0c), n1c / dot(n1c, n1c));
        j.cut = true;
    } else {
        j.n = vec4<f32>(normal / length_sq, normal / length_sq);
        j.cut = false;
    }
    return j;
}

// Vertex `vi` of piece `k` through the points `a` (column k - 1), `b`, `c` and `d` (column k + 2) of `n` columns.
fn edge(vi: u32, k: u32, n: u32, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>) -> EdgeOut {
    let first = k == 0u;
    let last = k + 2u == n;
    let along = normalized(c - b);
    let nb = rot90(along);
    // the normals at b: arriving from a, leaving towards c; at c: arriving from b, leaving towards d
    var jb = Join(vec4<f32>(nb, nb), false);
    if !first {
        jb = join(rot90(normalized(b - a)), nb);
    }
    var jc = Join(vec4<f32>(nb, nb), false);
    if !last {
        jc = join(nb, rot90(normalized(d - c)));
    }
    let ns = jb.n.zw;
    let ne = jc.n.xy;
    // the outer vertices of the ends are pushed a feathering past them
    var back = vec2<f32>(0.0);
    if first {
        back = -along;
    }
    var on = vec2<f32>(0.0);
    if last {
        on = along;
    }
    let s_plus = b + ns + back;
    let s_minus = b - ns + back;
    let e_plus = c + ne + on;
    let e_minus = c - ne + on;
    // eight triangles: the start's fade, the wedge of a cut corner at b on either side, the piece's two sides of two
    // triangles each, the end's fade
    var pts = array<vec2<f32>, 24>(
        s_plus, b, s_minus,
        b + jb.n.xy, b, b + ns,
        b - jb.n.xy, b, b - ns,
        s_plus, b, e_plus,
        b, e_plus, c,
        b, s_minus, c,
        s_minus, c, e_minus,
        e_plus, c, e_minus,
    );
    var ts = array<f32, 24>(0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0);
    let tri = vi / 3u;
    let used = (tri == 0u && first) || ((tri == 1u || tri == 2u) && jb.cut && !first) || (tri >= 3u && tri <= 6u) || (tri == 7u && last);
    var o: EdgeOut;
    if used {
        o.pos = ndc(pts[vi]);
        o.t = ts[vi];
    } else {
        o.pos = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        o.t = 0.0;
    }
    return o;
}

fn edge_point(v: f32, c: vec4<f32>) -> vec2<f32> {
    return env.place.xy + vec2<f32>(c.x, across(v));
}

// A piece of the line along the band's highest values.
@vertex
fn vs_edge_max(
    @builtin(vertex_index) vi: u32,
    @builtin(instance_index) k: u32,
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) c: vec4<f32>,
    @location(3) d: vec4<f32>,
) -> EdgeOut {
    let n = bitcast<u32>(env.widths.w);
    return edge(vi, k, n, edge_point(a.z, a), edge_point(b.z, b), edge_point(c.z, c), edge_point(d.z, d));
}

// A piece of the line along the band's lowest values.
@vertex
fn vs_edge_min(
    @builtin(vertex_index) vi: u32,
    @builtin(instance_index) k: u32,
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) c: vec4<f32>,
    @location(3) d: vec4<f32>,
) -> EdgeOut {
    let n = bitcast<u32>(env.widths.w);
    return edge(vi, k, n, edge_point(a.y, a), edge_point(b.y, b), edge_point(c.y, c), edge_point(d.y, d));
}

@fragment
fn fs_edge(i: EdgeOut) -> @location(0) vec4<f32> {
    let y = i.pos.y;
    if y < env.place.y + env.place.z || y > env.place.y + env.place.w || i.t <= 0.0 {
        discard;
    }
    return unpack(env.colours.z) * i.t;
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
