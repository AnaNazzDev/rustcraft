struct Cam {
    vp: mat4x4<f32>,
    eye: vec4<f32>,
    fog_color: vec4<f32>,
    // x = début du brouillard, y = fin, z = lumière du ciel (jour 1, nuit ~0.2)
    fog: vec4<f32>,
};
@group(0) @binding(0) var<uniform> cam: Cam;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) light: vec4<f32>,
};
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) dist: f32,
    @location(3) light: vec2<f32>,
};

// Table de lumière du jeu (lightmap) : courbe l/(4-3l), lumière des blocs chaude, luminosité « 50 % ».
fn bright(l: f32) -> f32 {
    return l / (4.0 - 3.0 * l);
}
fn lightmap(l: vec2<f32>) -> vec3<f32> {
    let s = bright(l.x) * cam.fog.z;
    let b = bright(l.y) * 1.5;
    let bc = vec3<f32>(b, b * ((b * 0.6 + 0.4) * 0.6 + 0.4), b * (b * b * 0.6 + 0.4));
    var c = bc + vec3<f32>(s);
    c = mix(c, vec3<f32>(0.75), 0.04);
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let g = vec3<f32>(1.0) - c;
    c = mix(c, vec3<f32>(1.0) - g * g * g * g, 0.5);
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn vs_world(v: VIn) -> VOut {
    var o: VOut;
    o.pos = cam.vp * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    o.color = v.color;
    o.light = v.light.xy;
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
    let c = t.rgb * i.color.rgb * lightmap(i.light);
    return vec4<f32>(fogged(c, i.dist), 1.0);
}

@fragment
fn fs_translucent(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    if (t.a < 0.01) {
        discard;
    }
    let c = t.rgb * i.color.rgb * lightmap(i.light);
    return vec4<f32>(fogged(c, i.dist), t.a * i.color.a);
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

// Soleil et lune : textures sur fond noir, ajoutées au ciel (mélange additif), sans brouillard.
@fragment
fn fs_sky(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    return vec4<f32>(t.rgb * i.color.rgb * i.color.a, 1.0);
}
