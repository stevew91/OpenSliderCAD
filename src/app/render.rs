//! Draws the model into a texture that the window then shows. It is drawn
//! again only when something about it changed.

use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::{RenderState, wgpu};
use glam::{Mat4, Vec3};

use crate::geom::drawing::{Drawing, VERTEX, corner_bytes};
use crate::geom::skin::Skin;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
const SCENE: u64 = 64 + 7 * 16;

/// All that a picture depends on besides the model.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub matrix: Mat4,
    pub axes: [Vec3; 3],
    /// How far lines are kept from faces.
    pub lift: f32,
    pub background: [f32; 4],
    pub plain: [f32; 4],
    pub edge: [f32; 4],
    pub grid: [f32; 4],
    /// The middle of the grid, its spacing and its reach.
    pub ground: [f32; 4],
    pub show_edges: bool,
    pub show_grid: bool,
}

struct Target {
    size: [u32; 2],
    many: wgpu::TextureView,
    depth: wgpu::TextureView,
    shown: wgpu::TextureView,
}

pub struct Renderer {
    state: RenderState,
    scene: wgpu::Buffer,
    group: wgpu::BindGroup,
    solid: wgpu::RenderPipeline,
    clear: wgpu::RenderPipeline,
    edges: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
    target: Option<Target>,
    id: Option<TextureId>,
    /// Solid corners, clear corners and edge ends, with their number.
    buffers: [Option<(wgpu::Buffer, u32)>; 3],
    /// Marked surfaces where they are seen, and faintly through the rest.
    marks: [Option<(wgpu::Buffer, u32)>; 2],
    through: wgpu::RenderPipeline,
    drawn: Option<Scene>,
}

impl Renderer {
    pub fn new(state: &RenderState) -> Self {
        let device = &state.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("viewport.wgsl"));
        let scene = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene"),
            size: SCENE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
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
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: scene.as_entire_binding() }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let part = [Some(wgpu::VertexBufferLayout {
            array_stride: VERTEX as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Unorm8x4],
        })];
        let edge = [Some(wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        })];
        let make = |name: &str,
                    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                    topology: wgpu::PrimitiveTopology,
                    write_depth: bool,
                    in_front: bool| {
            let entry = |stage: &str| format!("{name}_{stage}");
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(&entry("vertex")),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write_depth),
                    depth_compare: Some(if in_front { wgpu::CompareFunction::Always } else { wgpu::CompareFunction::LessEqual }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(&entry("fragment")),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::PrimitiveTopology::{LineList, TriangleList, TriangleStrip};
        Renderer {
            solid: make("part", &part, TriangleList, true, false),
            clear: make("part", &part, TriangleList, false, false),
            through: make("part", &part, TriangleList, false, true),
            edges: make("edge", &edge, LineList, false, false),
            grid: make("grid", &[], TriangleStrip, false, false),
            state: state.clone(),
            scene,
            group,
            target: None,
            id: None,
            buffers: [None, None, None],
            marks: [None, None],
            drawn: None,
        }
    }

    /// Takes a new model. False when it is too large for the graphics card.
    pub fn load(&mut self, d: &Drawing) -> bool {
        self.marks = [None, None];
        self.drawn = None;
        let mut all = true;
        for (slot, (bytes, stride)) in
            self.buffers.iter_mut().zip([(&d.solid, VERTEX), (&d.clear, VERTEX), (&d.edges, 12)])
        {
            *slot = upload(&self.state, bytes, stride);
            all &= slot.is_some() || bytes.is_empty();
        }
        all
    }

    /// Marks some of the model's surfaces.
    pub fn mark(&mut self, skin: &Skin, surfaces: &[u32], color: egui::Color32) {
        self.drawn = None;
        let [r, g, b, _] = color.to_array();
        for (slot, opacity) in self.marks.iter_mut().zip([215, 42]) {
            let mut bytes = Vec::new();
            for (corners, n) in skin.parts(surfaces) {
                corner_bytes(&mut bytes, corners, n, [r, g, b, opacity]);
            }
            *slot = upload(&self.state, &bytes, VERTEX);
        }
    }

    fn resize(&mut self, size: [u32; 2]) {
        let device = &self.state.device;
        let view = |format, samples, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("viewport"),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let none = wgpu::TextureUsages::empty();
        let target = Target {
            size,
            many: view(COLOR, SAMPLES, none),
            depth: view(DEPTH, SAMPLES, none),
            shown: view(COLOR, 1, wgpu::TextureUsages::TEXTURE_BINDING),
        };
        let mut egui = self.state.renderer.write();
        let filter = wgpu::FilterMode::Nearest;
        match self.id {
            Some(id) => egui.update_egui_texture_from_wgpu_texture(device, &target.shown, filter, id),
            None => self.id = Some(egui.register_native_texture(device, &target.shown, filter)),
        }
        self.target = Some(target);
        self.drawn = None;
    }

    /// The picture at `size` pixels.
    pub fn draw(&mut self, size: [u32; 2], scene: &Scene) -> Option<TextureId> {
        let limit = self.state.device.limits().max_texture_dimension_2d;
        let size = size.map(|v| v.clamp(1, limit));
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.resize(size);
        }
        if self.drawn.as_ref() == Some(scene) {
            return self.id;
        }
        let mut bytes = Vec::with_capacity(SCENE as usize);
        let mut put = |v: &[f32]| v.iter().for_each(|v| bytes.extend(v.to_le_bytes()));
        put(&scene.matrix.to_cols_array());
        scene.axes.iter().for_each(|a| put(&[a.x, a.y, a.z, scene.lift]));
        [scene.plain, scene.edge, scene.grid, scene.ground].iter().for_each(|v| put(v));
        self.state.queue.write_buffer(&self.scene, 0, &bytes);

        let target = self.target.as_ref()?;
        let mut encoder = self.state.device.create_command_encoder(&Default::default());
        let [r, g, b, a] = scene.background.map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewport"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.many,
                depth_slice: None,
                resolve_target: Some(&target.shown),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.group, &[]);
        draw(&mut pass, &self.solid, &self.buffers[0]);
        draw(&mut pass, &self.through, &self.marks[1]);
        draw(&mut pass, &self.clear, &self.marks[0]);
        if scene.show_edges {
            draw(&mut pass, &self.edges, &self.buffers[2]);
        }
        if scene.show_grid {
            pass.set_pipeline(&self.grid);
            pass.draw(0..4, 0..1);
        }
        draw(&mut pass, &self.clear, &self.buffers[1]);
        drop(pass);
        self.state.queue.submit([encoder.finish()]);
        self.drawn = Some(scene.clone());
        self.id
    }
}

/// None for nothing, and for more than the graphics card takes at once.
fn upload(state: &RenderState, bytes: &[u8], stride: usize) -> Option<(wgpu::Buffer, u32)> {
    if bytes.is_empty() || bytes.len() as u64 > state.device.limits().max_buffer_size {
        return None;
    }
    let buffer = state.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("model"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    state.queue.write_buffer(&buffer, 0, bytes);
    Some((buffer, (bytes.len() / stride) as u32))
}

fn draw(pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, buffer: &Option<(wgpu::Buffer, u32)>) {
    if let Some((b, n)) = buffer {
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, b.slice(..));
        pass.draw(0..*n, 0..1);
    }
}

/// A colour as the shader takes it.
pub fn rgba(c: egui::Color32) -> [f32; 4] {
    c.to_srgba_unmultiplied().map(|v| f32::from(v) / 255.0)
}
