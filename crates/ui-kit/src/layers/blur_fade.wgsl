// Unified offscreen rasterizer, 4-tap Kawase downsample, bilinear-paired separable Gaussian blur,
// and premultiplied-alpha screen composite for Apple-style fade-in/fade-out optical blur.

// ---------- 1. Offscreen egui mesh rasterizer ----------

struct RasterUniforms {
    origin_pt: vec2<f32>,
    size_pt: vec2<f32>,
};

@group(0) @binding(0) var<uniform> r_raster: RasterUniforms;
@group(1) @binding(0) var r_tex: texture_2d<f32>;
@group(1) @binding(1) var r_sampler: sampler;

struct RasterOut {
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @builtin(position) pos: vec4<f32>,
};

fn unpack_color(c: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(c & 255u),
        f32((c >> 8u) & 255u),
        f32((c >> 16u) & 255u),
        f32((c >> 24u) & 255u),
    ) / 255.0;
}

@vertex
fn vs_raster(
    @location(0) a_pos: vec2<f32>,
    @location(1) a_uv: vec2<f32>,
    @location(2) a_color: u32,
) -> RasterOut {
    var out: RasterOut;
    let rel = (a_pos - r_raster.origin_pt) / max(r_raster.size_pt, vec2<f32>(1e-4));
    out.pos = vec4<f32>(rel.x * 2.0 - 1.0, 1.0 - rel.y * 2.0, 0.0, 1.0);
    out.uv = a_uv;
    out.color = unpack_color(a_color);
    return out;
}

@fragment
fn fs_raster(in: RasterOut) -> @location(0) vec4<f32> {
    return in.color * textureSample(r_tex, r_sampler, in.uv);
}

// ---------- 2. Downsample & separable Gaussian blur ----------

struct BlurUniforms {
    region_min: vec2<f32>,
    region_size: vec2<f32>,
    clamp_min: vec2<f32>,
    clamp_max: vec2<f32>,
    step_uv: vec2<f32>,
    tap_count: u32,
    _pad: u32,
    // taps[0] = (0.0, center_weight), taps[k] = (bilinear_offset_texels, pair_weight)
    taps: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> r_blur: BlurUniforms;

struct QuadOut {
    @location(0) uv: vec2<f32>,
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_quad(@builtin(vertex_index) idx: u32) -> QuadOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let uv = corners[idx];
    var out: QuadOut;
    out.uv = uv;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_downsample(in: QuadOut) -> @location(0) vec4<f32> {
    let base = r_blur.region_min + in.uv * r_blur.region_size;
    let d = r_blur.step_uv;
    var acc = textureSample(r_tex, r_sampler, clamp(base + vec2<f32>(-d.x, -d.y), r_blur.clamp_min, r_blur.clamp_max));
    acc += textureSample(r_tex, r_sampler, clamp(base + vec2<f32>( d.x, -d.y), r_blur.clamp_min, r_blur.clamp_max));
    acc += textureSample(r_tex, r_sampler, clamp(base + vec2<f32>(-d.x,  d.y), r_blur.clamp_min, r_blur.clamp_max));
    acc += textureSample(r_tex, r_sampler, clamp(base + vec2<f32>( d.x,  d.y), r_blur.clamp_min, r_blur.clamp_max));
    return acc * 0.25;
}

@fragment
fn fs_blur(in: QuadOut) -> @location(0) vec4<f32> {
    let base = r_blur.region_min + in.uv * r_blur.region_size;
    var acc = textureSample(r_tex, r_sampler, clamp(base, r_blur.clamp_min, r_blur.clamp_max)) * r_blur.taps[0].y;
    let tap_count = min(r_blur.tap_count, 8u);
    for (var i: u32 = 1u; i < tap_count; i = i + 1u) {
        let off = r_blur.step_uv * r_blur.taps[i].x;
        let w = r_blur.taps[i].y;
        acc += textureSample(r_tex, r_sampler, clamp(base + off, r_blur.clamp_min, r_blur.clamp_max)) * w;
        acc += textureSample(r_tex, r_sampler, clamp(base - off, r_blur.clamp_min, r_blur.clamp_max)) * w;
    }
    return acc;
}

// ---------- 3. Premultiplied screen composite ----------

struct CompositeUniforms {
    quad_min_pt: vec2<f32>,
    quad_max_pt: vec2<f32>,
    uv_min: vec2<f32>,
    uv_max: vec2<f32>,
    screen_size_pt: vec2<f32>,
    opacity: f32,
    is_srgb: u32,
};

@group(0) @binding(0) var<uniform> r_comp: CompositeUniforms;

fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

@vertex
fn vs_composite(@builtin(vertex_index) idx: u32) -> QuadOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let t = corners[idx];
    let pt = mix(r_comp.quad_min_pt, r_comp.quad_max_pt, t);
    var out: QuadOut;
    out.uv = mix(r_comp.uv_min, r_comp.uv_max, t);
    let screen = max(r_comp.screen_size_pt, vec2<f32>(1e-4));
    out.pos = vec4<f32>(
        2.0 * pt.x / screen.x - 1.0,
        1.0 - 2.0 * pt.y / screen.y,
        0.0,
        1.0,
    );
    return out;
}

@fragment
fn fs_composite(in: QuadOut) -> @location(0) vec4<f32> {
    var c = textureSample(r_tex, r_sampler, in.uv) * r_comp.opacity;
    if r_comp.is_srgb != 0u && c.a > 1e-5 {
        let unpremul = clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0));
        c = vec4<f32>(linear_from_gamma_rgb(unpremul) * c.a, c.a);
    }
    return c;
}
