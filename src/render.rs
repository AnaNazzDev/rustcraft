//! Rendu wgpu : sections du monde (opaque + translucide) puis interface 2D.

use crate::mesh::{MeshData, Vertex};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CamUniform {
    vp: [[f32; 4]; 4],
    eye: [f32; 4],
    fog_color: [f32; 4],
    fog: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

struct LayerGpu {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    count: u32,
}

struct SectionGpu {
    solid: Option<LayerGpu>,
    translucent: Option<LayerGpu>,
}

pub struct Camera {
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_deg: f32,
    pub far: f32,
}

impl Camera {
    pub fn forward(&self) -> Vec3 {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        Vec3::new(-y.sin() * p.cos(), -p.sin(), y.cos() * p.cos())
    }
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let proj = Mat4::perspective_rh(self.fov_deg.to_radians(), aspect, 0.05, self.far);
        let view = Mat4::look_to_rh(self.eye, self.forward(), Vec3::Y);
        proj * view
    }
}

pub struct Renderer {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    surface: Option<wgpu::Surface<'static>>,
    config: Option<wgpu::SurfaceConfiguration>,
    pub size: (u32, u32),
    depth: wgpu::TextureView,
    solid_pipe: wgpu::RenderPipeline,
    trans_pipe: wgpu::RenderPipeline,
    ui_pipe: wgpu::RenderPipeline,
    sky_pipe: wgpu::RenderPipeline,
    cam_buf: wgpu::Buffer,
    cam_bg: wgpu::BindGroup,
    screen_buf: wgpu::Buffer,
    screen_bg: wgpu::BindGroup,
    tex_layout: wgpu::BindGroupLayout,
    atlas_bg: Option<wgpu::BindGroup>,
    ui_bg: Option<wgpu::BindGroup>,
    /// Atlas des modèles des entités d'affichage (textures des packs, à la demande).
    model_bg: Option<wgpu::BindGroup>,
    sections: HashMap<[i32; 3], SectionGpu>,
    pub triangles: u64,
}

type Mesh = (Vec<Vertex>, Vec<u32>);

/// Entités à dessiner, par texture : atlas d'interface (mobs, objets au sol), atlas des
/// modèles (item_display), atlas des blocs (block_display) ; texte (text_display, translucide).
#[derive(Default)]
pub struct DispMeshes {
    pub ui: Mesh,
    pub model: Mesh,
    pub block: Mesh,
    pub text: Mesh,
}

pub enum Target {
    Window(Arc<winit::window::Window>),
    Offscreen(u32, u32),
}

impl Renderer {
    pub async fn new(target: Target) -> anyhow::Result<Renderer> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: if cfg!(target_os = "android") { wgpu::Backends::VULKAN | wgpu::Backends::GL } else { wgpu::Backends::all() },
            ..Default::default()
        });
        let (surface, size) = match &target {
            Target::Window(w) => {
                let s = w.inner_size();
                (Some(instance.create_surface(w.clone())?), (s.width.max(1), s.height.max(1)))
            }
            Target::Offscreen(w, h) => (None, (*w, *h)),
        };
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
            })
            .await?;
        log::info!("GPU : {:?}", adapter.get_info());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            })
            .await?;

        let (format, config) = match &surface {
            Some(s) => {
                let caps = s.get_capabilities(&adapter);
                let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
                let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) { wgpu::PresentMode::Fifo } else { caps.present_modes[0] };
                let config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width: size.0,
                    height: size.1,
                    present_mode,
                    alpha_mode: caps.alpha_modes[0],
                    view_formats: vec![],
                    desired_maximum_frame_latency: 2,
                };
                s.configure(&device, &config);
                (format, Some(config))
            }
            None => (wgpu::TextureFormat::Rgba8Unorm, None),
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let cam_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cam"),
            size: std::mem::size_of::<CamUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let screen_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen"),
            // Même taille que la caméra : les deux pipelines partagent la mise en page du groupe 0.
            size: std::mem::size_of::<CamUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mk_bg = |buf: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &uniform_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
            })
        };
        let cam_bg = mk_bg(&cam_buf);
        let screen_bg = mk_bg(&screen_buf);

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&uniform_layout, &tex_layout],
            push_constant_ranges: &[],
        });
        let world_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Unorm8x4, 3 => Unorm8x4];
        let ui_attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
        let depth_fmt = wgpu::TextureFormat::Depth32Float;

        let pipe = |vs: &str, fs: &str, attrs: &[wgpu::VertexAttribute], stride: u64, blend: Option<wgpu::BlendState>, depth: Option<(bool, wgpu::CompareFunction)>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout { array_stride: stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: attrs }],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_fmt,
                    depth_write_enabled: depth.map(|d| d.0).unwrap_or(false),
                    depth_compare: depth.map(|d| d.1).unwrap_or(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview: None,
                cache: None,
            })
        };
        let vstride = std::mem::size_of::<Vertex>() as u64;
        let ustride = std::mem::size_of::<UiVertex>() as u64;
        let solid_pipe = pipe("vs_world", "fs_solid", &world_attrs, vstride, None, Some((true, wgpu::CompareFunction::LessEqual)));
        let trans_pipe = pipe("vs_world", "fs_translucent", &world_attrs, vstride, Some(wgpu::BlendState::ALPHA_BLENDING), Some((false, wgpu::CompareFunction::LessEqual)));
        let ui_pipe = pipe("vs_ui", "fs_ui", &ui_attrs, ustride, Some(wgpu::BlendState::ALPHA_BLENDING), None);
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let sky_pipe = pipe("vs_world", "fs_sky", &world_attrs, vstride, Some(wgpu::BlendState { color: add, alpha: add }), None);

        let depth = make_depth(&device, size);
        Ok(Renderer {
            instance,
            adapter,
            device,
            queue,
            format,
            surface,
            config,
            size,
            depth,
            solid_pipe,
            trans_pipe,
            ui_pipe,
            sky_pipe,
            cam_buf,
            cam_bg,
            screen_buf,
            screen_bg,
            tex_layout,
            atlas_bg: None,
            ui_bg: None,
            model_bg: None,
            sections: HashMap::new(),
            triangles: 0,
        })
    }

    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    /// Android : la surface disparaît quand l'appli passe en arrière-plan.
    pub fn drop_surface(&mut self) {
        self.surface = None;
    }

    /// Android : nouvelle fenêtre après un retour au premier plan.
    pub fn attach(&mut self, w: Arc<winit::window::Window>) -> anyhow::Result<()> {
        let s = self.instance.create_surface(w.clone())?;
        let size = w.inner_size();
        let caps = s.get_capabilities(&self.adapter);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        s.configure(&self.device, &config);
        self.surface = Some(s);
        self.config = Some(config);
        self.resize(size.width, size.height);
        Ok(())
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        self.size = (w, h);
        if let (Some(s), Some(c)) = (&self.surface, &mut self.config) {
            c.width = w;
            c.height = h;
            s.configure(&self.device, c);
        }
        self.depth = make_depth(&self.device, self.size);
    }

    fn texture_bg(&self, img: &image::RgbaImage, linear: bool) -> wgpu::BindGroup {
        let size = wgpu::Extent3d { width: img.width(), height: img.height(), depth_or_array_layers: 1 };
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            img.as_raw(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * img.width()), rows_per_image: Some(img.height()) },
            size,
        );
        let filter = if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: filter,
            ..Default::default()
        });
        let view = tex.create_view(&Default::default());
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.tex_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        })
    }

    pub fn set_atlas(&mut self, img: &image::RgbaImage) {
        self.atlas_bg = Some(self.texture_bg(img, false));
    }

    pub fn set_model_atlas(&mut self, img: &image::RgbaImage) {
        self.model_bg = Some(self.texture_bg(img, false));
    }

    pub fn set_ui_atlas(&mut self, img: &image::RgbaImage) {
        self.ui_bg = Some(self.texture_bg(img, false));
    }

    pub fn clear_sections(&mut self) {
        self.sections.clear();
    }

    pub fn remove_column(&mut self, cx: i32, cz: i32) {
        self.sections.retain(|k, _| !(k[0] == cx && k[2] == cz));
    }

    pub fn section_count(&self) -> usize {
        self.sections.len()
    }

    pub fn upload_section(&mut self, key: [i32; 3], mesh: MeshData) {
        let mk = |d: &wgpu::Device, (v, i): &(Vec<Vertex>, Vec<u32>)| {
            if i.is_empty() {
                return None;
            }
            Some(LayerGpu {
                vb: d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(v), usage: wgpu::BufferUsages::VERTEX }),
                ib: d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(i), usage: wgpu::BufferUsages::INDEX }),
                count: i.len() as u32,
            })
        };
        let s = SectionGpu { solid: mk(&self.device, &mesh.solid), translucent: mk(&self.device, &mesh.translucent) };
        if s.solid.is_none() && s.translucent.is_none() {
            self.sections.remove(&key);
        } else {
            self.sections.insert(key, s);
        }
    }

    /// Dessine une image. `anchor` : origine des coordonnées des sommets du monde.
    /// `celestial` : quads du soleil et de la lune (4 sommets chacun), positions relatives à l'œil,
    /// UV dans l'atlas d'interface.
    pub fn render(&mut self, cam: &Camera, anchor: Vec3, sky: [f32; 4], celestial: &[Vertex], ents: &DispMeshes, ui: (&[UiVertex], &[u32])) -> Option<image::RgbaImage> {
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        let mut rel = Camera { eye: cam.eye - anchor, yaw: cam.yaw, pitch: cam.pitch, fov_deg: cam.fov_deg, far: cam.far };
        rel.far = cam.far;
        let vp = rel.view_proj(aspect);
        let fog_end = cam.far - 8.0;
        self.queue.write_buffer(
            &self.cam_buf,
            0,
            bytemuck::bytes_of(&CamUniform {
                vp: vp.to_cols_array_2d(),
                eye: rel.eye.extend(1.0).to_array(),
                fog_color: [sky[0], sky[1], sky[2], 1.0],
                fog: [fog_end - (fog_end / 10.0).clamp(4.0, 64.0), fog_end, sky[3], 0.0],
            }),
        );
        self.queue.write_buffer(&self.screen_buf, 0, bytemuck::cast_slice(&[self.size.0 as f32, self.size.1 as f32, 0.0, 0.0]));

        let planes = frustum_planes(vp);
        let mut visible: Vec<(&[i32; 3], &SectionGpu, f32)> = self
            .sections
            .iter()
            .filter_map(|(k, s)| {
                let min = Vec3::new(k[0] as f32, k[1] as f32, k[2] as f32) * 16.0 - anchor;
                let max = min + Vec3::splat(16.0);
                if !aabb_visible(&planes, min, max) {
                    return None;
                }
                let c = (min + max) * 0.5;
                Some((k, s, c.distance_squared(rel.eye)))
            })
            .collect();
        visible.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));

        let (frame, view, offscreen) = match &self.surface {
            Some(s) => {
                let frame = match s.get_current_texture() {
                    Ok(f) => f,
                    Err(_) => {
                        if let Some(c) = &self.config {
                            s.configure(&self.device, c);
                        }
                        return None;
                    }
                };
                let view = frame.texture.create_view(&Default::default());
                (Some(frame), view, None)
            }
            None => {
                let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("offscreen"),
                    size: wgpu::Extent3d { width: self.size.0, height: self.size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = tex.create_view(&Default::default());
                (None, view, Some(tex))
            }
        };

        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: sky[0] as f64, g: sky[1] as f64, b: sky[2] as f64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut tris = 0u64;
            if let (Some(uibg), false) = (&self.ui_bg, celestial.is_empty()) {
                let eye = rel.eye.to_array();
                let verts: Vec<Vertex> = celestial
                    .iter()
                    .map(|v| Vertex { pos: [v.pos[0] + eye[0], v.pos[1] + eye[1], v.pos[2] + eye[2]], ..*v })
                    .collect();
                let idx: Vec<u32> = (0..verts.len() as u32 / 4).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|i| q * 4 + i)).collect();
                let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
                let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&idx), usage: wgpu::BufferUsages::INDEX });
                pass.set_pipeline(&self.sky_pipe);
                pass.set_bind_group(0, &self.cam_bg, &[]);
                pass.set_bind_group(1, uibg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..idx.len() as u32, 0, 0..1);
            }
            if let Some(atlas) = &self.atlas_bg {
                pass.set_bind_group(0, &self.cam_bg, &[]);
                pass.set_bind_group(1, atlas, &[]);
                pass.set_pipeline(&self.solid_pipe);
                for (_, s, _) in &visible {
                    if let Some(l) = &s.solid {
                        pass.set_vertex_buffer(0, l.vb.slice(..));
                        pass.set_index_buffer(l.ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..l.count, 0, 0..1);
                        tris += l.count as u64 / 3;
                    }
                }
                // Entités : opaques ; chaque lot avec son atlas.
                for (bg, m) in [(self.ui_bg.as_ref(), &ents.ui), (self.model_bg.as_ref(), &ents.model), (Some(atlas), &ents.block)] {
                    let Some(bg) = bg else { continue };
                    if m.1.is_empty() {
                        continue;
                    }
                    let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&m.0), usage: wgpu::BufferUsages::VERTEX });
                    let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&m.1), usage: wgpu::BufferUsages::INDEX });
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.1.len() as u32, 0, 0..1);
                    tris += m.1.len() as u64 / 3;
                }
                pass.set_bind_group(1, atlas, &[]);
                pass.set_pipeline(&self.trans_pipe);
                for (_, s, _) in visible.iter().rev() {
                    if let Some(l) = &s.translucent {
                        pass.set_vertex_buffer(0, l.vb.slice(..));
                        pass.set_index_buffer(l.ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..l.count, 0, 0..1);
                        tris += l.count as u64 / 3;
                    }
                }
                // Texte des text_display (fond semi-transparent).
                if let (Some(uibg), false) = (&self.ui_bg, ents.text.1.is_empty()) {
                    let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&ents.text.0), usage: wgpu::BufferUsages::VERTEX });
                    let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&ents.text.1), usage: wgpu::BufferUsages::INDEX });
                    pass.set_bind_group(1, uibg, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..ents.text.1.len() as u32, 0, 0..1);
                }
            }
            self.triangles = tris;
            if let (Some(uibg), false) = (&self.ui_bg, ui.1.is_empty()) {
                let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(ui.0), usage: wgpu::BufferUsages::VERTEX });
                let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(ui.1), usage: wgpu::BufferUsages::INDEX });
                pass.set_pipeline(&self.ui_pipe);
                pass.set_bind_group(0, &self.screen_bg, &[]);
                pass.set_bind_group(1, uibg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..ui.1.len() as u32, 0, 0..1);
            }
        }

        let readback = offscreen.as_ref().map(|tex| {
            let bpr = (self.size.0 * 4).div_ceil(256) * 256;
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: (bpr * self.size.1) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(self.size.1) } },
                wgpu::Extent3d { width: self.size.0, height: self.size.1, depth_or_array_layers: 1 },
            );
            (buf, bpr)
        });
        self.queue.submit([enc.finish()]);
        if let Some(f) = frame {
            f.present();
        }
        let (buf, bpr) = readback?;
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::Wait);
        let data = slice.get_mapped_range();
        let mut img = image::RgbaImage::new(self.size.0, self.size.1);
        for y in 0..self.size.1 {
            let row = &data[(y * bpr) as usize..(y * bpr + self.size.0 * 4) as usize];
            img.as_mut()[(y * self.size.0 * 4) as usize..((y + 1) * self.size.0 * 4) as usize].copy_from_slice(row);
        }
        Some(img)
    }
}

fn make_depth(device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn frustum_planes(m: Mat4) -> [Vec4; 6] {
    let r0 = m.row(0);
    let r1 = m.row(1);
    let r2 = m.row(2);
    let r3 = m.row(3);
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2]
}

fn aabb_visible(planes: &[Vec4; 6], min: Vec3, max: Vec3) -> bool {
    planes.iter().all(|p| {
        let v = Vec3::new(if p.x >= 0.0 { max.x } else { min.x }, if p.y >= 0.0 { max.y } else { min.y }, if p.z >= 0.0 { max.z } else { min.z });
        p.x * v.x + p.y * v.y + p.z * v.z + p.w >= 0.0
    })
}
