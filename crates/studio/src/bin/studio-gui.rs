use std::path::PathBuf;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use clap::Parser;
use glam::{Mat4, Vec3};
use modsmith_studio::morph::MorphSession;
use modsmith_studio::slider;
use wgpu::util::DeviceExt;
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
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeshVertex {
    position: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    position: [f32; 2],
    color: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    mvp: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
}

// 5x7 pixel font, 5 columns per glyph, LSB = top row.
const GLYPHS: &[(char, [u8; 5])] = &[
    (' ', [0x00, 0x00, 0x00, 0x00, 0x00]),
    ('A', [0x7E, 0x11, 0x11, 0x11, 0x7E]),
    ('B', [0x7F, 0x49, 0x49, 0x49, 0x36]),
    ('C', [0x3E, 0x41, 0x41, 0x41, 0x22]),
    ('D', [0x7F, 0x41, 0x41, 0x22, 0x1C]),
    ('E', [0x7F, 0x49, 0x49, 0x49, 0x41]),
    ('F', [0x7F, 0x09, 0x09, 0x09, 0x01]),
    ('G', [0x3E, 0x41, 0x49, 0x49, 0x7A]),
    ('H', [0x7F, 0x08, 0x08, 0x08, 0x7F]),
    ('I', [0x00, 0x41, 0x7F, 0x41, 0x00]),
    ('J', [0x20, 0x40, 0x41, 0x3F, 0x01]),
    ('K', [0x7F, 0x08, 0x14, 0x22, 0x41]),
    ('L', [0x7F, 0x40, 0x40, 0x40, 0x40]),
    ('M', [0x7F, 0x02, 0x0C, 0x02, 0x7F]),
    ('N', [0x7F, 0x04, 0x08, 0x10, 0x7F]),
    ('O', [0x3E, 0x41, 0x41, 0x41, 0x3E]),
    ('P', [0x7F, 0x09, 0x09, 0x09, 0x06]),
    ('Q', [0x3E, 0x41, 0x51, 0x21, 0x5E]),
    ('R', [0x7F, 0x09, 0x19, 0x29, 0x46]),
    ('S', [0x46, 0x49, 0x49, 0x49, 0x31]),
    ('T', [0x01, 0x01, 0x7F, 0x01, 0x01]),
    ('U', [0x3F, 0x40, 0x40, 0x40, 0x3F]),
    ('V', [0x1F, 0x20, 0x40, 0x20, 0x1F]),
    ('W', [0x3F, 0x40, 0x38, 0x40, 0x3F]),
    ('X', [0x63, 0x14, 0x08, 0x14, 0x63]),
    ('Y', [0x07, 0x08, 0x70, 0x08, 0x07]),
    ('Z', [0x61, 0x51, 0x49, 0x45, 0x43]),
    ('0', [0x3E, 0x51, 0x49, 0x45, 0x3E]),
    ('1', [0x00, 0x42, 0x7F, 0x40, 0x00]),
    ('2', [0x42, 0x61, 0x51, 0x49, 0x46]),
    ('3', [0x21, 0x41, 0x45, 0x4B, 0x31]),
    ('4', [0x18, 0x14, 0x12, 0x7F, 0x10]),
    ('5', [0x27, 0x45, 0x45, 0x45, 0x39]),
    ('6', [0x3C, 0x4A, 0x49, 0x49, 0x30]),
    ('7', [0x01, 0x71, 0x09, 0x05, 0x03]),
    ('8', [0x36, 0x49, 0x49, 0x49, 0x36]),
    ('9', [0x06, 0x49, 0x49, 0x29, 0x1E]),
    ('.', [0x00, 0x00, 0x60, 0x00, 0x00]),
    ('-', [0x08, 0x08, 0x08, 0x08, 0x08]),
    ('_', [0x40, 0x40, 0x40, 0x40, 0x40]),
    ('=', [0x14, 0x14, 0x14, 0x14, 0x14]),
    ('/', [0x20, 0x10, 0x08, 0x04, 0x02]),
    (':', [0x00, 0x36, 0x36, 0x00, 0x00]),
    ('%', [0x23, 0x13, 0x08, 0x64, 0x62]),
];

fn glyph(c: char) -> [u8; 5] {
    let upper = if c.is_ascii_lowercase() {
        c.to_ascii_uppercase()
    } else {
        c
    };
    GLYPHS
        .iter()
        .find(|(ch, _)| *ch == upper)
        .map(|(_, data)| *data)
        .unwrap_or([0x7F, 0x41, 0x5D, 0x41, 0x7F]) // box for unknown chars
}

struct UiBuilder {
    vertices: Vec<UiVertex>,
}

impl UiBuilder {
    fn new() -> Self {
        Self { vertices: Vec::with_capacity(65536) }
    }

    fn ndc(x: f32, y: f32, width: f32, height: f32) -> [f32; 2] {
        [(x / width) * 2.0 - 1.0, 1.0 - (y / height) * 2.0]
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 3], screen: (f32, f32)) {
        let x0 = x;
        let y0 = y;
        let x1 = x + w;
        let y1 = y + h;
        let a = Self::ndc(x0, y0, screen.0, screen.1);
        let b = Self::ndc(x1, y0, screen.0, screen.1);
        let c = Self::ndc(x1, y1, screen.0, screen.1);
        let d = Self::ndc(x0, y1, screen.0, screen.1);
        for pos in [a, b, c, a, c, d] {
            self.vertices.push(UiVertex { position: pos, color });
        }
    }

    fn text(&mut self, text: &str, x: f32, y: f32, scale: f32, color: [f32; 3], screen: (f32, f32)) {
        let mut cursor = x;
        for ch in text.chars() {
            let bits = glyph(ch);
            for (col, column) in bits.iter().enumerate() {
                for row in 0..7 {
                    if column & (1 << row) != 0 {
                        self.rect(
                            cursor + col as f32 * scale,
                            y + row as f32 * scale,
                            scale + 0.3,
                            scale + 0.3,
                            color,
                            screen,
                        );
                    }
                }
            }
            cursor += 6.0 * scale;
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
}

struct GpuUi {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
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
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) normal: vec3<f32> };
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.clip = u.mvp * vec4<f32>(position, 1.0);
    out.normal = (u.model * vec4<f32>(normal, 0.0)).xyz;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let light = normalize(vec3<f32>(0.35, 0.65, 1.0));
    let diffuse = max(dot(n, light), 0.0);
    let rim = pow(1.0 - abs(n.z), 2.0);
    let base = vec3<f32>(0.32, 0.60, 0.70);
    let color = base * (0.16 + 0.84 * diffuse) + vec3<f32>(0.95, 0.48, 0.18) * rim * 0.3;
    return vec4<f32>(color, 1.0);
}
"#;

const UI_SHADER: &str = r#"
struct VsIn { @location(0) position: vec2<f32>, @location(1) color: vec3<f32> };
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) color: vec3<f32> };
@vertex fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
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

fn create_gpu(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat, session: &MorphSession) -> Gpu {
    let meshes = session.morphed_meshes();
    let mut vertices: Vec<MeshVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for mesh in &meshes {
        let base = vertices.len() as u32;
        for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
            vertices.push(MeshVertex { position: *p, normal: *n });
        }
        indices.extend(mesh.indices.iter().map(|i| i + base));
    }
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio uniforms"),
        size: std::mem::size_of::<Uniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio layout"),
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
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio bind group"),
        layout: &bind_group_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buffer.as_entire_binding() }],
    });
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
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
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
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("studio vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("studio indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let ui_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio ui shader"),
        source: wgpu::ShaderSource::Wgsl(UI_SHADER.into()),
    });
    let ui_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio ui layout"),
        bind_group_layouts: &[],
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
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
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

    Gpu {
        device,
        queue,
        mesh: GpuMesh {
            pipeline: mesh_pipeline,
            bind_group,
            uniform_buffer,
            vertex_buffer,
            index_buffer,
            index_count: indices.len() as u32,
        },
        ui: GpuUi { pipeline: ui_pipeline, buffer: ui_buffer },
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
    cursor: PhysicalPosition<f64>,
    dragging_slider: bool,
    dragging_mesh: bool,
    state: Option<WindowState>,
}

impl App {
    fn apply_values_from_session(&mut self, state: &mut WindowState) {
        let meshes = self.session.morphed_meshes();
        let mut vertices: Vec<MeshVertex> = Vec::new();
        for mesh in &meshes {
            for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
                vertices.push(MeshVertex { position: *p, normal: *n });
            }
        }
        state.gpu.queue.write_buffer(&state.gpu.mesh.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        let s = &self.session.set().sliders[self.selected];
        state.window.set_title(&format!(
            "ModSmith Studio — {} — {}: {:.0}%",
            self.session.set().name,
            s.name,
            self.session.value(self.selected)
        ));
    }

    fn update_scroll(&mut self, state: &WindowState) {
        let visible = ((state.height - LIST_TOP - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        let count = self.session.slider_count();
        let max_scroll = count.saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn build_ui(&self, state: &WindowState) -> Vec<UiVertex> {
        let mut ui = UiBuilder::new();
        let screen = (state.width, state.height);
        let count = self.session.slider_count();
        let visible = ((state.height - LIST_TOP - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        // Panel background
        ui.rect(0.0, 0.0, PANEL_WIDTH, state.height, [0.07, 0.08, 0.10], screen);
        ui.rect(PANEL_WIDTH - 2.0, 0.0, 2.0, state.height, [0.22, 0.26, 0.32], screen);
        // Header
        let title = format!("{}  {}/{}", self.session.set().name, self.selected + 1, count);
        ui.text(&title, 10.0, 10.0, 1.6, [0.95, 0.95, 0.95], screen);
        let sub = format!("VALUE {:.0}%  UP/DN SELECT  LT/RT ADJ  R RESET  P PRESET", self.session.value(self.selected));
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
            // Track
            let track_y = y + 11.0;
            let value = self.session.value(index).clamp(0.0, 100.0);
            ui.rect(TRACK_LEFT, track_y, TRACK_RIGHT - TRACK_LEFT, 6.0, [0.22, 0.25, 0.30], screen);
            let fill = (TRACK_RIGHT - TRACK_LEFT) * value / 100.0;
            ui.rect(TRACK_LEFT, track_y, fill, 6.0, [0.25, 0.75, 0.85], screen);
            ui.rect(TRACK_LEFT + fill - 2.0, track_y - 3.0, 4.0, 12.0, [1.0, 0.85, 0.35], screen);
        }
        // Footer hint
        ui.text(
            &format!("SHOWING {}-{} OF {}  |  DRAG SLIDER OR RIGHT SIDE TO ROTATE  ESC QUIT", self.scroll + 1, (self.scroll + visible).min(count), count),
            10.0,
            state.height - 22.0,
            1.2,
            [0.55, 0.62, 0.68],
            screen,
        );
        ui.vertices
    }

    fn render(&mut self, state: &mut WindowState) {
        let size = (state.width, state.height);
        let camera_aspect = (size.0 - PANEL_WIDTH).max(1.0) / size.1.max(1.0);
        // Fit mesh into the right-hand viewport.
        let meshes = self.session.morphed_meshes();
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
        let model = Mat4::from_scale(Vec3::splat(1.0 / radius))
            * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            * Mat4::from_rotation_y(self.yaw)
            * Mat4::from_rotation_x(self.pitch)
            * Mat4::from_translation(-center);
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 2.6), Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective_rh(45f32.to_radians(), camera_aspect, 0.05, 20.0);
        // Shift viewport to the right of the panel in NDC.
        let panel_ndc = (PANEL_WIDTH / state.width) * 2.0;
        let offset = Mat4::from_translation(Vec3::new(panel_ndc * 0.5, 0.0, 0.0));
        let mvp = offset * projection * view * model;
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
            pass.set_bind_group(0, &state.gpu.mesh.bind_group, &[]);
            pass.set_vertex_buffer(0, state.gpu.mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(state.gpu.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..state.gpu.mesh.index_count, 0, 0..1);
            pass.set_pipeline(&state.gpu.ui.pipeline);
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
        let gpu = create_gpu(device, queue, format, &self.session);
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
                if self.dragging_slider {
                    let x = position.x as f32;
                    let state = &mut *state;
                    if (TRACK_LEFT - 8.0..=TRACK_RIGHT + 8.0).contains(&x) {
                        let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                        self.session.set_value(self.selected, value);
                        self.apply_values_from_session(state);
                    }
                } else if self.dragging_mesh {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    self.yaw += dx * 0.01;
                    self.pitch = (self.pitch + dy * 0.01).clamp(-1.4, 1.4);
                }
            }
            WindowEvent::MouseInput { state: button_state, button: MouseButton::Left, .. } => {
                if button_state == ElementState::Pressed {
                    let x = self.cursor.x as f32;
                    let y = self.cursor.y as f32;
                    if x <= PANEL_WIDTH && y >= LIST_TOP {
                        let row = ((y - LIST_TOP) / ROW_HEIGHT).floor() as usize;
                        let index = self.scroll + row;
                        if index < self.session.slider_count() {
                            self.selected = index;
                            if x >= TRACK_LEFT - 8.0 {
                                self.dragging_slider = true;
                                let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                                self.session.set_value(self.selected, value);
                            }
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                    } else if x > PANEL_WIDTH {
                        self.dragging_mesh = true;
                    }
                } else {
                    self.dragging_slider = false;
                    self.dragging_mesh = false;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
                };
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
                let count = self.session.slider_count();
                let step = 1.0;
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Character(ref ch) if ch.eq_ignore_ascii_case("q") => event_loop.exit(),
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
                        let value = (self.session.value(self.selected) - step).clamp(0.0, 100.0);
                        self.session.set_value(self.selected, value);
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        let value = (self.session.value(self.selected) + step).clamp(0.0, 100.0);
                        self.session.set_value(self.selected, value);
                    }
                    Key::Character(ref ch) if ch.eq_ignore_ascii_case("r") => {
                        self.session.reset_defaults();
                    }
                    Key::Character(ref ch) if ch.eq_ignore_ascii_case("p") && !self.presets.is_empty() => {
                        let next = match self.preset_index {
                            Some(i) => (i + 1) % self.presets.len(),
                            None => 0,
                        };
                        self.preset_index = Some(next);
                        // Reset all non-toggle sliders to default, then apply preset values.
                        self.session.reset_defaults();
                        let names: Vec<String> = self.session.set().sliders.iter().map(|s| s.name.clone()).collect();
                        for (name, value, size) in &self.presets[next].values {
                            if size.eq_ignore_ascii_case("small") {
                                continue;
                            }
                            if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                                self.session.set_value_by_name(name, *value);
                            }
                        }
                    }
                    _ => {}
                }
                let state = &mut *state;
                self.update_scroll(state);
                let state = &mut *state;
                self.apply_values_from_session(state);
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
    let presets = slider::load_presets(&dir);
    let mut session = MorphSession::load(&dir, &set).expect("load source NIF/OSD");
    // The GUI keeps a fixed vertex/index buffer; zaps are applied by builds/TRI.
    session.set_zap_removal(false);
    if let Some(preset_name) = &args.preset {
        let found = presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(preset_name))
            .unwrap_or_else(|| {
                eprintln!("preset '{preset_name}' not found");
                std::process::exit(3);
            });
        for (name, value, size) in &found.values {
            if !size.eq_ignore_ascii_case("small") {
                session.set_value_by_name(name, *value);
            }
        }
    }
    for pair in &args.values {
        let Some((name, value)) = pair.split_once('=') else {
            eprintln!("invalid --value '{pair}' (expected Name=Percent)");
            std::process::exit(2);
        };
        let value: f32 = value.parse().unwrap_or_else(|_| {
            eprintln!("invalid slider value '{value}'");
            std::process::exit(2);
        });
        session.set_value_by_name(name.trim(), value);
    }
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App {
        args,
        session,
        presets,
        preset_index: None,
        selected: 0,
        scroll: 0,
        yaw: 0.55,
        pitch: -0.25,
        cursor: PhysicalPosition::new(0.0, 0.0),
        dragging_slider: false,
        dragging_mesh: false,
        state: None,
    };
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("event loop failed: {error}");
        std::process::exit(1);
    }
}
