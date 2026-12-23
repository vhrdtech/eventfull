// A screen's glass (TL-361) over what is drawn on it: darker towards the corners, which are round. Prepended with
// ve_gpu's COMMON_WGSL.

struct Glass {
    // the screen's corner in the target and its size, whole pixels
    origin_px: vec2<f32>,
    size_px: vec2<f32>,
    // the colour outside the corners, gamma, opaque
    edge: vec4<f32>,
    // the corners' radius, pixels, and the part of the light they lose
    corner_px: f32,
    shade: f32,
    unused: vec2<f32>,
};
@group(1) @binding(0) var<uniform> glass: Glass;

struct Shown {
    @builtin(position) pos: vec4<f32>,
    // pixels from the screen's middle
    @location(0) at: vec2<f32>,
};

@vertex
fn vs_glass(@builtin(vertex_index) i: u32) -> Shown {
    let at = corner(i) * glass.size_px;
    var out: Shown;
    out.at = at - glass.size_px * 0.5;
    out.pos = ndc(glass.origin_px + at);
    return out;
}

@fragment
fn fs_glass(in: Shown) -> @location(0) vec4<f32> {
    let half = glass.size_px * 0.5;
    // 0 in the middle, 1 in a corner
    let out2 = dot(in.at / half, in.at / half) * 0.5;
    let dark = glass.shade * out2 * sqrt(out2);
    let q = abs(in.at) - half + glass.corner_px;
    let away = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - glass.corner_px;
    let beyond = select(0.0, clamp(away + 0.5, 0.0, 1.0), glass.corner_px > 0.0 && min(q.x, q.y) > 0.0);
    return output(vec4<f32>(glass.edge.rgb * beyond, mix(dark, 1.0, beyond)));
}
