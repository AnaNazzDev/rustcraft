struct Cam {
    vp: mat4x4<f32>,
    eye: vec4<f32>,
    fog_color: vec4<f32>,
    // x = début du brouillard, y = fin
    fog: vec4<f32>,
};
@group(0) @binding(0) var<uniform> cam: Cam;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) dist: f32,
};

@vertex
fn vs_world(v: VIn) -> VOut {
    var o: VOut;
    o.pos = cam.vp * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    o.color = v.color;
    let d = v.pos - cam.eye.xyz;
    o.dist = length(vec2<f32>(d.x, d.z));
    return o;
}

fn fogged(c: vec3<f32>, dist: f32) -> vec3<f32> {
    let f = clamp((dist - cam.fog.x) / max(cam.fog.y - cam.fog.x, 0.001), 0.0, 1.0);
    return mix(c, cam.fog_color.rgb, f);
}

@fragment
fn fs_solid(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    if (t.a < 0.1) {
        discard;
    }
    let c = t.rgb * i.color.rgb;
    return vec4<f32>(fogged(c, i.dist), 1.0);
}

@fragment
fn fs_translucent(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    if (t.a < 0.01) {
        discard;
    }
    let c = t.rgb * i.color.rgb;
    return vec4<f32>(fogged(c, i.dist), t.a);
}

// ---- Interface 2D ----
struct Screen {
    size: vec4<f32>,
};
@group(0) @binding(0) var<uniform> screen: Screen;

struct UIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_ui(v: UIn) -> VOut {
    var o: VOut;
    o.pos = vec4<f32>(v.pos.x / screen.size.x * 2.0 - 1.0, 1.0 - v.pos.y / screen.size.y * 2.0, 0.0, 1.0);
    o.uv = v.uv;
    o.color = v.color;
    o.dist = 0.0;
    return o;
}

@fragment
fn fs_ui(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    return t * i.color;
}
