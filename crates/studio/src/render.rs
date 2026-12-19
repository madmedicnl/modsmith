use std::path::Path;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::nif::Mesh;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Decoded RGBA diffuse texture used by the textured offscreen preview.
#[derive(Debug, Clone)]
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// One mesh with an optional diffuse texture.
#[derive(Debug, Clone)]
pub struct TexturedMesh {
    pub mesh: Mesh,
    pub texture: Option<Arc<TextureImage>>,
}

/// Camera framing for preview renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraView {
    /// Three-quarter angle used by the BodySlide/Outfit Studio previews.
    ThreeQuarter,
    /// Straight-on front view used by MenuMaker previews (NIF +Y faces the camera).
    Front,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    textured: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    mvp: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
}

struct DrawRange {
    first_index: u32,
    index_count: u32,
    bind_group: Option<usize>,
}

struct Scene {
    pipeline: wgpu::RenderPipeline,
    default_bind_group: wgpu::BindGroup,
    texture_bind_groups: Vec<wgpu::BindGroup>,
    _uniform_buffer: wgpu::Buffer,
    _default_texture: wgpu::Texture,
    _default_view: wgpu::TextureView,
    _texture_objects: Vec<wgpu::Texture>,
    _texture_views: Vec<wgpu::TextureView>,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    ranges: Vec<DrawRange>,
}

fn usable_texture(texture: Option<&TextureImage>) -> bool {
    texture.is_some_and(|texture| {
        texture.width > 0
            && texture.height > 0
            && texture.rgba.len() >= (texture.width as usize * texture.height as usize * 4)
    })
}

fn texture_has_cutout_alpha(texture: &TextureImage) -> bool {
    texture.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] < 128)
}

fn create_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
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
        pixels,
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
    (texture, view)
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    texture_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio textured bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(texture_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn build_scene(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target_format: wgpu::TextureFormat,
    meshes: &[(&Mesh, Option<&TextureImage>)],
    camera: CameraView,
) -> Scene {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut pending_ranges: Vec<(u32, u32, Option<&TextureImage>)> = Vec::new();
    for (mesh, texture) in meshes {
        let base = vertices.len() as u32;
        let first_index = indices.len() as u32;
        let texture = texture.filter(|texture| usable_texture(Some(texture)));
        let has_uv = mesh.uvs.len() == mesh.positions.len() && !mesh.uvs.is_empty();
        let use_texture = texture.is_some() && has_uv;
        let textured = if use_texture {
            if texture.is_some_and(texture_has_cutout_alpha) {
                2.0
            } else {
                1.0
            }
        } else {
            0.0
        };
        for (index, (position, normal)) in mesh.positions.iter().zip(&mesh.normals).enumerate() {
            let uv = if use_texture {
                mesh.uvs.get(index).copied().unwrap_or([0.0, 0.0])
            } else {
                [0.0, 0.0]
            };
            vertices.push(Vertex {
                position: *position,
                normal: *normal,
                uv,
                textured,
            });
        }
        indices.extend(mesh.indices.iter().map(|index| index + base));
        if !mesh.indices.is_empty() {
            pending_ranges.push((
                first_index,
                mesh.indices.len() as u32,
                if use_texture { texture } else { None },
            ));
        }
    }
    assert!(!vertices.is_empty() && !indices.is_empty(), "no geometry");

    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for vertex in &vertices {
        let p = Vec3::from(vertex.position);
        min = min.min(p);
        max = max.max(p);
    }
    let center = (min + max) * 0.5;
    let radius = ((max - min).length() * 0.5).max(1e-3);

    let orientation = match camera {
        CameraView::ThreeQuarter => {
            Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
                * Mat4::from_rotation_x(-0.25)
                * Mat4::from_rotation_y(0.55)
        }
        CameraView::Front => {
            Mat4::from_rotation_y(std::f32::consts::PI)
                * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
        }
    };
    let model =
        Mat4::from_scale(Vec3::splat(1.0 / radius)) * orientation * Mat4::from_translation(-center);
    let aspect = 4.0 / 3.0;
    let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 2.6), Vec3::ZERO, Vec3::Y);
    let projection = Mat4::perspective_rh(45f32.to_radians(), aspect, 0.05, 20.0);
    let mvp = projection * view * model;
    let uniforms = Uniforms {
        mvp: mvp.to_cols_array_2d(),
        model: model.to_cols_array_2d(),
    };

    let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("studio uniforms"),
        contents: bytemuck::bytes_of(&uniforms),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio textured layout"),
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
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio preview sampler"),
        // FO4 meshes can use UVs crossing the 0..1 tile edge; wrap like the game.
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (default_texture, default_view) = create_texture(
        device,
        queue,
        "studio fallback texture",
        1,
        1,
        &[255, 255, 255, 255],
    );
    let default_bind_group = create_bind_group(
        device,
        &bind_group_layout,
        &uniform_buffer,
        &default_view,
        &sampler,
    );
    let mut texture_objects = Vec::new();
    let mut texture_views = Vec::new();
    let mut texture_bind_groups = Vec::new();
    let mut ranges = Vec::with_capacity(pending_ranges.len());
    for (first_index, index_count, texture) in pending_ranges {
        let bind_group = if let Some(texture) = texture {
            let (texture_object, view) = create_texture(
                device,
                queue,
                "studio diffuse texture",
                texture.width,
                texture.height,
                &texture.rgba,
            );
            let group =
                create_bind_group(device, &bind_group_layout, &uniform_buffer, &view, &sampler);
            let index = texture_bind_groups.len();
            texture_objects.push(texture_object);
            texture_views.push(view);
            texture_bind_groups.push(group);
            Some(index)
        } else {
            None
        };
        ranges.push(DrawRange {
            first_index,
            index_count,
            bind_group,
        });
    }
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio textured shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio textured pipeline layout"),
        bind_group_layouts: &[&bind_group_layout],
        push_constant_ranges: &[],
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("studio textured pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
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
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("studio vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("studio indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    Scene {
        pipeline,
        default_bind_group,
        texture_bind_groups,
        _uniform_buffer: uniform_buffer,
        _default_texture: default_texture,
        _default_view: default_view,
        _texture_objects: texture_objects,
        _texture_views: texture_views,
        vertex_buffer,
        index_buffer,
        ranges,
    }
}

impl Scene {
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("studio pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.04,
                        g: 0.05,
                        b: 0.07,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for range in &self.ranges {
            let bind_group = range
                .bind_group
                .and_then(|index| self.texture_bind_groups.get(index))
                .unwrap_or(&self.default_bind_group);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw_indexed(
                range.first_index..range.first_index + range.index_count,
                0,
                0..1,
            );
        }
    }
}

const SHADER: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(0) @binding(2) var diffuse_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) textured: f32,
};
@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) textured: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = u.mvp * vec4<f32>(position, 1.0);
    out.normal = (u.model * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    out.textured = textured;
    return out;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(diffuse_tex, diffuse_sampler, in.uv);
    if in.textured > 1.5 && sampled.a < 0.5 {
        discard;
    }
    let n = normalize(in.normal);
    let light = normalize(vec3<f32>(0.35, 0.65, 1.0));
    let diffuse = max(dot(n, light), 0.0);
    let rim = pow(1.0 - abs(n.z), 2.0);
    let base = mix(vec3<f32>(0.32, 0.60, 0.70), sampled.rgb, step(0.5, in.textured));
    let color = base * (0.55 + 0.45 * diffuse) + vec3<f32>(0.95, 0.48, 0.18) * rim * 0.06;
    return vec4<f32>(color, 1.0);
}
"#;

fn depth_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("studio depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn render_scene_to_rgba(
    meshes: &[(&Mesh, Option<&TextureImage>)],
    width: u32,
    height: u32,
    camera: CameraView,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("studio offscreen"),
        ..Default::default()
    }))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let scene = build_scene(&device, &queue, format, meshes, camera);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("studio offscreen color"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let depth = depth_texture(&device, width, height);
    let padded_row = (width * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio readback"),
        size: padded_row as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    scene.draw(&mut encoder, &view, &depth);
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let data = slice.get_mapped_range();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height as usize {
        let start = row * padded_row as usize;
        pixels.extend_from_slice(&data[start..start + width as usize * 4]);
    }
    drop(data);
    readback.unmap();
    Ok(pixels)
}

/// Render meshes offscreen with wgpu (Vulkan on Linux) and return RGBA pixels
/// (top-left origin, 4 bytes per pixel).
pub fn render_meshes_to_rgba(
    meshes: &[Mesh],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let pairs: Vec<(&Mesh, Option<&TextureImage>)> =
        meshes.iter().map(|mesh| (mesh, None)).collect();
    render_scene_to_rgba(&pairs, width, height, CameraView::ThreeQuarter)
}

/// Render textured meshes offscreen (diffuse textures + optional alpha cutout)
/// and return RGBA pixels (top-left origin, 4 bytes per pixel).
pub fn render_textured_meshes_to_rgba(
    meshes: &[TexturedMesh],
    width: u32,
    height: u32,
    camera: CameraView,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let pairs: Vec<(&Mesh, Option<&TextureImage>)> = meshes
        .iter()
        .map(|mesh| (&mesh.mesh, mesh.texture.as_deref()))
        .collect();
    render_scene_to_rgba(&pairs, width, height, camera)
}

fn write_png(
    pixels: &[u8],
    width: u32,
    height: u32,
    out: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::File::create(out)?;
    let mut png = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(pixels)?;
    Ok(())
}

/// Render meshes offscreen with wgpu (Vulkan on Linux) and write a PNG.
pub fn render_meshes_to_png(
    meshes: &[Mesh],
    width: u32,
    height: u32,
    out: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let pixels = render_meshes_to_rgba(meshes, width, height)?;
    write_png(&pixels, width, height, out)
}

/// Render textured meshes offscreen and write a PNG.
pub fn render_textured_meshes_to_png(
    meshes: &[TexturedMesh],
    width: u32,
    height: u32,
    camera: CameraView,
    out: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let pixels = render_textured_meshes_to_rgba(meshes, width, height, camera)?;
    write_png(&pixels, width, height, out)
}
