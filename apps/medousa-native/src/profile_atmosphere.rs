//! The space's atmosphere, drawn on the GPU beneath the painted orbs.
//!
//! - Each session and memory glows as a soft cloud, and clouds that come
//!   close run together.
//! - A sparse field of faint stars sits behind them and shifts at three
//!   depths as the person pans, and farther back still, a faint nebula in
//!   the mix of how memories felt.
//! - Over a base, the sky darkens toward its edges, so the middle, where
//!   the person sits, reads brightest.
//! - The memory being read becomes a lit orb whose surface flows between
//!   the colours of how it felt.
//!
//! The space fills a [`Sky`] each frame, and the effect registered for
//! [`EFFECT`] reads it when the renderer reaches the slot.
use rndr_core::{Color, World};
use rndr_render::{GpuEffects, Inputs, ShaderEffect, Values};
use std::sync::{Arc, Mutex};

/// The atmosphere's `EffectSlot` id.
pub(super) const EFFECT: u64 = 0x5052_4154;
/// The rail avatar's orb: the same shader, with only an orb.
pub(super) const AVATAR: u64 = 0x5052_4156;
/// Clouds drawn at once; the largest win.
pub(super) const MAX: usize = 128;

/// One cloud, in view points from the slot's top-left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Blob {
    pub at: [f32; 2],
    pub r: f32,
    /// How much it adds to the clouds around it.
    pub weight: f32,
    pub color: [f32; 3],
}

/// The memory being read, as an orb.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Orb {
    pub at: [f32; 2],
    pub r: f32,
    /// Each part of its posture's colour, and how strong that part was.
    pub hues: [[f32; 4]; 5],
}

/// What the atmosphere draws next.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sky {
    pub blobs: Vec<Blob>,
    /// The camera's pan, which the stars follow at their depths.
    pub pan: [f32; 2],
    /// Seconds of drift: the stars twinkle by it, and hold when it does.
    pub time: f32,
    /// A light appearance: clouds are paler and there are no stars.
    pub light: bool,
    /// Draw stars, in a dark appearance.
    pub stars: bool,
    pub orb: Option<Orb>,
    /// The orb fills the slot, whatever size it is laid out at; `orb`'s own
    /// place and size are then ignored.
    pub fit: bool,
    /// An opaque colour the sky is painted on, so nothing behind the slot
    /// shows through; none leaves it clear.
    pub base: Option<[f32; 3]>,
    /// The slot's corner radius in points: the sky is clipped to it.
    pub radius: f32,
    /// A faint nebula far behind the stars: its colour, and how strong it
    /// is, 0 to 1. None draws no nebula.
    pub nebula: Option<[f32; 4]>,
}

/// The sky the space writes and the effect reads.
#[derive(Clone, Default)]
pub(super) struct Shared(pub Arc<Mutex<Sky>>);

impl Shared {
    pub(super) fn set(&self, sky: Sky) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = sky;
    }
    pub(super) fn get(&self) -> Sky {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Registers the effect and returns the sky it reads.
pub(super) fn install(w: &mut World, id: u64) -> Shared {
    let shared = Shared::default();
    if w.resource::<GpuEffects>().is_none() {
        w.insert_resource(GpuEffects::new());
    }
    if let Some(effects) = w.resource_mut::<GpuEffects>() {
        let sky = shared.clone();
        effects.insert(
            id,
            ShaderEffect::new("profile-atmosphere", inputs(), SHADER, move |_, values| {
                fill(&sky.get(), values)
            }),
        );
    }
    shared
}

/// What the shader reads besides its slot.
pub(super) fn inputs() -> Inputs {
    Inputs::new()
        // Seconds of drift.
        .f32("time")
        .vec2("pan")
        .f32("stars")
        .f32("light")
        .f32("count")
        .f32("has_orb")
        .f32("fit")
        .f32("radius")
        // Where the orb is and how big: x, y, r.
        .vec4("orb")
        // Each part's colour, and how strong it was.
        .vec4s("hues", 5)
        // Its alpha is 0 with no base.
        .color("base")
        // Its alpha is how strong the nebula is, 0 with none.
        .color("nebula")
        // Each cloud as where it is, its radius and weight, then its colour.
        .vec4s("blobs", (MAX * 2) as u32)
}

/// This frame's `values` from `sky`.
pub(super) fn fill(sky: &Sky, values: &mut Values) {
    values.set("time", sky.time);
    values.set("pan", sky.pan);
    values.set("stars", sky.stars);
    values.set("light", sky.light);
    let count = sky.blobs.len().min(MAX);
    values.set("count", count as f32);
    values.set("has_orb", sky.orb.is_some());
    values.set("fit", sky.fit);
    values.set("radius", sky.radius);
    if let Some(orb) = sky.orb {
        values.set("orb", [orb.at[0], orb.at[1], orb.r, 0.]);
        for (k, h) in orb.hues.iter().enumerate() {
            values.set_at("hues", k, *h);
        }
    }
    if let Some([r, g, b]) = sky.base {
        values.set("base", Color::rgb(r, g, b));
    }
    if let Some([r, g, b, a]) = sky.nebula {
        values.set("nebula", Color::rgba(r, g, b, a));
    }
    for (i, b) in sky.blobs.iter().take(MAX).enumerate() {
        values.set_at("blobs", i * 2, [b.at[0], b.at[1], b.r, b.weight]);
        values.set_at("blobs", i * 2 + 1, [b.color[0], b.color[1], b.color[2], 0.]);
    }
}

const SHADER: &str = r#"
fn hash2(p: vec2<f32>) -> vec2<f32> {
    let q = vec2<f32>(dot(p, vec2<f32>(127.1, 311.7)), dot(p, vec2<f32>(269.5, 183.3)));
    return fract(sin(q) * 43758.5453);
}

// Three depths of stars; nearer ones are larger and follow the pan more.
fn stars(p: vec2<f32>) -> f32 {
    var s = 0.0;
    for (var layer = 0; layer < 3; layer++) {
        let depth = f32(layer);
        let cell = 52.0 + depth * 40.0;
        let q = (p - inputs.pan * (0.05 + depth * 0.07)) / cell + vec2<f32>(depth * 17.0, depth * 5.3);
        let h = hash2(floor(q));
        let d = length(fract(q) - (0.15 + 0.7 * h)) * cell;
        let shown = step(0.72, fract(h.x * 7.31 + h.y * 3.17));
        let twinkle = 0.65 + 0.35 * sin(inputs.time * (0.5 + h.y * 1.3) + h.x * 6.2831);
        let size = 0.7 + depth * 0.45;
        s += shown * smoothstep(size + 1.0, 0.0, d) * (0.16 + 0.3 * h.y) * twinkle;
    }
    return s;
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i).x;
    let b = hash2(i + vec2<f32>(1.0, 0.0)).x;
    let c = hash2(i + vec2<f32>(0.0, 1.0)).x;
    let d = hash2(i + vec2<f32>(1.0, 1.0)).x;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    var v = 0.0;
    var a = 0.5;
    var q = p;
    for (var k = 0; k < 5; k++) {
        v += a * noise(q);
        q = q * 2.03 + vec2<f32>(1.7, 9.2);
        a *= 0.5;
    }
    return v;
}

// Wisps of nebula, farther back than the farthest stars, so they barely
// follow the pan, and folding over slowly as time drifts.
fn nebula(p: vec2<f32>) -> f32 {
    let q = (p - inputs.pan * 0.02) / 340.0;
    let warp = vec2<f32>(fbm(q + vec2<f32>(0.0, inputs.time * 0.008)), fbm(q + vec2<f32>(5.2, 1.3)));
    return pow(smoothstep(0.42, 1.0, fbm(q + warp * 1.5)), 1.4);
}

fn arc(a: f32, b: f32) -> f32 {
    let d = a - b;
    return abs(atan2(sin(d), cos(d)));
}

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let scale = site.scale;
    let p = (frag.xy - site.rect.xy) / scale;
    let light = inputs.light > 0.5;
    let size = site.rect.zw / scale;
    // 0 in the middle of the slot, 1 out at its corners.
    let edge = smoothstep(0.2, 1.0, length(p - size * 0.5) / (length(size) * 0.5));

    // Clouds: every blob adds to one field, so near ones merge.
    var field = 0.0;
    var tint = vec3<f32>(0.0);
    let n = i32(inputs.count);
    for (var i = 0; i < n; i++) {
        let b = inputs.blobs[i * 2];
        let d = p - b.xy;
        let dd = dot(d, d) / (b.z * b.z);
        if (dd > 9.0) {
            continue;
        }
        let k = b.w * exp(-dd * 1.6);
        field += k;
        tint += inputs.blobs[i * 2 + 1].rgb * k;
    }
    let colour = tint / max(field, 0.0001);
    let body = smoothstep(0.3, 1.2, field);
    let haze = 1.0 - exp(-field * 0.9);
    var cloud = clamp(body * 0.3 + haze * 0.32, 0.0, 0.7);
    if (light) {
        cloud = cloud * 0.55;
    }
    var out = vec4<f32>(colour * cloud, cloud);
    if (inputs.nebula.a > 0.0) {
        let mist = nebula(p) * inputs.nebula.a * (1.0 - 0.6 * edge) * select(0.1, 0.04, light);
        out = out + vec4<f32>(inputs.nebula.rgb * mist, mist) * (1.0 - out.a);
    }
    if (!light && inputs.stars > 0.5) {
        let star = stars(p) * (1.0 - cloud) * (1.0 - 0.75 * edge);
        out = vec4<f32>(out.rgb + vec3<f32>(0.9, 0.93, 1.0) * star, max(out.a, star));
    }

    // The memory being read: a lit orb, its colours flowing slowly round.
    if (inputs.has_orb > 0.5) {
        var centre = inputs.orb.xy;
        var radius = inputs.orb.z;
        if (inputs.fit > 0.5) {
            centre = size * 0.5;
            radius = min(size.x, size.y) * 0.5 - 1.5;
        }
        let o = (p - centre) / radius;
        let r = length(o);
        var mean = vec3<f32>(0.0);
        var total = 0.0;
        for (var k = 0; k < 5; k++) {
            mean += inputs.hues[k].rgb * (inputs.hues[k].w + 0.05);
            total += inputs.hues[k].w + 0.05;
        }
        mean = mean / total;
        if (r < 1.0) {
            let z = sqrt(1.0 - r * r);
            let normal = vec3<f32>(o, z);
            let a = atan2(normal.y, normal.x) + normal.z * 1.4 + inputs.time * 0.12;
            var c = vec3<f32>(0.0);
            var sum = 0.0;
            for (var k = 0; k < 5; k++) {
                let centre = f32(k) * 1.2566 - 1.5708;
                let d = arc(a, centre);
                let w = (inputs.hues[k].w + 0.05) * exp(-d * d * 1.6);
                c += inputs.hues[k].rgb * w;
                sum += w;
            }
            c = c / max(sum, 0.0001);
            let lamp = max(dot(normal, normalize(vec3<f32>(-0.45, -0.55, 0.75))), 0.0);
            let rim = pow(1.0 - z, 2.2);
            c = c * (0.35 + 0.6 * lamp) + vec3<f32>(1.0) * pow(lamp, 32.0) * 0.3 + mean * rim * 0.35;
            let edge = clamp((1.0 - r) * radius * scale / 1.5, 0.0, 1.0);
            out = mix(out, vec4<f32>(c, 1.0), edge);
        } else if (inputs.fit < 0.5) {
            // A fitted orb has no room round it to glow into.
            let glow = exp(-(r - 1.0) * 6.0) * 0.32;
            out = vec4<f32>(out.rgb + mean * glow, max(out.a, glow));
        }
    }

    // Over its own base, nothing behind the slot shows through. The base
    // falls off toward the edges: deeply at night, barely by day.
    var shade = mix(1.0, 0.95, edge);
    if (!light) {
        shade = mix(1.1, 0.45, edge);
    }
    // A grain finer than a step of the target, so the falloff doesn't band.
    let grain = hash2(frag.xy).x - 0.5;
    shade = shade * (1.0 + grain * select(0.04, 0.012, light));
    out = out + vec4<f32>(inputs.base.rgb * shade, inputs.base.a) * (1.0 - out.a);
    // Clipped to the slot's rounded corners.
    let corner = min(inputs.radius, min(size.x, size.y) * 0.5);
    if (corner > 0.0) {
        let q = abs(p - size * 0.5) - (size * 0.5 - corner);
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - corner;
        out = out * clamp(0.5 - d * scale, 0.0, 1.0);
    }
    return out;
}
"#;
