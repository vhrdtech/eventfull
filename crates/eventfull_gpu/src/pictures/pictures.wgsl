// A picture from its YUV planes, or its gray or RGBA texture: each draw a rect in points with the part of the picture it shows, the planes
// sampled bilinearly and turned into RGB by the picture's matrix and range. Prepended with ve_gpu's COMMON_WGSL.

struct Conversion {
    // rows of the matrix from (Y, Cb, Cr) to R, G and B; r.w is the chroma's zero (128 / 255)
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
    // x: the layout: 0 three planes, 1 NV12 (U and V share one plane), 2 gray, 3 RGBA; y: luma offset; z: luma scale;
    // w: chroma scale
    form: vec4<f32>,
};
@group(1) @binding(0) var<uniform> conv: Conversion;
@group(1) @binding(1) var plane_y: texture_2d<f32>;
// U, or U and V interleaved for NV12; gray and RGBA bind their texture here again
@group(1) @binding(2) var plane_u: texture_2d<f32>;
// V; NV12 binds its chroma plane here again, gray and RGBA their texture
@group(1) @binding(3) var plane_v: texture_2d<f32>;
@group(1) @binding(4) var bilinear: sampler;

struct Draw {
    // left, top, right, bottom in points
    @location(0) rect: vec4<f32>,
    // the picture's part: u0, v0, u1, v1
    @location(1) uv: vec4<f32>,
};

struct Varyings {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32, d: Draw) -> Varyings {
    let k = corner(i);
    var out: Varyings;
    out.pos = ndc(mix(d.rect.xy, d.rect.zw, k) * screen.pixels_per_point);
    out.uv = mix(d.uv.xy, d.uv.zw, k);
    return out;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let y = textureSample(plane_y, bilinear, in.uv);
    if conv.form.x > 2.5 {
        // RGBA, straight alpha in the texture, premultiplied for the blend
        return output(vec4<f32>(y.rgb * y.a, y.a));
    }
    if conv.form.x > 1.5 {
        return output(vec4<f32>(y.rrr, 1.0));
    }
    let u = textureSample(plane_u, bilinear, in.uv);
    let v = textureSample(plane_v, bilinear, in.uv).r;
    let nv12 = conv.form.x > 0.5;
    let cr = select(v, u.g, nv12);
    let ycc = vec3<f32>((y.r - conv.form.y) * conv.form.z, (u.r - conv.r.w) * conv.form.w, (cr - conv.r.w) * conv.form.w);
    let rgb = clamp(vec3<f32>(dot(conv.r.xyz, ycc), dot(conv.g.xyz, ycc), dot(conv.b.xyz, ycc)), vec3<f32>(0.0), vec3<f32>(1.0));
    return output(vec4<f32>(rgb, 1.0));
}
