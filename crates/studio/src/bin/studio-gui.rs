use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use clap::Parser;
use glam::{Mat4, Vec3, Vec4};
use modsmith_studio::assets::AssetResolver;
use modsmith_studio::dds;
use modsmith_studio::morph::MorphSession;
use modsmith_studio::nif::NifFile;
use modsmith_studio::slider;
use modsmith_studio::font::{FontAtlas, BASE_PX};
use modsmith_studio::nif::Mesh;
use modsmith_studio::weights::WeightEditor;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PANEL_WIDTH: f32 = 340.0;
const ROW_HEIGHT: f32 = 30.0;
const LIST_TOP: f32 = 64.0;
const TRACK_LEFT: f32 = 205.0;
const TRACK_RIGHT: f32 = 325.0;
const WINDOW_BG: [f32; 4] = [0.04, 0.05, 0.07, 1.0];
/// NIF characters face +Y; after the Z-up→Y-up conversion and a 180° yaw
/// turn they face the camera straight-on (front view).
const DEFAULT_YAW: f32 = std::f32::consts::PI;
const DEFAULT_PITCH: f32 = 0.0;

#[derive(Parser)]
#[command(name = "studio-gui", about = "ModSmith Studio: native Wayland slider preview (BodySlide-compatible)")]
struct Args {
    /// BodySlide data directory (contains SliderSets/ and ShapeData/)
    #[arg(long)]
    dir: PathBuf,
    #[arg(long)]
    set: String,
    #[arg(long)]
    preset: Option<String>,
    /// Slider value in percent, e.g. --value Breasts=40 (repeatable)
    #[arg(long = "value")]
    values: Vec<String>,
    /// Quit after N frames (0 = run until closed; useful for smoke tests)
    #[arg(long, default_value_t = 0)]
    max_frames: u32,
    /// Shape to paint weights on (defaults to the first shape of the set)
    #[arg(long)]
    paint_shape: Option<String>,
    /// Where to save painted weights (key S in weights mode)
    #[arg(long)]
    weights_out: Option<PathBuf>,
    /// Preset name used when saving the current slider values (key S in sliders mode)
    #[arg(long, default_value = "SavedPreset")]
    preset_save_name: String,
    /// Loose Data/texture directory for preview textures (repeatable)
    #[arg(long = "texture-dir")]
    texture_dirs: Vec<PathBuf>,
    /// FO4 BA2 archive used to resolve preview textures (repeatable)
    #[arg(long = "texture-ba2")]
    texture_ba2s: Vec<PathBuf>,
    /// Body slider set used ONLY as a preview mannequin/reference (never exported)
    #[arg(long)]
    mannequin_set: Option<String>,
    /// BodySlide directory for --mannequin-set (defaults to --dir)
    #[arg(long)]
    mannequin_dir: Option<PathBuf>,
    /// Start with the preview mannequin hidden (toggle with B)
    #[arg(long)]
    mannequin_hidden: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sliders,
    Weights,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeshVertex {
    position: [f32; 3],
    normal: [f32; 3],
    weight: f32,
    uv: [f32; 2],
    textured: f32,
}

struct LoadedTexture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct MeshDrawRange {
    first_index: u32,
    index_count: u32,
    texture: Option<usize>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    position: [f32; 2],
    color: [f32; 3],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    mvp: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
}

struct UiBuilder<'a> {
    vertices: Vec<UiVertex>,
    font: &'a FontAtlas,
}

impl<'a> UiBuilder<'a> {
    fn new(font: &'a FontAtlas) -> Self {
        Self {
            vertices: Vec::with_capacity(65536),
            font,
        }
    }

    fn ndc(x: f32, y: f32, width: f32, height: f32) -> [f32; 2] {
        [(x / width) * 2.0 - 1.0, 1.0 - (y / height) * 2.0]
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 3], screen: (f32, f32)) {
        let white = [
            0.5 / self.font.width as f32,
            0.5 / self.font.height as f32,
        ];
        let x0 = x;
        let y0 = y;
        let x1 = x + w;
        let y1 = y + h;
        let a = Self::ndc(x0, y0, screen.0, screen.1);
        let b = Self::ndc(x1, y0, screen.0, screen.1);
        let c = Self::ndc(x1, y1, screen.0, screen.1);
        let d = Self::ndc(x0, y1, screen.0, screen.1);
        for pos in [a, b, c, a, c, d] {
            self.vertices.push(UiVertex {
                position: pos,
                color,
                uv: white,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn quad(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, uv: [f32; 4], color: [f32; 3], screen: (f32, f32)) {
        let a = Self::ndc(x0, y0, screen.0, screen.1);
        let b = Self::ndc(x1, y0, screen.0, screen.1);
        let c = Self::ndc(x1, y1, screen.0, screen.1);
        let d = Self::ndc(x0, y1, screen.0, screen.1);
        let uvs = [
            [uv[0], uv[1]],
            [uv[2], uv[1]],
            [uv[2], uv[3]],
            [uv[0], uv[1]],
            [uv[2], uv[3]],
            [uv[0], uv[3]],
        ];
        for (pos, tex) in [a, b, c, a, c, d].into_iter().zip(uvs) {
            self.vertices.push(UiVertex {
                position: pos,
                color,
                uv: tex,
            });
        }
    }

    /// Draw text; `scale` is converted to a pixel size (1.4 ~ 17 px).
    fn text(&mut self, text: &str, x: f32, y: f32, scale: f32, color: [f32; 3], screen: (f32, f32)) {
        let size_px = (scale * 12.0).max(6.0);
        let factor = size_px / BASE_PX;
        let mut cursor = x;
        for ch in text.chars() {
            let Some(glyph) = self.font.glyph(ch) else {
                continue;
            };
            if glyph.width > 0.0 && glyph.height > 0.0 {
                let gx0 = cursor + glyph.left * factor;
                let gy0 = y + glyph.top * factor;
                let gx1 = gx0 + glyph.width * factor;
                let gy1 = gy0 + glyph.height * factor;
                self.quad(gx0, gy0, gx1, gy1, glyph.uv, color, screen);
            }
            cursor += glyph.advance * factor;
        }
    }
}

struct GpuMesh {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    texture_bind_groups: Vec<wgpu::BindGroup>,
    _texture_objects: Vec<wgpu::Texture>,
    _texture_views: Vec<wgpu::TextureView>,
}

struct GpuUi {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    mesh: GpuMesh,
    ui: GpuUi,
}

const MESH_SHADER: &str = r#"
struct Uniforms { mvp: mat4x4<f32>, model: mat4x4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(0) @binding(2) var diffuse_sampler: sampler;
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) weight: f32,
    @location(2) uv: vec2<f32>,
    @location(3) textured: f32,
};
@vertex fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) weight: f32,
    @location(3) uv: vec2<f32>,
    @location(4) textured: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = u.mvp * vec4<f32>(position, 1.0);
    out.normal = (u.model * vec4<f32>(normal, 0.0)).xyz;
    out.weight = weight;
    out.uv = uv;
    out.textured = textured;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let light = normalize(vec3<f32>(0.35, 0.65, 1.0));
    let diffuse = max(dot(n, light), 0.0);
    let rim = pow(1.0 - abs(n.z), 2.0);
    let sampled = textureSample(diffuse_tex, diffuse_sampler, in.uv).rgb;
    let base = mix(vec3<f32>(0.32, 0.60, 0.70), sampled, step(0.5, in.textured));
    let shaded = base * (0.30 + 0.70 * diffuse) + vec3<f32>(0.95, 0.48, 0.18) * rim * 0.12;
    let w = clamp(in.weight, 0.0, 1.0);
    let color = mix(shaded, vec3<f32>(0.95, 0.22, 0.10), w * 0.85);
    return vec4<f32>(color, 1.0);
}
"#;

const UI_SHADER: &str = r#"
struct VsIn {
    @location(0) position: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) uv: vec2<f32>,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
};
@group(0) @binding(0) var font_tex: texture_2d<f32>;
@group(0) @binding(1) var font_sampler: sampler;
@vertex fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    out.uv = in.uv;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(font_tex, font_sampler, in.uv).r;
    return vec4<f32>(in.color, coverage);
}
"#;

fn depth_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("studio depth"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn create_texture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    loaded: Option<&LoadedTexture>,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
    let (width, height, pixels): (u32, u32, Vec<u8>) = match loaded {
        Some(tex) => (tex.width, tex.height, tex.rgba.clone()),
        None => (1, 1, vec![255, 255, 255, 255]),
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("studio preview texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if loaded.is_some() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&Default::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio mesh bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, view, bind_group)
}

#[allow(clippy::too_many_arguments)]
fn create_gpu(
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    initial_vertices: &[MeshVertex],
    initial_indices: &[u32],
    max_vertices: usize,
    max_indices: usize,
    font: &FontAtlas,
    textures: &[LoadedTexture],
) -> Gpu {
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio uniforms"),
        size: std::mem::size_of::<Uniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let preview_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio preview sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (fallback_texture, fallback_view, bind_group) = create_texture_bind_group(
        &device,
        &queue,
        &bind_group_layout,
        &uniform_buffer,
        &preview_sampler,
        None,
    );
    let mut texture_objects = vec![fallback_texture];
    let mut texture_views = vec![fallback_view];
    let mut texture_bind_groups = Vec::with_capacity(textures.len());
    for loaded in textures {
        let (texture, view, group) = create_texture_bind_group(
            &device,
            &queue,
            &bind_group_layout,
            &uniform_buffer,
            &preview_sampler,
            Some(loaded),
        );
        texture_objects.push(texture);
        texture_views.push(view);
        texture_bind_groups.push(group);
    }
    let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio mesh shader"),
        source: wgpu::ShaderSource::Wgsl(MESH_SHADER.into()),
    });
    let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio mesh layout"),
        bind_group_layouts: &[&bind_group_layout],
        push_constant_ranges: &[],
    });
    let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("studio mesh pipeline"),
        layout: Some(&mesh_layout),
        vertex: wgpu::VertexState {
            module: &mesh_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<MeshVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32, 3 => Float32x2, 4 => Float32],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &mesh_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });
    let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio vertices"),
        size: (max_vertices.max(1) * std::mem::size_of::<MeshVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(initial_vertices));
    let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio indices"),
        size: (max_indices.max(1) * std::mem::size_of::<u32>()) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&index_buffer, 0, bytemuck::cast_slice(initial_indices));

    let ui_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio ui shader"),
        source: wgpu::ShaderSource::Wgsl(UI_SHADER.into()),
    });
    let ui_bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio ui bind layout"),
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
    let ui_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio ui layout"),
        bind_group_layouts: &[&ui_bind_layout],
        push_constant_ranges: &[],
    });
    let ui_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("studio ui pipeline"),
        layout: Some(&ui_layout),
        vertex: wgpu::VertexState {
            module: &ui_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<UiVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3, 2 => Float32x2],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &ui_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Always,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });
    let ui_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio ui vertices"),
        size: 8 * 1024 * 1024,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let font_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("studio font atlas"),
        size: wgpu::Extent3d {
            width: font.width,
            height: font.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &font_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &font.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(font.width),
            rows_per_image: Some(font.height),
        },
        wgpu::Extent3d {
            width: font.width,
            height: font.height,
            depth_or_array_layers: 1,
        },
    );
    let font_view = font_texture.create_view(&Default::default());
    let font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio font sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let ui_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio ui bind group"),
        layout: &ui_bind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&font_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&font_sampler),
            },
        ],
    });

    Gpu {
        device,
        queue,
        mesh: GpuMesh {
            pipeline: mesh_pipeline,
            bind_group,
            uniform_buffer,
            vertex_buffer,
            index_buffer,
            index_count: initial_indices.len() as u32,
            texture_bind_groups,
            _texture_objects: texture_objects,
            _texture_views: texture_views,
        },
        ui: GpuUi {
            pipeline: ui_pipeline,
            buffer: ui_buffer,
            bind_group: ui_bind_group,
        },
    }
}

struct WindowState {
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    gpu: Gpu,
    width: f32,
    height: f32,
    rendered_frames: u32,
    draw_ranges: Vec<MeshDrawRange>,
}

struct Mannequin {
    session: MorphSession,
    visible: bool,
}

struct App {
    args: Args,
    session: MorphSession,
    presets: Vec<slider::Preset>,
    preset_index: Option<usize>,
    selected: usize,
    scroll: usize,
    yaw: f32,
    pitch: f32,
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
    cursor: PhysicalPosition<f64>,
    dragging_slider: bool,
    dragging_paint: bool,
    dragging_mesh: bool,
    dragging_pan: bool,
    state: Option<WindowState>,
    mode: Mode,
    editor: Option<WeightEditor>,
    paint_bone: usize,
    brush_radius: f32,
    brush_strength: f32,
    paint_mode: String,
    weights_out: PathBuf,
    status: String,
    font: FontAtlas,
    small_mode: bool,
    history: Vec<(Vec<f32>, Vec<f32>)>,
    redo: Vec<(Vec<f32>, Vec<f32>)>,
    textures: Vec<LoadedTexture>,
    shape_textures: HashMap<String, usize>,
    mannequin: Option<Mannequin>,
    mannequin_textures: HashMap<String, usize>,
}

impl App {
    fn mannequin_meshes(&self, visible_only: bool) -> Vec<Mesh> {
        let Some(mannequin) = &self.mannequin else {
            return Vec::new();
        };
        if visible_only && !mannequin.visible {
            return Vec::new();
        }
        if self.small_mode && mannequin.session.set().gen_weights {
            mannequin.session.morphed_meshes_small()
        } else {
            mannequin.session.morphed_meshes()
        }
    }

    /// Copy the current outfit slider values to matching mannequin sliders.
    /// The mannequin keeps its own preset values for body-only sliders.
    fn sync_mannequin(&mut self) {
        let Some(mannequin) = &mut self.mannequin else {
            return;
        };
        let outfit_sliders: Vec<(String, f32, f32)> = self
            .session
            .set()
            .sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| {
                (
                    slider.name.clone(),
                    self.session.value(index),
                    self.session.small_value(index),
                )
            })
            .collect();
        let mannequin_names: Vec<String> = mannequin
            .session
            .set()
            .sliders
            .iter()
            .map(|slider| slider.name.clone())
            .collect();
        for (name, big, small) in outfit_sliders {
            if !mannequin_names
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            mannequin.session.set_value_by_name(&name, big);
            if mannequin.session.set().gen_weights {
                mannequin.session.set_small_value_by_name(&name, small);
            }
        }
    }

    fn current_meshes(&self) -> Vec<Mesh> {
        if self.small_mode {
            self.session.morphed_meshes_small()
        } else {
            self.session.morphed_meshes()
        }
    }

    fn current_value(&self, index: usize) -> f32 {
        if self.small_mode {
            self.session.small_value(index)
        } else {
            self.session.value(index)
        }
    }

    fn set_current_value(&mut self, index: usize, value: f32) {
        if self.small_mode {
            self.session.set_small_value(index, value);
        } else {
            self.session.set_value(index, value);
        }
    }

    fn push_history(&mut self) {
        let snapshot = self.session.values_snapshot();
        if self.history.last() != Some(&snapshot) {
            self.history.push(snapshot);
            if self.history.len() > 100 {
                self.history.remove(0);
            }
            self.redo.clear();
        }
    }

    fn mesh_data(&self) -> (Vec<MeshVertex>, Vec<u32>, Vec<MeshDrawRange>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut ranges = Vec::new();

        let outfit_meshes = self.current_meshes();
        for mesh in &outfit_meshes {
            let base = vertices.len() as u32;
            let paint_this = self.mode == Mode::Weights
                && self
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.shape_name().eq_ignore_ascii_case(&mesh.name))
                && mesh.positions.len()
                    == self.editor.as_ref().map(|e| e.vertex_count()).unwrap_or(0);
            let texture = self
                .shape_textures
                .get(&mesh.name.to_ascii_lowercase())
                .copied();
            let has_uv = mesh.uvs.len() == mesh.positions.len();
            let use_texture = texture.is_some() && has_uv;
            let first_index = indices.len() as u32;
            for (index, (p, n)) in mesh.positions.iter().zip(&mesh.normals).enumerate() {
                let weight = if paint_this {
                    self.editor
                        .as_ref()
                        .map(|e| e.bone_weight(self.paint_bone as u8, index))
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let uv = if has_uv { mesh.uvs[index] } else { [0.0, 0.0] };
                vertices.push(MeshVertex {
                    position: *p,
                    normal: *n,
                    weight,
                    uv,
                    textured: if use_texture { 1.0 } else { 0.0 },
                });
            }
            indices.extend(mesh.indices.iter().map(|index| index + base));
            if !mesh.indices.is_empty() {
                ranges.push(MeshDrawRange {
                    first_index,
                    index_count: mesh.indices.len() as u32,
                    texture: if use_texture { texture } else { None },
                });
            }
        }

        // Reference mannequin: preview-only geometry, never part of the weight
        // editor or any export.
        let mannequin_meshes = self.mannequin_meshes(true);
        for mesh in &mannequin_meshes {
            let base = vertices.len() as u32;
            let texture = self
                .mannequin_textures
                .get(&mesh.name.to_ascii_lowercase())
                .copied();
            let has_uv = mesh.uvs.len() == mesh.positions.len();
            let use_texture = texture.is_some() && has_uv;
            let first_index = indices.len() as u32;
            for (index, (p, n)) in mesh.positions.iter().zip(&mesh.normals).enumerate() {
                let uv = if has_uv { mesh.uvs[index] } else { [0.0, 0.0] };
                vertices.push(MeshVertex {
                    position: *p,
                    normal: *n,
                    weight: 0.0,
                    uv,
                    textured: if use_texture { 1.0 } else { 0.0 },
                });
            }
            indices.extend(mesh.indices.iter().map(|index| index + base));
            if !mesh.indices.is_empty() {
                ranges.push(MeshDrawRange {
                    first_index,
                    index_count: mesh.indices.len() as u32,
                    texture: if use_texture { texture } else { None },
                });
            }
        }
        (vertices, indices, ranges)
    }

    fn refresh_meshes(&self, state: &mut WindowState) {
        let (vertices, indices, ranges) = self.mesh_data();
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.index_buffer, 0, bytemuck::cast_slice(&indices));
        state.gpu.mesh.index_count = indices.len() as u32;
        state.draw_ranges = ranges;
    }

    fn compute_model(&self) -> Mat4 {
        let mut meshes = self.current_meshes();
        // Include the body reference in the framing even when hidden, so
        // toggling the mannequin does not change the zoom/center.
        meshes.extend(self.mannequin_meshes(false));
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for mesh in &meshes {
            for p in &mesh.positions {
                let v = Vec3::from(*p);
                min = min.min(v);
                max = max.max(v);
            }
        }
        let center = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1e-3);
        // Convert NIF Z-up to view Y-up first, then apply user orbit rotations
        // around the world axes (yaw = vertical turntable, pitch = tilt).
        Mat4::from_scale(Vec3::splat(1.0 / radius))
            * Mat4::from_rotation_y(self.yaw)
            * Mat4::from_rotation_x(self.pitch)
            * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            * Mat4::from_translation(-center)
    }

    fn compute_mvp(&self, state: &WindowState) -> Mat4 {
        let model = self.compute_model();
        let camera_aspect = (state.width - PANEL_WIDTH).max(1.0) / state.height.max(1.0);
        let eye = Vec3::new(0.0, 0.0, 2.6 / self.zoom);
        let look = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let view = Mat4::from_translation(Vec3::new(-self.pan_x, -self.pan_y, 0.0)) * look;
        let projection = Mat4::perspective_rh(45f32.to_radians(), camera_aspect, 0.05, 40.0);
        let panel_ndc = (PANEL_WIDTH / state.width) * 2.0;
        let offset = Mat4::from_translation(Vec3::new(panel_ndc * 0.5, 0.0, 0.0));
        offset * projection * view * model
    }

    fn paint_at_cursor(&mut self, state: &mut WindowState) {
        if self.mode != Mode::Weights {
            return;
        }
        let Some(editor) = self.editor.as_ref() else {
            self.status = "no weight editor for this shape".to_owned();
            return;
        };
        if self.paint_bone >= editor.bones().len() {
            return;
        }
        let mvp = self.compute_mvp(state);
        let cursor_x = self.cursor.x as f32;
        let cursor_y = self.cursor.y as f32;
        let radius_sq = self.brush_radius * self.brush_radius;
        let mut indices: Vec<u16> = Vec::new();
        for (index, position) in editor.positions().iter().enumerate() {
            let clip = mvp * Vec4::new(position[0], position[1], position[2], 1.0);
            if clip.w <= 1e-5 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let sx = (ndc.x * 0.5 + 0.5) * state.width;
            let sy = (1.0 - (ndc.y * 0.5 + 0.5)) * state.height;
            if sx < PANEL_WIDTH {
                continue;
            }
            let dx = sx - cursor_x;
            let dy = sy - cursor_y;
            if dx * dx + dy * dy <= radius_sq {
                indices.push(index as u16);
            }
        }
        if indices.is_empty() {
            return;
        }
        let changed = {
            let editor = self.editor.as_mut().unwrap();
            editor.paint_indices(
                self.paint_bone as u8,
                &indices,
                self.brush_strength * 0.15,
                self.paint_mode.as_str(),
            )
        };
        if changed > 0 {
            self.refresh_meshes(state);
            self.status = format!("painted {} vertices", changed);
        }
    }

    fn apply_values_from_session(&mut self, state: &mut WindowState) {
        self.sync_mannequin();
        let (vertices, indices, ranges) = self.mesh_data();
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.index_buffer, 0, bytemuck::cast_slice(&indices));
        state.gpu.mesh.index_count = indices.len() as u32;
        state.draw_ranges = ranges;
        let title = match self.mode {
            Mode::Sliders => {
                let s = &self.session.set().sliders[self.selected];
                let variant = if self.session.set().gen_weights {
                    if self.small_mode { " [small]" } else { " [big]" }
                } else {
                    ""
                };
                format!(
                    "ModSmith Studio — {} — {}: {:.0}%{}",
                    self.session.set().name,
                    s.name,
                    self.current_value(self.selected),
                    variant
                )
            }
            Mode::Weights => {
                let bone = self
                    .editor
                    .as_ref()
                    .and_then(|e| e.bones().get(self.paint_bone))
                    .map(String::as_str)
                    .unwrap_or("-");
                format!("ModSmith Studio — weights — {} ({})", bone, self.paint_mode)
            }
        };
        state.window.set_title(&title);
    }

    fn update_scroll(&mut self, state: &WindowState) {
        let visible = ((state.height - LIST_TOP - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        let selected = match self.mode {
            Mode::Sliders => self.selected,
            Mode::Weights => self.paint_bone,
        };
        if selected < self.scroll {
            self.scroll = selected;
        } else if selected >= self.scroll + visible {
            self.scroll = selected + 1 - visible;
        }
        let count = match self.mode {
            Mode::Sliders => self.session.slider_count(),
            Mode::Weights => self.editor.as_ref().map(|e| e.bones().len()).unwrap_or(0),
        };
        let max_scroll = count.saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn build_ui(&self, state: &WindowState) -> Vec<UiVertex> {
        let mut ui = UiBuilder::new(&self.font);
        let screen = (state.width, state.height);
        let count = self.session.slider_count();
        let visible = ((state.height - LIST_TOP - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        ui.rect(0.0, 0.0, PANEL_WIDTH, state.height, [0.07, 0.08, 0.10], screen);
        ui.rect(PANEL_WIDTH - 2.0, 0.0, 2.0, state.height, [0.22, 0.26, 0.32], screen);
        if self.mode == Mode::Weights {
            let bone_count = self.editor.as_ref().map(|e| e.bones().len()).unwrap_or(0);
            let shape = self.editor.as_ref().map(|e| e.shape_name()).unwrap_or("-");
            let title = format!("WEIGHTS {}  {}/{}", shape, self.paint_bone + 1, bone_count);
            ui.text(&title, 10.0, 10.0, 1.5, [0.95, 0.95, 0.95], screen);
            let sub = format!(
                "MODE {}  STR {:.2}  RAD {:.0}  ARROWS/[] ADJ  M MODE  S SAVE  TAB",
                self.paint_mode, self.brush_strength, self.brush_radius
            );
            ui.text(&sub, 10.0, 34.0, 1.1, [0.95, 0.72, 0.58], screen);
            let bones = self.editor.as_ref().map(|e| e.bones().to_vec()).unwrap_or_default();
            for row in 0..visible {
                let index = self.scroll + row;
                if index >= bones.len() {
                    break;
                }
                let y = LIST_TOP + row as f32 * ROW_HEIGHT;
                if index == self.paint_bone {
                    ui.rect(4.0, y - 2.0, PANEL_WIDTH - 10.0, ROW_HEIGHT - 4.0, [0.24, 0.14, 0.12], screen);
                }
                let label: String = bones[index].chars().take(30).collect();
                ui.text(
                    &label,
                    10.0,
                    y + 5.0,
                    1.4,
                    if index == self.paint_bone { [1.0, 0.9, 0.8] } else { [0.8, 0.8, 0.82] },
                    screen,
                );
            }
        } else {
            let title = format!("{}  {}/{}", self.session.set().name, self.selected + 1, count);
            ui.text(&title, 10.0, 10.0, 1.6, [0.95, 0.95, 0.95], screen);
            let variant = if self.session.set().gen_weights {
                if self.small_mode { " SMALL" } else { " BIG" }
            } else {
                ""
            };
            let sub = format!(
                "VALUE {:.0}%{}  UP/DN SEL  LT/RT ADJ  R RESET  P PRESET  Z/Y UNDO/REDO  V VARIANT  TAB WEIGHTS",
                self.current_value(self.selected), variant
            );
            ui.text(&sub, 10.0, 34.0, 1.2, [0.65, 0.72, 0.78], screen);
            for row in 0..visible {
                let index = self.scroll + row;
                if index >= count {
                    break;
                }
                let y = LIST_TOP + row as f32 * ROW_HEIGHT;
                let slider = &self.session.set().sliders[index];
                let selected = index == self.selected;
                if selected {
                    ui.rect(4.0, y - 2.0, PANEL_WIDTH - 10.0, ROW_HEIGHT - 4.0, [0.16, 0.20, 0.26], screen);
                }
                let label: String = slider.name.chars().take(22).collect();
                let label_color = if slider.zap {
                    [1.0, 0.6, 0.3]
                } else if selected {
                    [1.0, 1.0, 1.0]
                } else {
                    [0.78, 0.82, 0.86]
                };
                ui.text(&label, 10.0, y + 5.0, 1.4, label_color, screen);
                let track_y = y + 11.0;
                let value = self.current_value(index).clamp(0.0, 100.0);
                ui.rect(TRACK_LEFT, track_y, TRACK_RIGHT - TRACK_LEFT, 6.0, [0.22, 0.25, 0.30], screen);
                let fill = (TRACK_RIGHT - TRACK_LEFT) * value / 100.0;
                ui.rect(TRACK_LEFT, track_y, fill, 6.0, [0.25, 0.75, 0.85], screen);
                ui.rect(TRACK_LEFT + fill - 2.0, track_y - 3.0, 4.0, 12.0, [1.0, 0.85, 0.35], screen);
            }
        }
        let footer = if self.mode == Mode::Weights {
            if self.status.is_empty() {
                "LEFT PAINT  RIGHT ROTATE  MIDDLE PAN  WHEEL ZOOM  F RESET  B BODY  ESC QUIT".to_owned()
            } else {
                self.status.clone()
            }
        } else if !self.status.is_empty() {
            self.status.clone()
        } else {
            format!(
                "SHOWING {}-{} OF {}  |  LEFT ROTATE  RIGHT PAN  WHEEL ZOOM  F RESET  S SAVE PRESET  B BODY  ESC QUIT",
                self.scroll + 1,
                (self.scroll + visible).min(count),
                count
            )
        };
        ui.text(&footer, 10.0, state.height - 22.0, 1.2, [0.55, 0.62, 0.68], screen);
        ui.vertices
    }

    fn render(&mut self, state: &mut WindowState) {
        let mvp = self.compute_mvp(state);
        let model = self.compute_model();
        let uniforms = Uniforms { mvp: mvp.to_cols_array_2d(), model: model.to_cols_array_2d() };
        state.gpu.queue.write_buffer(&state.gpu.mesh.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        let ui_vertices = self.build_ui(state);
        if ui_vertices.len() * std::mem::size_of::<UiVertex>() <= 8 * 1024 * 1024 {
            state.gpu.queue.write_buffer(&state.gpu.ui.buffer, 0, bytemuck::cast_slice(&ui_vertices));
        }
        let frame = match state.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(_) => return,
        };
        let view_tex = frame.texture.create_view(&Default::default());
        let mut encoder = state.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("studio pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: WINDOW_BG[0] as f64,
                            g: WINDOW_BG[1] as f64,
                            b: WINDOW_BG[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &state.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&state.gpu.mesh.pipeline);
            pass.set_vertex_buffer(0, state.gpu.mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(state.gpu.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            if state.draw_ranges.is_empty() {
                pass.set_bind_group(0, &state.gpu.mesh.bind_group, &[]);
                pass.draw_indexed(0..state.gpu.mesh.index_count, 0, 0..1);
            } else {
                for range in &state.draw_ranges {
                    let bind_group = range
                        .texture
                        .and_then(|index| state.gpu.mesh.texture_bind_groups.get(index))
                        .unwrap_or(&state.gpu.mesh.bind_group);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.draw_indexed(
                        range.first_index..range.first_index + range.index_count,
                        0,
                        0..1,
                    );
                }
            }
            pass.set_pipeline(&state.gpu.ui.pipeline);
            pass.set_bind_group(0, &state.gpu.ui.bind_group, &[]);
            pass.set_vertex_buffer(0, state.gpu.ui.buffer.slice(..));
            pass.draw(0..ui_vertices.len() as u32, 0..1);
        }
        state.gpu.queue.submit(Some(encoder.finish()));
        frame.present();
        state.rendered_frames += 1;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        self.sync_mannequin();
        let attributes = Window::default_attributes()
            .with_title(format!("ModSmith Studio — {}", self.session.set().name))
            .with_inner_size(LogicalSize::new(1280.0, 800.0));
        let window = Arc::new(event_loop.create_window(attributes).expect("create window"));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window.clone()).expect("create wayland surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .expect("no adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("studio window"),
            ..Default::default()
        }))
        .expect("request device");
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let (initial_vertices, initial_indices, initial_ranges) = self.mesh_data();
        let (mut max_vertices, mut max_indices) = self.session.max_mesh_counts();
        if let Some(mannequin) = &self.mannequin {
            let (extra_vertices, extra_indices) = mannequin.session.max_mesh_counts();
            max_vertices += extra_vertices;
            max_indices += extra_indices;
        }
        let gpu = create_gpu(
            device,
            queue,
            format,
            &initial_vertices,
            &initial_indices,
            max_vertices,
            max_indices,
            &self.font,
            &self.textures,
        );
        let depth = depth_texture(&gpu.device, config.width, config.height);
        let width = config.width as f32;
        let height = config.height as f32;
        let mut state = WindowState {
            surface,
            window,
            config,
            depth,
            gpu,
            width,
            height,
            rendered_frames: 0,
            draw_ranges: initial_ranges,
        };
        self.apply_values_from_session(&mut state);
        self.state = Some(state);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        let Some(mut state) = self.state.take() else {
            return;
        };
        self.handle_window_event(event_loop, &mut state, event);
        self.state = Some(state);
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(state) = &self.state {
            state.window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.state = None;
    }
}

impl App {
    fn handle_window_event(&mut self, event_loop: &ActiveEventLoop, state: &mut WindowState, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                let state = &mut *state;
                state.config.width = size.width;
                state.config.height = size.height;
                state.width = size.width as f32;
                state.height = size.height as f32;
                state.surface.configure(&state.gpu.device, &state.config);
                state.depth = depth_texture(&state.gpu.device, size.width, size.height);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let previous = self.cursor;
                self.cursor = position;
                if self.dragging_paint && self.mode == Mode::Weights {
                    self.paint_at_cursor(state);
                } else if self.dragging_slider {
                    let x = position.x as f32;
                    let state = &mut *state;
                    if (TRACK_LEFT - 8.0..=TRACK_RIGHT + 8.0).contains(&x) {
                        let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                        self.set_current_value(self.selected, value);
                        self.apply_values_from_session(state);
                    }
                } else if self.dragging_mesh {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    self.yaw += dx * 0.01;
                    self.pitch = (self.pitch + dy * 0.01).clamp(-1.5, 1.5);
                } else if self.dragging_pan {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    let scale = 0.0026 / self.zoom;
                    self.pan_x -= dx * scale;
                    self.pan_y += dy * scale;
                }
            }
            WindowEvent::MouseInput { state: button_state, button, .. } => {
                if button_state == ElementState::Pressed {
                    let x = self.cursor.x as f32;
                    let y = self.cursor.y as f32;
                    if self.mode == Mode::Weights {
                        if button == MouseButton::Left {
                            if x <= PANEL_WIDTH && y >= LIST_TOP {
                                let row = ((y - LIST_TOP) / ROW_HEIGHT).floor() as usize;
                                let index = self.scroll + row;
                                let bone_count = self
                                    .editor
                                    .as_ref()
                                    .map(|e| e.bones().len())
                                    .unwrap_or(0);
                                if index < bone_count {
                                    self.paint_bone = index;
                                    let st = &mut *state;
                                    self.apply_values_from_session(st);
                                }
                            } else if x > PANEL_WIDTH {
                                self.dragging_paint = true;
                                self.paint_at_cursor(state);
                            }
                        } else if button == MouseButton::Right && x > PANEL_WIDTH {
                            self.dragging_mesh = true;
                        } else if button == MouseButton::Middle && x > PANEL_WIDTH {
                            self.dragging_pan = true;
                        }
                    } else if (button == MouseButton::Middle || button == MouseButton::Right)
                        && x > PANEL_WIDTH
                    {
                        self.dragging_pan = true;
                    } else if button == MouseButton::Left && x <= PANEL_WIDTH && y >= LIST_TOP {
                        let row = ((y - LIST_TOP) / ROW_HEIGHT).floor() as usize;
                        let index = self.scroll + row;
                        if index < self.session.slider_count() {
                            self.selected = index;
                            if x >= TRACK_LEFT - 8.0 {
                                self.push_history();
                                self.dragging_slider = true;
                                let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                                self.set_current_value(self.selected, value);
                            }
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                    } else if button == MouseButton::Left && x > PANEL_WIDTH {
                        self.dragging_mesh = true;
                    }
                } else {
                    self.dragging_slider = false;
                    self.dragging_paint = false;
                    self.dragging_mesh = false;
                    self.dragging_pan = false;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
                };
                if self.cursor.x as f32 > PANEL_WIDTH {
                    let factor = if dy > 0.0 { 1.1 } else if dy < 0.0 { 0.9 } else { 1.0 };
                    self.zoom = (self.zoom * factor).clamp(0.25, 6.0);
                    return;
                }
                let step = 3usize;
                if dy < 0.0 {
                    self.scroll = self.scroll.saturating_add(step);
                } else if dy > 0.0 {
                    self.scroll = self.scroll.saturating_sub(step);
                }
                let st = &*state;
                self.update_scroll(st);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let key = event.logical_key.clone();
                match &key {
                    Key::Named(NamedKey::Escape) => {
                        event_loop.exit();
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("q") => {
                        event_loop.exit();
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("f") => {
                        self.yaw = DEFAULT_YAW;
                        self.pitch = DEFAULT_PITCH;
                        self.pan_x = 0.0;
                        self.pan_y = 0.0;
                        self.zoom = 1.0;
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("b") => {
                        if let Some(mannequin) = &mut self.mannequin {
                            mannequin.visible = !mannequin.visible;
                            self.status = if mannequin.visible {
                                "mannequin body ON (preview only, never exported)".to_owned()
                            } else {
                                "mannequin body OFF".to_owned()
                            };
                        } else {
                            self.status =
                                "no mannequin body (start with --mannequin-set \"CBBE Body\")"
                                    .to_owned();
                        }
                        let st = &mut *state;
                        self.apply_values_from_session(st);
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("v") => {
                        if self.session.set().gen_weights {
                            self.small_mode = !self.small_mode;
                            self.status = if self.small_mode {
                                "showing small weights (_0)".to_owned()
                            } else {
                                "showing big weights (_1)".to_owned()
                            };
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        } else {
                            self.status = "set has no GenWeights variants".to_owned();
                        }
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("z") => {
                        if let Some(previous) = self.history.pop() {
                            let current = self.session.values_snapshot();
                            self.redo.push(current);
                            let (big, small) = previous;
                            self.session.restore_values(&big, &small);
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                        return;
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("y") => {
                        if let Some(next) = self.redo.pop() {
                            let current = self.session.values_snapshot();
                            self.history.push(current);
                            let (big, small) = next;
                            self.session.restore_values(&big, &small);
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                        return;
                    }
                    Key::Named(NamedKey::Tab) => {
                        self.mode = if self.mode == Mode::Sliders {
                            Mode::Weights
                        } else {
                            Mode::Sliders
                        };
                        self.scroll = 0;
                        self.dragging_slider = false;
                        self.dragging_paint = false;
                        self.status.clear();
                        let st = &*state;
                        self.update_scroll(st);
                        let st = &mut *state;
                        self.refresh_meshes(st);
                        self.apply_values_from_session(st);
                        return;
                    }
                    _ => {}
                }
                if self.mode == Mode::Weights {
                    let bone_count = self
                        .editor
                        .as_ref()
                        .map(|e| e.bones().len())
                        .unwrap_or(0);
                    match key {
                        Key::Named(NamedKey::ArrowUp) => {
                            if self.paint_bone > 0 {
                                self.paint_bone -= 1;
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if self.paint_bone + 1 < bone_count {
                                self.paint_bone += 1;
                            }
                        }
                        Key::Named(NamedKey::PageUp) => {
                            self.paint_bone = self.paint_bone.saturating_sub(5);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            self.paint_bone = (self.paint_bone + 5).min(bone_count.saturating_sub(1));
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            self.brush_strength = (self.brush_strength - 0.05).clamp(0.05, 1.0);
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            self.brush_strength = (self.brush_strength + 0.05).clamp(0.05, 1.0);
                        }
                        Key::Character(ref ch) if ch == "[" => {
                            self.brush_radius = (self.brush_radius - 5.0).clamp(5.0, 200.0);
                        }
                        Key::Character(ref ch) if ch == "]" => {
                            self.brush_radius = (self.brush_radius + 5.0).clamp(5.0, 200.0);
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("m") => {
                            self.paint_mode = match self.paint_mode.as_str() {
                                "add" => "subtract".to_owned(),
                                "subtract" => "set".to_owned(),
                                _ => "add".to_owned(),
                            };
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("s") => {
                            if let Some(editor) = &self.editor {
                                match editor.save(&self.weights_out) {
                                    Ok(report) => {
                                        self.status = format!(
                                            "saved {} ({} weighted verts)",
                                            self.weights_out.display(),
                                            report.weighted_vertices_after
                                        );
                                    }
                                    Err(error) => self.status = format!("save failed: {error}"),
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    let count = self.session.slider_count();
                    match key {
                        Key::Named(NamedKey::ArrowUp) => {
                            if self.selected > 0 {
                                self.selected -= 1;
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if self.selected + 1 < count {
                                self.selected += 1;
                            }
                        }
                        Key::Named(NamedKey::PageUp) => {
                            self.selected = self.selected.saturating_sub(5);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            self.selected = (self.selected + 5).min(count.saturating_sub(1));
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            self.push_history();
                            let value = (self.current_value(self.selected) - 1.0).clamp(0.0, 100.0);
                            self.set_current_value(self.selected, value);
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            self.push_history();
                            let value = (self.current_value(self.selected) + 1.0).clamp(0.0, 100.0);
                            self.set_current_value(self.selected, value);
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("s") => {
                            let (big_values, small_values) = self.session.values_snapshot();
                            let set = self.session.set();
                            let mut values = Vec::new();
                            for (index, slider) in set.sliders.iter().enumerate() {
                                if let Some(value) = big_values.get(index) {
                                    values.push((slider.name.clone(), *value, "big".to_owned()));
                                }
                                if set.gen_weights
                                    && let Some(value) = small_values.get(index)
                                {
                                    values.push((slider.name.clone(), *value, "small".to_owned()));
                                }
                            }
                            let preset = slider::Preset {
                                name: self.args.preset_save_name.clone(),
                                set: set.name.clone(),
                                values,
                            };
                            let path = slider::preset_save_path(&self.args.dir, &preset.name);
                            match slider::write_presets_file(&path, std::slice::from_ref(&preset)) {
                                Ok(()) => {
                                    self.status = format!(
                                        "saved preset '{}' ({} values) to {}",
                                        preset.name,
                                        preset.values.len(),
                                        path.display()
                                    );
                                    self.presets = slider::load_presets(&self.args.dir);
                                }
                                Err(error) => {
                                    self.status = format!("preset save failed: {error}");
                                }
                            }
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("r") => {
                            self.push_history();
                            self.session.reset_defaults();
                        }
                        Key::Character(ref ch)
                            if ch.eq_ignore_ascii_case("p") && !self.presets.is_empty() =>
                        {
                            let next = match self.preset_index {
                                Some(i) => (i + 1) % self.presets.len(),
                                None => 0,
                            };
                            self.push_history();
                            self.preset_index = Some(next);
                            self.session.reset_defaults();
                            let gen_weights = self.session.set().gen_weights;
                            let names: Vec<String> = self
                                .session
                                .set()
                                .sliders
                                .iter()
                                .map(|s| s.name.clone())
                                .collect();
                            for (name, value, size) in &self.presets[next].values {
                                if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                                    continue;
                                }
                                if size.eq_ignore_ascii_case("small") {
                                    if gen_weights {
                                        self.session.set_small_value_by_name(name, *value);
                                    }
                                } else {
                                    self.session.set_value_by_name(name, *value);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let st = &*state;
                self.update_scroll(st);
                let st = &mut *state;
                self.apply_values_from_session(st);
            }
            WindowEvent::RedrawRequested => {
                let state = &mut *state;
                self.update_scroll(state);
                self.render(state);
                if self.args.max_frames > 0 && state.rendered_frames >= self.args.max_frames {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

}

fn apply_setup(
    session: &mut MorphSession,
    presets: &[slider::Preset],
    preset_name: Option<&str>,
    values: &[(String, f32)],
) {
    if let Some(preset_name) = preset_name
        && let Some(found) = presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(preset_name))
    {
        for (name, value, size) in &found.values {
            if size.eq_ignore_ascii_case("small") {
                if session.set().gen_weights {
                    session.set_small_value_by_name(name, *value);
                }
            } else {
                session.set_value_by_name(name, *value);
            }
        }
    }
    for (name, value) in values {
        session.set_value_by_name(name, *value);
    }
}

fn load_textures_from_nif(
    nif_path: &Path,
    resolver: &AssetResolver,
    textures: &mut Vec<LoadedTexture>,
    map: &mut HashMap<String, usize>,
) {
    let Ok(nif) = NifFile::open(nif_path) else {
        return;
    };
    let names = nif.shape_names().unwrap_or_default();
    for (index, shape_name) in names.iter().enumerate() {
        let paths = nif.shape_texture_paths(index as u32).unwrap_or_default();
        let lower = |path: &&String| path.to_ascii_lowercase();
        let diffuse = paths
            .iter()
            .find(|path| lower(path).ends_with("_d.dds"))
            .or_else(|| {
                paths.iter().find(|path| {
                    let low = lower(path);
                    !low.ends_with("_n.dds") && !low.ends_with("_s.dds")
                })
            })
            .or_else(|| paths.first());
        let Some(relative) = diffuse else {
            continue;
        };
        match resolver.read(relative) {
            Ok(Some(bytes)) => match dds::decode_dds(&bytes) {
                Ok((width, height, rgba)) => {
                    let texture_index = textures.len();
                    textures.push(LoadedTexture {
                        width,
                        height,
                        rgba,
                    });
                    map.insert(shape_name.to_ascii_lowercase(), texture_index);
                }
                Err(error) => eprintln!("texture '{relative}': {error}"),
            },
            Ok(None) => eprintln!(
                "texture not found: '{relative}' (use --texture-dir <Data-map> or --texture-ba2 <archive.ba2>)"
            ),
            Err(error) => eprintln!("texture '{relative}': {error}"),
        }
    }
}

fn main() {
    let args = Args::parse();
    let dir = args.dir.clone();
    let sets = slider::load_slider_sets(&dir).expect("load slider sets");
    let set = sets
        .values()
        .find(|s| s.name.eq_ignore_ascii_case(&args.set))
        .unwrap_or_else(|| {
            eprintln!("slider set '{}' not found in {}", args.set, dir.display());
            std::process::exit(3);
        })
        .clone();
    let mut presets = slider::load_presets(&dir);
    if let Some(mannequin_dir) = args.mannequin_dir.as_deref()
        && mannequin_dir != dir
    {
        presets.extend(slider::load_presets(mannequin_dir));
    }
    if let Some(preset_name) = &args.preset
        && !presets
            .iter()
            .any(|preset| preset.name.eq_ignore_ascii_case(preset_name))
    {
        eprintln!("preset '{preset_name}' not found");
        std::process::exit(3);
    }
    let mut values: Vec<(String, f32)> = Vec::new();
    for pair in &args.values {
        let Some((name, value)) = pair.split_once('=') else {
            eprintln!("invalid --value '{pair}' (expected Name=Percent)");
            std::process::exit(2);
        };
        let value: f32 = value.parse().unwrap_or_else(|_| {
            eprintln!("invalid slider value '{value}'");
            std::process::exit(2);
        });
        values.push((name.trim().to_owned(), value));
    }
    let mut session = MorphSession::load(&dir, &set).expect("load source NIF/OSD");
    apply_setup(&mut session, &presets, args.preset.as_deref(), &values);

    let mannequin = if let Some(mannequin_name) = args.mannequin_set.as_deref() {
        let mannequin_dir = args.mannequin_dir.clone().unwrap_or_else(|| dir.clone());
        let mannequin_sets =
            slider::load_slider_sets(&mannequin_dir).expect("load mannequin slider sets");
        let mannequin_set = mannequin_sets
            .values()
            .find(|candidate| candidate.name.eq_ignore_ascii_case(mannequin_name))
            .unwrap_or_else(|| {
                eprintln!(
                    "mannequin slider set '{}' not found in {}",
                    mannequin_name,
                    mannequin_dir.display()
                );
                std::process::exit(3);
            })
            .clone();
        let mut mannequin_session =
            MorphSession::load(&mannequin_dir, &mannequin_set).expect("load mannequin NIF/OSD");
        apply_setup(
            &mut mannequin_session,
            &presets,
            args.preset.as_deref(),
            &values,
        );
        Some(Mannequin {
            session: mannequin_session,
            visible: !args.mannequin_hidden,
        })
    } else {
        None
    };

    // Preview textures: search explicit dirs/BA2s plus ancestors of the
    // BodySlide dir (a mod's Textures/ folder often sits above Tools/BodySlide).
    let mut texture_search_dirs = args.texture_dirs.clone();
    let mut ancestor = dir.clone();
    for _ in 0..4 {
        texture_search_dirs.push(ancestor.clone());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        ancestor = parent.to_path_buf();
    }
    let resolver = match AssetResolver::new(&texture_search_dirs, &args.texture_ba2s) {
        Ok(resolver) => Some(resolver),
        Err(error) => {
            eprintln!("texture resolver: {error}");
            None
        }
    };
    let mut textures: Vec<LoadedTexture> = Vec::new();
    let mut shape_textures: HashMap<String, usize> = HashMap::new();
    let mut mannequin_textures: HashMap<String, usize> = HashMap::new();
    if let Some(resolver) = &resolver {
        load_textures_from_nif(
            session.source_nif(),
            resolver,
            &mut textures,
            &mut shape_textures,
        );
        if let Some(mannequin) = &mannequin {
            load_textures_from_nif(
                mannequin.session.source_nif(),
                resolver,
                &mut textures,
                &mut mannequin_textures,
            );
        }
    }
    if textures.is_empty() {
        eprintln!(
            "preview textures: none loaded (use --texture-dir <Data-map> or --texture-ba2 <archive.ba2>)"
        );
    } else {
        eprintln!(
            "preview textures: {} loaded ({} outfit shape(s), {} mannequin shape(s))",
            textures.len(),
            shape_textures.len(),
            mannequin_textures.len()
        );
    }

    let paint_shape = args
        .paint_shape
        .clone()
        .or_else(|| set.shapes.first().map(|s| s.name.clone()))
        .unwrap_or_default();
    let editor = match WeightEditor::open(session.source_nif(), &paint_shape) {
        Ok(editor) => Some(editor),
        Err(error) => {
            eprintln!("weight painting unavailable: {error}");
            None
        }
    };
    let weights_out = args
        .weights_out
        .clone()
        .unwrap_or_else(|| PathBuf::from("studio_painted.nif"));
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App {
        args,
        session,
        presets,
        preset_index: None,
        selected: 0,
        scroll: 0,
        yaw: DEFAULT_YAW,
        pitch: DEFAULT_PITCH,
        pan_x: 0.0,
        pan_y: 0.0,
        zoom: 1.0,
        cursor: PhysicalPosition::new(0.0, 0.0),
        dragging_slider: false,
        dragging_paint: false,
        dragging_mesh: false,
        dragging_pan: false,
        state: None,
        mode: Mode::Sliders,
        editor,
        paint_bone: 0,
        brush_radius: 40.0,
        brush_strength: 0.5,
        paint_mode: "add".to_owned(),
        weights_out,
        status: String::new(),
        font: FontAtlas::load_default(),
        small_mode: false,
        history: Vec::new(),
        redo: Vec::new(),
        textures,
        shape_textures,
        mannequin,
        mannequin_textures,
    };
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("event loop failed: {error}");
        std::process::exit(1);
    }
}
