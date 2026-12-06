//! The space's atmosphere, drawn on the GPU beneath the painted orbs.
//!
//! - Each session and memory glows as a soft cloud, and clouds that come
//!   close run together.
//! - A sparse field of faint stars sits behind them and shifts at three
//!   depths as the person pans.
//! - Over a base, the sky darkens toward its edges, so the middle, where
//!   the person sits, reads brightest.
//! - The memory being read becomes a lit orb whose surface flows between
//!   the colours of how it felt.
//!
//! The space fills a [`Sky`] each frame, and the effect registered for
//! [`EFFECT`] reads it when the renderer reaches the slot.
use rndr_core::World;
use rndr_render::{EffectContext, GpuEffect, GpuEffects, wgpu};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The atmosphere's `EffectSlot` id.
pub(super) const EFFECT: u64 = 0x5052_4154;
/// The rail avatar's orb: the same shader, with only an orb.
pub(super) const AVATAR: u64 = 0x5052_4156;
/// Clouds drawn at once; the largest win.
pub(super) const MAX: usize = 128;
/// Vec4s ahead of the clouds: rect, frame, view, info, orb, five hues,
/// base.
const HEAD: usize = 11;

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
        effects.insert(
            id,
            Effect {
                sky: shared.clone(),
                pipes: HashMap::new(),
            },
        );
    }
    shared
}

/// The uniform block: `rect` and `size` in target pixels.
pub(super) fn pack(sky: &Sky, rect: [f32; 4], size: [u32; 2], scale: f32) -> Vec<f32> {
    let mut v = vec![0f32; (HEAD + MAX * 2) * 4];
    let mut put = |i: usize, x: [f32; 4]| v[i * 4..i * 4 + 4].copy_from_slice(&x);
    put(0, rect);
    put(1, [size[0] as f32, size[1] as f32, scale, sky.time]);
    put(
        2,
        [
            sky.pan[0],
            sky.pan[1],
            f32::from(u8::from(sky.stars)),
            f32::from(u8::from(sky.light)),
        ],
    );
    let count = sky.blobs.len().min(MAX);
    put(
        3,
        [
            count as f32,
            f32::from(u8::from(sky.orb.is_some())),
            f32::from(u8::from(sky.fit)),
            sky.radius,
        ],
    );
    if let Some(orb) = sky.orb {
        put(4, [orb.at[0], orb.at[1], orb.r, 0.]);
        for (k, h) in orb.hues.iter().enumerate() {
            put(5 + k, *h);
        }
    }
    if let Some([r, g, b]) = sky.base {
        put(10, [r, g, b, 1.]);
    }
    for (i, b) in sky.blobs.iter().take(MAX).enumerate() {
        put(HEAD + i * 2, [b.at[0], b.at[1], b.r, b.weight]);
        put(HEAD + i * 2 + 1, [b.color[0], b.color[1], b.color[2], 0.]);
    }
    v
}

const SHADER: &str = r#"
struct U {
    rect: vec4<f32>,
    frame: vec4<f32>,
    view: vec4<f32>,
    info: vec4<f32>,
    orb: vec4<f32>,
    hues: array<vec4<f32>, 5>,
    base: vec4<f32>,
    blobs: array<vec4<f32>, 256>,
}
@group(0) @binding(0) var<uniform> u: U;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let ndc = (u.rect.xy + corner * u.rect.zw) / u.frame.xy * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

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
        let q = (p - u.view.xy * (0.05 + depth * 0.07)) / cell + vec2<f32>(depth * 17.0, depth * 5.3);
        let h = hash2(floor(q));
        let d = length(fract(q) - (0.15 + 0.7 * h)) * cell;
        let shown = step(0.72, fract(h.x * 7.31 + h.y * 3.17));
        let twinkle = 0.65 + 0.35 * sin(u.frame.w * (0.5 + h.y * 1.3) + h.x * 6.2831);
        let size = 0.7 + depth * 0.45;
        s += shown * smoothstep(size + 1.0, 0.0, d) * (0.16 + 0.3 * h.y) * twinkle;
    }
    return s;
}

fn arc(a: f32, b: f32) -> f32 {
    let d = a - b;
    return abs(atan2(sin(d), cos(d)));
}

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let scale = u.frame.z;
    let p = (frag.xy - u.rect.xy) / scale;
    let light = u.view.w > 0.5;
    let size = u.rect.zw / scale;
    // 0 in the middle of the slot, 1 out at its corners.
    let edge = smoothstep(0.2, 1.0, length(p - size * 0.5) / (length(size) * 0.5));

    // Clouds: every blob adds to one field, so near ones merge.
    var field = 0.0;
    var tint = vec3<f32>(0.0);
    let n = i32(u.info.x);
    for (var i = 0; i < n; i++) {
        let b = u.blobs[i * 2];
        let d = p - b.xy;
        let dd = dot(d, d) / (b.z * b.z);
        if (dd > 9.0) {
            continue;
        }
        let k = b.w * exp(-dd * 1.6);
        field += k;
        tint += u.blobs[i * 2 + 1].rgb * k;
    }
    let colour = tint / max(field, 0.0001);
    let body = smoothstep(0.3, 1.2, field);
    let haze = 1.0 - exp(-field * 0.9);
    var cloud = clamp(body * 0.3 + haze * 0.32, 0.0, 0.7);
    if (light) {
        cloud = cloud * 0.55;
    }
    var out = vec4<f32>(colour * cloud, cloud);
    if (!light && u.view.z > 0.5) {
        let star = stars(p) * (1.0 - cloud) * (1.0 - 0.75 * edge);
        out = vec4<f32>(out.rgb + vec3<f32>(0.9, 0.93, 1.0) * star, max(out.a, star));
    }

    // The memory being read: a lit orb, its colours flowing slowly round.
    if (u.info.y > 0.5) {
        var centre = u.orb.xy;
        var radius = u.orb.z;
        if (u.info.z > 0.5) {
            centre = size * 0.5;
            radius = min(size.x, size.y) * 0.5 - 1.5;
        }
        let o = (p - centre) / radius;
        let r = length(o);
        var mean = vec3<f32>(0.0);
        var total = 0.0;
        for (var k = 0; k < 5; k++) {
            mean += u.hues[k].rgb * (u.hues[k].w + 0.05);
            total += u.hues[k].w + 0.05;
        }
        mean = mean / total;
        if (r < 1.0) {
            let z = sqrt(1.0 - r * r);
            let normal = vec3<f32>(o, z);
            let a = atan2(normal.y, normal.x) + normal.z * 1.4 + u.frame.w * 0.12;
            var c = vec3<f32>(0.0);
            var sum = 0.0;
            for (var k = 0; k < 5; k++) {
                let centre = f32(k) * 1.2566 - 1.5708;
                let d = arc(a, centre);
                let w = (u.hues[k].w + 0.05) * exp(-d * d * 1.6);
                c += u.hues[k].rgb * w;
                sum += w;
            }
            c = c / max(sum, 0.0001);
            let lamp = max(dot(normal, normalize(vec3<f32>(-0.45, -0.55, 0.75))), 0.0);
            let rim = pow(1.0 - z, 2.2);
            c = c * (0.35 + 0.6 * lamp) + vec3<f32>(1.0) * pow(lamp, 32.0) * 0.3 + mean * rim * 0.35;
            let edge = clamp((1.0 - r) * radius * scale / 1.5, 0.0, 1.0);
            out = mix(out, vec4<f32>(c, 1.0), edge);
        } else if (u.info.z < 0.5) {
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
    out = out + vec4<f32>(u.base.rgb * shade, u.base.a) * (1.0 - out.a);
    // Clipped to the slot's rounded corners.
    let corner = min(u.info.w, min(size.x, size.y) * 0.5);
    if (corner > 0.0) {
        let q = abs(p - size * 0.5) - (size * 0.5 - corner);
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - corner;
        out = out * clamp(0.5 - d * scale, 0.0, 1.0);
    }
    return out;
}
"#;

/// One sRGB channel, linear.
fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

struct Effect {
    sky: Shared,
    pipes: HashMap<(wgpu::TextureFormat, u32), (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
}

impl GpuEffect for Effect {
    fn draw(&mut self, cx: &mut EffectContext<'_>) {
        let site = cx.site;
        let mut sky = self.sky.get();
        // The base is a theme colour; an sRGB target wants it linear.
        if site.format.is_srgb()
            && let Some(base) = sky.base.as_mut()
        {
            *base = base.map(linear);
        }
        let device = cx.device;
        let (pipe, layout) = self
            .pipes
            .entry((site.format, site.samples))
            .or_insert_with(|| pipeline(device, site.format, site.samples))
            .clone();
        let values = pack(&sky, site.rect, site.size, site.scale);
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let uniform = cx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("profile-atmosphere"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        cx.write_buffer(&uniform, 0, &bytes);
        let bind = cx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let mut pass = cx.begin_pass();
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..4, 0..1);
    }
}

fn pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    samples: u32,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("profile-atmosphere"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("profile-atmosphere"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    (pipe, layout)
}
