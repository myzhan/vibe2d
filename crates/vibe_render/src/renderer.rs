use std::cell::RefCell;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
use wgpu::util::DeviceExt;

use crate::shader::{ShaderId, ShaderRegistry};
use crate::texture::{RenderTarget, Texture, TextureId};

/// Full WGSL source for the built-in sprite pipeline: the shared preamble
/// (vertex stage + bindings) concatenated with the default fragment shader.
const DEFAULT_SPRITE_SHADER: &str = concat!(
    include_str!("shader_common.wgsl"),
    include_str!("sprite.wgsl")
);

// Rendering onto a transparent attachment stores premultiplied RGB. Recover
// straight RGB before passing that color to the regular sprite blend state.
const TARGET_SPRITE_SHADER: &str = concat!(
    include_str!("shader_common.wgsl"),
    r#"
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(t_texture, t_sampler, in.tex_coords);
    return vec4<f32>(color.rgb / max(color.a, 0.00001), color.a) * in.color;
}
"#
);

// Tracy zone marker: a scoped span guard under `profiling` (native only),
// otherwise a no-op. `render` compiles for wasm too, where `tracy_client` is
// unavailable, so the active arms also exclude wasm. With `profiling-callstacks`
// each zone also captures a Rust call stack (extra per-frame overhead), which is
// the only way to see per-frame Rust stacks on macOS (no sampling backend there).
#[cfg(all(
    feature = "profiling-callstacks",
    feature = "profiling",
    not(target_arch = "wasm32")
))]
macro_rules! zone {
    ($name:expr) => {
        let _tracy_zone = tracy_client::span!($name, 32);
    };
}
#[cfg(all(
    not(feature = "profiling-callstacks"),
    feature = "profiling",
    not(target_arch = "wasm32")
))]
macro_rules! zone {
    ($name:expr) => {
        let _tracy_zone = tracy_client::span!($name);
    };
}
#[cfg(not(all(feature = "profiling", not(target_arch = "wasm32"))))]
macro_rules! zone {
    ($name:expr) => {};
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpriteVertex {
    position: [f32; 2],
    tex_coords: [f32; 2],
    color: [f32; 4],
}

/// Draw command queued for the current frame.
///
/// Implements [`Default`] so call sites can use `..Default::default()` and stay
/// source-compatible when fields are added.
#[derive(Clone, Copy, Default)]
pub struct DrawCommand {
    pub texture_id: crate::TextureId,
    pub src_rect: [f32; 4], // x, y, w, h in UV coordinates (0..1)
    pub dst_rect: [f32; 4], // x, y, w, h in virtual pixels
    pub color: [f32; 4],
    pub flip_x: bool,
    pub flip_y: bool,
    /// Painter's-algorithm layer. Lower layers draw first (behind).
    ///
    /// Within a single layer, **submission order is preserved** — the sort is
    /// stable and keys on `layer` alone. That is deliberate: sorting by texture
    /// inside a layer would batch better but would silently reorder overlapping
    /// sprites, making "which one is on top" depend on which texture they happen
    /// to use. Group your draws by texture yourself if you want fewer batches.
    pub layer: i32,
    /// Optional scissor rectangle in **virtual** pixels (x, y, w, h).
    ///
    /// Draws are clipped to this rect. `None` means no clipping. A change of clip
    /// forces a batch break, so use it for the handful of things that need it
    /// (partially-grown sprites: vines, laser beams, rising platforms) rather
    /// than per-sprite.
    pub clip: Option<[f32; 4]>,
    /// Rotation in radians, clockwise, about the destination rect's centre.
    ///
    /// Costs four extra multiply-adds per vertex, and only when non-zero — the
    /// axis-aligned fast path is preserved for the overwhelming majority of
    /// sprites. Rotation does **not** affect batching.
    pub rotation: f32,
    /// Render pipeline to draw this command through.
    ///
    /// [`ShaderId::DEFAULT`] (0) is the built-in sprite shader. A custom shader
    /// returned by [`Renderer::create_fragment_shader`] makes the batcher break
    /// on a change of this id (like it already does for texture and clip) and the
    /// renderer `set_pipeline` + rebind the shader's uniform group at that point.
    pub shader_id: ShaderId,
}

/// The 2D renderer. Batches sprite draws and submits to GPU each frame.
///
/// `device`, `queue`, and `texture_bind_group_layout` are wrapped in [`Arc`]
/// so that subsystems like [`crate::Font`]'s lazy glyph atlas can hold cheap
/// references and upload pixel data outside the render path.
pub struct Renderer {
    pub device: Arc<wgpu::Device>,
    pub queue: Arc<wgpu::Queue>,
    /// Presentable surface, available for windowed and browser renderers.
    pub surface: Option<wgpu::Surface<'static>>,
    pub surface_config: wgpu::SurfaceConfiguration,
    pub pipeline: wgpu::RenderPipeline,
    target_pipeline: wgpu::RenderPipeline,
    pub texture_bind_group_layout: Arc<wgpu::BindGroupLayout>,
    pub projection_bind_group: wgpu::BindGroup,
    pub projection_buffer: wgpu::Buffer,
    /// Bind group layout for group(2) — the per-shader uniform block. Shared by
    /// the built-in pipeline and every custom shader.
    pub uniform_bind_group_layout: Arc<wgpu::BindGroupLayout>,
    /// Pipeline layout (projection + texture + uniforms) reused by the built-in
    /// and all custom pipelines; only the fragment module differs.
    pipeline_layout: wgpu::PipelineLayout,
    /// Uniform buffer + bind group for the built-in pipeline. The default
    /// fragment shader ignores it, but the shared layout requires it to be bound.
    _default_uniform_buffer: wgpu::Buffer,
    default_uniform_bind_group: wgpu::BindGroup,
    /// Custom fragment shaders registered by games (id = index + 1). Behind a
    /// `RefCell` so `create_fragment_shader` can take `&self` (it is called from
    /// `Game::new`, which only has an immutable `&Renderer`).
    pub(crate) custom_shaders: ShaderRegistry,
    /// Reference instant for the auto-advanced `ShaderUniforms::time`.
    pub(crate) frame_start: Instant,
    draw_commands: Vec<DrawCommand>,
    offscreen_passes: Vec<OffscreenPass>,
    offscreen_vertices: Vec<wgpu::Buffer>,
    active_target: Option<RenderTarget>,
    target_sources: Vec<RenderTarget>,
    postprocess: Option<ShaderId>,
    postprocess_target: Option<RenderTarget>,
    postprocess_vertices: wgpu::Buffer,
    frame_prepared: bool,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    pub virtual_width: f32,
    pub virtual_height: f32,
    /// Latches so the per-frame overflow warning is emitted once, not 60×/second.
    sprite_overflow_warned: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pending_screenshot: Option<std::path::PathBuf>,
}

const MAX_SPRITES: usize = 10_000;
const VERTICES_PER_SPRITE: usize = 4;
const INDICES_PER_SPRITE: usize = 6;

struct OffscreenPass {
    target: RenderTarget,
    clear_color: [f32; 4],
    commands: Vec<DrawCommand>,
}

impl Renderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface: wgpu::Surface<'static>,
        surface_config: wgpu::SurfaceConfiguration,
        virtual_width: f32,
        virtual_height: f32,
    ) -> Self {
        Self::new_with_surface(
            device,
            queue,
            Some(surface),
            surface_config,
            virtual_width,
            virtual_height,
        )
    }

    /// Create a renderer for asset uploads and on-demand offscreen PNG capture.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_headless(
        device: wgpu::Device,
        queue: wgpu::Queue,
        virtual_width: f32,
        virtual_height: f32,
    ) -> Self {
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            width: virtual_width as u32,
            height: virtual_height as u32,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: Vec::new(),
            desired_maximum_frame_latency: 2,
        };
        Self::new_with_surface(device, queue, None, config, virtual_width, virtual_height)
    }

    fn new_with_surface(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface: Option<wgpu::Surface<'static>>,
        surface_config: wgpu::SurfaceConfiguration,
        virtual_width: f32,
        virtual_height: f32,
    ) -> Self {
        let device = Arc::new(device);
        let queue = Arc::new(queue);

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("texture_bind_group_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            multisampled: false,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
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

        // Projection uniform (orthographic matrix)
        let projection = orthographic_projection(virtual_width, virtual_height);
        let projection_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("projection_buffer"),
            contents: bytemuck::cast_slice(&projection),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let projection_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("projection_bind_group_layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let projection_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            layout: &projection_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: projection_buffer.as_entire_binding(),
            }],
            label: Some("projection_bind_group"),
        });

        // group(2): per-shader uniforms — one shared layout for the built-in
        // pipeline and every custom shader, so switching pipelines only ever
        // changes the fragment module, never the bind group contract.
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("uniform_bind_group_layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        // Zeroed uniform block for the built-in pipeline. Its fragment shader
        // ignores the block, but the shared layout requires it to be bound.
        let default_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("default_uniform_buffer"),
            contents: bytemuck::bytes_of(&crate::shader::ShaderUniforms::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let default_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: default_uniform_buffer.as_entire_binding(),
            }],
            label: Some("default_uniform_bind_group"),
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sprite_shader"),
            source: wgpu::ShaderSource::Wgsl(DEFAULT_SPRITE_SHADER.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite_pipeline_layout"),
            bind_group_layouts: &[
                &projection_bind_group_layout,
                &texture_bind_group_layout,
                &uniform_bind_group_layout,
            ],
            push_constant_ranges: &[],
        });

        let pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            surface_config.format,
            &shader,
            "sprite_pipeline",
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );
        let target_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("target_sprite_shader"),
            source: wgpu::ShaderSource::Wgsl(TARGET_SPRITE_SHADER.into()),
        });
        let target_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            surface_config.format,
            &target_shader,
            "target_sprite_pipeline",
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );
        let postprocess_vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("postprocess_quad"),
            contents: bytemuck::cast_slice(&sprite_vertices(&[DrawCommand {
                src_rect: [0.0, 0.0, 1.0, 1.0],
                dst_rect: [0.0, 0.0, virtual_width, virtual_height],
                color: [1.0; 4],
                ..Default::default()
            }])),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprite_vertex_buffer"),
            size: (MAX_SPRITES * VERTICES_PER_SPRITE * std::mem::size_of::<SpriteVertex>())
                as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Pre-generate index buffer (0,1,2, 2,3,0 pattern for each quad)
        let mut indices = Vec::with_capacity(MAX_SPRITES * INDICES_PER_SPRITE);
        for i in 0..MAX_SPRITES as u16 {
            let base = i * 4;
            indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 3, base]);
        }
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sprite_index_buffer"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        Self {
            device,
            queue,
            surface,
            surface_config,
            pipeline,
            target_pipeline,
            texture_bind_group_layout: Arc::new(texture_bind_group_layout),
            projection_bind_group,
            projection_buffer,
            uniform_bind_group_layout: Arc::new(uniform_bind_group_layout),
            pipeline_layout,
            _default_uniform_buffer: default_uniform_buffer,
            default_uniform_bind_group,
            custom_shaders: RefCell::new(Vec::new()),
            frame_start: Instant::now(),
            draw_commands: Vec::with_capacity(256),
            offscreen_passes: Vec::new(),
            offscreen_vertices: Vec::new(),
            active_target: None,
            target_sources: Vec::new(),
            postprocess: None,
            postprocess_target: None,
            postprocess_vertices,
            frame_prepared: false,
            sprite_overflow_warned: false,
            vertex_buffer,
            index_buffer,
            virtual_width,
            virtual_height,
            #[cfg(not(target_arch = "wasm32"))]
            pending_screenshot: None,
        }
    }

    /// Build a render pipeline that draws through the shared vertex layout and
    /// the (projection, texture, uniform) bind group layout, using `module`'s
    /// `vs_main` / `fs_main` entry points. Reused for the built-in sprite shader
    /// and every custom shader, so they are guaranteed to be batch-compatible.
    pub(crate) fn build_pipeline(
        &self,
        label: &str,
        module: &wgpu::ShaderModule,
        blend: Option<wgpu::BlendState>,
    ) -> wgpu::RenderPipeline {
        create_pipeline(
            &self.device,
            &self.pipeline_layout,
            self.surface_config.format,
            module,
            label,
            blend,
        )
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.surface_config);
            }
        }
    }

    /// Returns the maximum supported texture dimension for this device.
    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Queue a sprite draw command for this frame.
    pub fn draw_sprite(&mut self, cmd: DrawCommand) {
        self.draw_commands.push(cmd);
    }

    /// Create a reusable color attachment that can be sampled as a sprite.
    /// Drawing still uses the game's virtual coordinates, scaled to this size.
    pub fn create_render_target(
        &self,
        label: &str,
        width: u32,
        height: u32,
    ) -> Result<RenderTarget> {
        let limit = self.max_texture_dimension();
        ensure!(
            width > 0 && height > 0 && width <= limit && height <= limit,
            "render target dimensions {width} by {height} must be within 1..={limit}",
        );
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_config.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        Ok(RenderTarget {
            texture: Arc::new(Texture::bind(
                &self.device,
                &self.texture_bind_group_layout,
                texture,
                label,
            )),
            device: Arc::clone(&self.device),
        })
    }

    #[doc(hidden)]
    pub fn record_render_target(
        &mut self,
        target: &RenderTarget,
        clear_color: [f32; 4],
        draw: impl FnOnce(&mut Self),
    ) -> Result<()> {
        self.check_render_target(target)?;
        ensure!(
            self.active_target.is_none(),
            "render target passes cannot be nested"
        );
        let main_commands = std::mem::take(&mut self.draw_commands);
        self.active_target = Some(target.clone());
        draw(self);
        self.active_target = None;
        let mut commands = std::mem::replace(&mut self.draw_commands, main_commands);
        enforce_sprite_cap(&mut commands, &mut self.sprite_overflow_warned);
        sort_by_layer(&mut commands);
        let [r, g, b, a] = clear_color;
        self.offscreen_passes.push(OffscreenPass {
            target: target.clone(),
            clear_color: [r * a, g * a, b * a, a],
            commands,
        });
        Ok(())
    }

    #[doc(hidden)]
    pub fn draw_render_target(
        &mut self,
        target: &RenderTarget,
        mut command: DrawCommand,
    ) -> Result<()> {
        self.check_render_target(target)?;
        ensure!(
            !self
                .active_target
                .as_ref()
                .is_some_and(|current| current.same_texture(target)),
            "cannot sample a render target in its own pass",
        );
        let index = match self
            .target_sources
            .iter()
            .position(|source| source.same_texture(target))
        {
            Some(index) => index,
            None => {
                let index = self.target_sources.len();
                self.target_sources.push(target.clone());
                index
            }
        };
        // Source handles occupy the opposite end from the zero-based asset IDs
        // and only live for this frame.
        command.texture_id = TextureId(usize::MAX - index);
        self.draw_sprite(command);
        Ok(())
    }

    fn check_render_target(&self, target: &RenderTarget) -> Result<()> {
        ensure!(
            Arc::ptr_eq(&self.device, &target.device),
            "render target belongs to another renderer device"
        );
        Ok(())
    }

    /// Apply a custom shader to the game and UI after they are drawn.
    /// Passing the default shader disables postprocessing for this frame.
    pub fn set_postprocess_shader(&mut self, shader: ShaderId) -> Result<()> {
        ensure!(
            self.active_target.is_none(),
            "postprocessing can only be set for the main pass"
        );
        if shader.is_default() {
            self.postprocess = None;
            return Ok(());
        }
        {
            let mut shaders = self.custom_shaders.borrow_mut();
            let entry = shaders
                .get_mut(shader.0 - 1)
                .ok_or_else(|| anyhow::anyhow!("unknown postprocessing shader"))?;
            if entry.postprocess_pipeline.is_none() {
                entry.postprocess_pipeline =
                    Some(self.build_pipeline("postprocess_pipeline", &entry.module, None));
            }
        }
        if self.postprocess_target.is_none() {
            self.postprocess_target = Some(self.create_render_target(
                "postprocess_source",
                self.virtual_width as u32,
                self.virtual_height as u32,
            )?);
        }
        self.postprocess = Some(shader);
        Ok(())
    }

    fn prepare_frame(&mut self, textures: &[&Texture]) {
        if self.frame_prepared {
            return;
        }
        self.advance_shader_time();
        enforce_sprite_cap(&mut self.draw_commands, &mut self.sprite_overflow_warned);
        sort_by_layer(&mut self.draw_commands);
        let vertices = sprite_vertices(&self.draw_commands);
        if !vertices.is_empty() {
            self.queue
                .write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        }
        // Submit user targets once, then let the window and screenshot both
        // read the same outputs. Re-running a pass that reads an older target
        // before it is overwritten later in the frame could change the result.
        if !self.offscreen_passes.is_empty() {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_targets_encoder"),
                });
            let mut vertex_slot = 0;
            for pass in &self.offscreen_passes {
                let mut output = begin_color_pass(
                    &mut encoder,
                    &pass.target.texture.view,
                    "user_render_target",
                    pass.clear_color,
                );
                if pass.commands.is_empty() {
                    continue;
                }
                let vertices = sprite_vertices(&pass.commands);
                let bytes = bytemuck::cast_slice(&vertices);
                if self
                    .offscreen_vertices
                    .get(vertex_slot)
                    .is_none_or(|buffer| buffer.size() < bytes.len() as u64)
                {
                    let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("target_sprite_vertices"),
                        size: bytes.len().next_power_of_two() as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    if let Some(slot) = self.offscreen_vertices.get_mut(vertex_slot) {
                        *slot = buffer;
                    } else {
                        self.offscreen_vertices.push(buffer);
                    }
                }
                let buffer = &self.offscreen_vertices[vertex_slot];
                self.queue.write_buffer(buffer, 0, bytes);
                self.execute_draw_commands(
                    &mut output,
                    textures,
                    pass.target.size(),
                    &pass.commands,
                    buffer,
                );
                vertex_slot += 1;
            }
            self.queue.submit(std::iter::once(encoder.finish()));
        }
        self.frame_prepared = true;
    }

    /// Request a screenshot to be captured on the next render.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn request_screenshot(&mut self, path: impl Into<std::path::PathBuf>) {
        self.pending_screenshot = Some(path.into());
    }

    /// Render queued commands to a surface or capture an offscreen screenshot.
    pub fn render(&mut self, clear_color: [f32; 4], textures: &[&Texture]) -> Result<()> {
        zone!("gpu_submit");
        let result = self.present_frame(clear_color, textures);
        self.draw_commands.clear();
        self.offscreen_passes.clear();
        self.target_sources.clear();
        self.postprocess = None;
        self.frame_prepared = false;
        result
    }

    fn present_frame(&mut self, clear_color: [f32; 4], textures: &[&Texture]) -> Result<()> {
        if let Some(surface) = &self.surface {
            let output = surface.get_current_texture()?;
            let view = output
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            self.prepare_frame(textures);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_encoder"),
                });
            self.encode_frame(
                &mut encoder,
                &view,
                [self.surface_config.width, self.surface_config.height],
                clear_color,
                textures,
            );
            self.queue.submit(std::iter::once(encoder.finish()));
            output.present();
        }

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(screenshot_path) = self.pending_screenshot.take() {
            self.prepare_frame(textures);
            self.capture_screenshot(clear_color, textures, &screenshot_path);
        }
        Ok(())
    }

    fn encode_frame(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        size: [u32; 2],
        clear_color: [f32; 4],
        textures: &[&Texture],
    ) {
        let shaders = self.custom_shaders.borrow();
        let effect = self
            .postprocess
            .and_then(|shader| shaders.get(shader.0 - 1));
        if let Some((effect, target)) = effect.zip(self.postprocess_target.as_ref()) {
            {
                let mut scene = begin_color_pass(
                    encoder,
                    &target.texture.view,
                    "postprocess_scene",
                    clear_color,
                );
                self.execute_draw_commands(
                    &mut scene,
                    textures,
                    target.size(),
                    &self.draw_commands,
                    &self.vertex_buffer,
                );
            }
            let mut output = begin_color_pass(encoder, view, "postprocess_output", clear_color);
            if let Some(pipeline) = &effect.postprocess_pipeline {
                output.set_pipeline(pipeline);
                output.set_bind_group(0, &self.projection_bind_group, &[]);
                output.set_bind_group(1, &target.texture.bind_group, &[]);
                output.set_bind_group(2, &effect.bind_group, &[]);
                output.set_vertex_buffer(0, self.postprocess_vertices.slice(..));
                output.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
                output.draw_indexed(0..6, 0, 0..1);
            }
        } else {
            let mut output = begin_color_pass(encoder, view, "sprite_render_pass", clear_color);
            self.execute_draw_commands(
                &mut output,
                textures,
                size,
                &self.draw_commands,
                &self.vertex_buffer,
            );
        }
    }

    /// Execute batched draw commands on a render pass.
    /// `size` is the attachment size, used when scaling scissor rectangles.
    fn execute_draw_commands(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        textures: &[&Texture],
        [target_width, target_height]: [u32; 2],
        commands: &[DrawCommand],
        vertices: &wgpu::Buffer,
    ) {
        if commands.is_empty() {
            return;
        }

        // Group(0) projection and the vertex/index buffers are shared across every
        // pipeline, so they are set once. Group(1) texture and group(2) shader
        // uniforms change per batch.
        render_pass.set_bind_group(0, &self.projection_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vertices.slice(..));
        render_pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);

        // Custom shaders live here (id n → index n-1); id 0 uses the built-in
        // pipeline and its default uniform bind group.
        let shaders = self.custom_shaders.borrow();
        let mut current_pipeline = None;

        for batch in compute_batches(commands) {
            let is_target = batch.texture_index >= textures.len();
            let key = (batch.shader_id, batch.shader_id == 0 && is_target);
            if Some(key) != current_pipeline {
                let (pipeline, uniform_group) = match batch.shader_id {
                    0 if is_target => (&self.target_pipeline, &self.default_uniform_bind_group),
                    0 => (&self.pipeline, &self.default_uniform_bind_group),
                    id => {
                        let Some(entry) = shaders.get(id - 1) else {
                            continue;
                        };
                        (&entry.pipeline, &entry.bind_group)
                    }
                };
                render_pass.set_pipeline(pipeline);
                render_pass.set_bind_group(2, uniform_group, &[]);
                current_pipeline = Some(key);
            }
            match batch.clip {
                Some(clip) => {
                    let (x, y, w, h) = scissor_rect(
                        clip,
                        target_width,
                        target_height,
                        self.virtual_width,
                        self.virtual_height,
                    );
                    // wgpu rejects a zero-extent scissor *and* one that reaches past
                    // the attachment, so a clip that clamps to nothing is skipped
                    // outright — padding it to 1px puts the origin on the far edge and
                    // fails validation, which crashed the whole frame the first time a
                    // clipped sprite scrolled off the right of the screen.
                    if w == 0 || h == 0 {
                        continue;
                    }
                    render_pass.set_scissor_rect(x, y, w, h);
                }
                None => render_pass.set_scissor_rect(0, 0, target_width, target_height),
            }
            let texture = textures.get(batch.texture_index).copied().or_else(|| {
                self.target_sources
                    .get(usize::MAX - batch.texture_index)
                    .map(|target| target.texture.as_ref())
            });
            let Some(texture) = texture else { continue };
            render_pass.set_bind_group(1, &texture.bind_group, &[]);
            let end = batch.start + batch.count;
            render_pass.draw_indexed((batch.start as u32 * 6)..(end as u32 * 6), 0, 0..1);
        }
    }

    /// Capture the current frame to a PNG file.
    #[cfg(not(target_arch = "wasm32"))]
    fn capture_screenshot(
        &self,
        clear_color: [f32; 4],
        textures: &[&Texture],
        path: &std::path::Path,
    ) {
        let vw = self.virtual_width as u32;
        let vh = self.virtual_height as u32;
        let bytes_per_pixel = 4u32;
        let unpadded_bytes_per_row = vw * bytes_per_pixel;
        let align = 256u32;
        // Round up `unpadded_bytes_per_row` to the wgpu-required 256B alignment.
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let offscreen_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screenshot_texture"),
            size: wgpu::Extent3d {
                width: vw,
                height: vh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let offscreen_view = offscreen_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let buffer_size = (padded_bytes_per_row * vh) as wgpu::BufferAddress;
        let staging_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot_staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("screenshot_encoder"),
            });

        self.encode_frame(
            &mut encoder,
            &offscreen_view,
            [vw, vh],
            clear_color,
            textures,
        );

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &offscreen_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(vh),
                },
            },
            wgpu::Extent3d {
                width: vw,
                height: vh,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));

        let buffer_slice = staging_buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::Maintain::Wait);

        match rx.recv() {
            Ok(Ok(())) => {
                let data = buffer_slice.get_mapped_range();
                let is_bgra = matches!(
                    self.surface_config.format,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
                );

                let mut pixels = Vec::with_capacity((vw * vh * 4) as usize);
                for row in 0..vh {
                    let offset = (row * padded_bytes_per_row) as usize;
                    let row_data = &data[offset..offset + unpadded_bytes_per_row as usize];
                    if is_bgra {
                        for pixel in row_data.as_chunks::<4>().0 {
                            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
                        }
                    } else {
                        pixels.extend_from_slice(row_data);
                    }
                }

                drop(data);
                staging_buffer.unmap();

                if let Some(img) = image::RgbaImage::from_raw(vw, vh, pixels) {
                    if let Err(e) = img.save(path) {
                        tracing::error!("Failed to save screenshot: {}", e);
                    } else {
                        tracing::info!("Screenshot saved to {:?}", path);
                    }
                }
            }
            _ => {
                tracing::error!("Failed to map screenshot staging buffer");
            }
        }
    }

    /// Start an async screenshot capture (web/wasm32).
    /// Returns a `ScreenshotCapture` that can be resolved asynchronously to PNG bytes.
    #[cfg(target_arch = "wasm32")]
    pub fn start_screenshot_capture(
        &mut self,
        clear_color: [f32; 4],
        textures: &[&Texture],
    ) -> ScreenshotCapture {
        self.prepare_frame(textures);
        let vw = self.virtual_width as u32;
        let vh = self.virtual_height as u32;
        let bytes_per_pixel = 4u32;
        let unpadded_bytes_per_row = vw * bytes_per_pixel;
        let align = 256u32;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let offscreen_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screenshot_texture"),
            size: wgpu::Extent3d {
                width: vw,
                height: vh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let offscreen_view = offscreen_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let buffer_size = (padded_bytes_per_row * vh) as wgpu::BufferAddress;
        let staging_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot_staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("screenshot_encoder"),
            });

        self.encode_frame(
            &mut encoder,
            &offscreen_view,
            [vw, vh],
            clear_color,
            textures,
        );

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &offscreen_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(vh),
                },
            },
            wgpu::Extent3d {
                width: vw,
                height: vh,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));

        let is_bgra = matches!(
            self.surface_config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );

        ScreenshotCapture {
            buffer: staging_buffer,
            width: vw,
            height: vh,
            padded_bytes_per_row,
            unpadded_bytes_per_row,
            is_bgra,
            device: Arc::clone(&self.device),
        }
    }
}

/// Pending screenshot capture that can be resolved asynchronously (wasm32).
#[cfg(target_arch = "wasm32")]
pub struct ScreenshotCapture {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    unpadded_bytes_per_row: u32,
    is_bgra: bool,
    device: Arc<wgpu::Device>,
}

#[cfg(target_arch = "wasm32")]
impl ScreenshotCapture {
    /// Resolve the screenshot capture asynchronously.
    /// Returns PNG-encoded bytes on success.
    pub async fn resolve(self) -> Option<Vec<u8>> {
        let buffer_slice = self.buffer.slice(..);

        let (tx, rx) = std::sync::mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });

        // On wasm, poll(Wait) triggers the browser event loop to process the map callback.
        self.device.poll(wgpu::Maintain::Wait);

        // The callback should have fired after poll. If not, yield once.
        let map_result = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => {
                // Yield to browser event loop and retry
                wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(
                    &wasm_bindgen::JsValue::NULL,
                ))
                .await
                .ok();
                rx.try_recv().ok()?
            }
        };

        if map_result.is_err() {
            return None;
        }

        let data = buffer_slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in 0..self.height {
            let offset = (row * self.padded_bytes_per_row) as usize;
            let row_data = &data[offset..offset + self.unpadded_bytes_per_row as usize];
            if self.is_bgra {
                for pixel in row_data.chunks_exact(4) {
                    pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
                }
            } else {
                pixels.extend_from_slice(row_data);
            }
        }
        drop(data);
        self.buffer.unmap();

        // Encode as PNG
        let img = image::RgbaImage::from_raw(self.width, self.height, pixels)?;
        let mut png_bytes = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
        image::ImageEncoder::write_image(
            encoder,
            img.as_raw(),
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
        Some(png_bytes)
    }
}

/// Create a render pipeline from a shader module, sharing the fixed sprite
/// vertex layout and (projection, texture, uniform) pipeline layout.
fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    target_format: wgpu::TextureFormat,
    module: &wgpu::ShaderModule,
    label: &str,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<SpriteVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        offset: 0,
                        shader_location: 0,
                        format: wgpu::VertexFormat::Float32x2,
                    },
                    wgpu::VertexAttribute {
                        offset: 8,
                        shader_location: 1,
                        format: wgpu::VertexFormat::Float32x2,
                    },
                    wgpu::VertexAttribute {
                        offset: 16,
                        shader_location: 2,
                        format: wgpu::VertexFormat::Float32x4,
                    },
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn begin_color_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
    [r, g, b, a]: [f32; 4],
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: r.into(),
                    g: g.into(),
                    b: b.into(),
                    a: a.into(),
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn sprite_vertices(commands: &[DrawCommand]) -> Vec<SpriteVertex> {
    let mut vertices = Vec::with_capacity(commands.len() * VERTICES_PER_SPRITE);
    for cmd in commands {
        let [su, sv, sw, sh] = cmd.src_rect;
        let mut u = [su, su + sw];
        let mut v = [sv, sv + sh];
        if cmd.flip_x {
            u.swap(0, 1);
        }
        if cmd.flip_y {
            v.swap(0, 1);
        }
        let [left, right] = u;
        let [top, bottom] = v;
        let uvs = [[left, top], [right, top], [right, bottom], [left, bottom]];
        let corners = quad_corners(cmd.dst_rect, cmd.rotation);
        for (position, tex_coords) in corners.into_iter().zip(uvs) {
            vertices.push(SpriteVertex {
                position,
                tex_coords,
                color: cmd.color,
            });
        }
    }
    vertices
}

fn orthographic_projection(width: f32, height: f32) -> [f32; 16] {
    // Maps (0..width, 0..height) to (-1..1, -1..1) clip space
    // Y=0 is top, Y=height is bottom (screen coordinates)
    let sx = 2.0 / width;
    let sy = -2.0 / height;
    [
        sx, 0.0, 0.0, 0.0, //
        0.0, sy, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        -1.0, 1.0, 0.0, 1.0, //
    ]
}

impl Renderer {
    /// Decode and upload an image-format file (PNG / JPG / etc.) into a
    /// new GPU texture. Returns the [`Texture`] for the caller to register
    /// into its asset registry.
    ///
    /// This is a high-level convenience that hides the renderer's
    /// `device` / `queue` / `bind_group_layout` from non-render crates,
    /// so asset code does not need to depend on `wgpu` directly.
    pub fn load_texture(&self, label: &str, bytes: &[u8]) -> Result<Texture> {
        Texture::from_bytes(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            bytes,
            label,
        )
    }

    /// Parse font bytes and create the initial (ASCII-warmed, otherwise lazy)
    /// glyph atlas. Returns the [`crate::Font`] together with its initial
    /// atlas [`Texture`]; the caller must register the texture under
    /// `atlas_texture_id` in its asset registry.
    pub fn load_font(
        &self,
        bytes: &[u8],
        size: f32,
        atlas_texture_id: crate::TextureId,
    ) -> Result<(crate::Font, Texture)> {
        crate::Font::from_bytes(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            bytes,
            size,
            atlas_texture_id,
        )
    }

    /// Ensure every character in `text` has a rasterized glyph in `font`'s
    /// atlas, allocating and uploading new pixels (or growing the atlas)
    /// as needed.
    ///
    /// `atlas_slot` is the [`Texture`] slot in the caller's asset registry
    /// that currently holds this font's atlas. If the atlas needs to grow
    /// past its current size, a fresh GPU texture is allocated and written
    /// into `atlas_slot` in place — the caller's `TextureId` stays valid
    /// because it indexes into the same slot.
    pub fn prepare_text(
        &self,
        font: &mut crate::Font,
        atlas_slot: &mut Texture,
        text: &str,
    ) -> Result<()> {
        match font.prepare_text(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            &atlas_slot.texture,
            text,
        ) {
            crate::PrepareOutcome::NoChange | crate::PrepareOutcome::AtlasUpdated => {}
            crate::PrepareOutcome::AtlasResized(new_texture) => {
                *atlas_slot = new_texture;
            }
        }
        Ok(())
    }
}

// ── Note: procedural texture creation lives in `procedural.rs` ─────
// `create_white_pixel_texture` / `create_filled_circle_texture` /
// `create_ring_texture` / `create_rgba_texture` are implemented in
// `procedural.rs` as additional `impl Renderer` blocks, alongside the
// pure-CPU pixel rasterizers (`build_filled_circle_pixels`,
// `build_ring_pixels`) they use. Keeping them out of this file keeps
// `renderer.rs` focused on the GPU pipeline (init, batching, draw,
// screenshot) and lets the rasterizers be unit-tested without spinning
// up a `Renderer`.

// ─────────────────────────────────────────────────────────────────────
// Batching / ordering / clipping — extracted as free functions
//
// These carry all the frame-preparation logic that used to be inline in
// `Renderer`. Pulling them out means they can be unit-tested without a GPU,
// which matters because they're where the sprite-cap crash guard and the draw
// ordering rules live.
// ─────────────────────────────────────────────────────────────────────

/// One run of draw commands that share a texture, a clip rect and a shader.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Batch {
    /// Index of the first sprite, in sprite units (not vertices or indices).
    pub start: usize,
    pub count: usize,
    pub texture_index: usize,
    pub clip: Option<[f32; 4]>,
    /// Pipeline to switch to at this batch (`0` = built-in). A change here breaks
    /// the batch, exactly like a texture or clip change.
    pub shader_id: usize,
}

/// Drop draw commands beyond the fixed vertex-buffer capacity.
///
/// The vertex buffer is allocated once at init for `MAX_SPRITES`. Writing past it
/// is a wgpu buffer overrun (an outright crash), so excess sprites are discarded
/// instead. `warned` latches so the diagnostic is emitted once rather than every
/// frame — silently losing sprites is bad, but a 60 Hz log flood is worse.
fn enforce_sprite_cap(commands: &mut Vec<DrawCommand>, warned: &mut bool) {
    if commands.len() <= MAX_SPRITES {
        return;
    }
    let dropped = commands.len() - MAX_SPRITES;
    if !*warned {
        *warned = true;
        tracing::warn!(
            "Draw command count ({}) exceeds MAX_SPRITES ({}); dropping {} sprite(s) this \
             frame. Further overflows will not be reported. Reduce sprites per frame or raise \
             MAX_SPRITES.",
            commands.len(),
            MAX_SPRITES,
            dropped
        );
    }
    commands.truncate(MAX_SPRITES);
}

/// Order draw commands back-to-front by layer.
///
/// **Stable, and keyed on `layer` alone.** Texture is deliberately not part of the
/// key: including it would batch better but would reorder overlapping sprites
/// within a layer, making "which is on top" depend on which texture they happen
/// to use. Callers who want fewer batches should group their own draws.
///
/// Skipped entirely when every command is on layer 0, so the common case pays
/// nothing.
fn sort_by_layer(commands: &mut [DrawCommand]) {
    if commands.iter().any(|c| c.layer != 0) {
        commands.sort_by_key(|c| c.layer);
    }
}

/// Group consecutive commands into batches, breaking on texture, clip or shader
/// change.
fn compute_batches(commands: &[DrawCommand]) -> Vec<Batch> {
    let mut batches: Vec<Batch> = Vec::new();
    for (i, cmd) in commands.iter().enumerate() {
        let tex = cmd.texture_id.0;
        match batches.last_mut() {
            // Bit equality on the clip is the intended test: values are copied
            // verbatim from the caller and never recomputed.
            Some(last)
                if last.texture_index == tex
                    && last.clip == cmd.clip
                    && last.shader_id == cmd.shader_id.0 =>
            {
                last.count += 1;
            }
            _ => batches.push(Batch {
                start: i,
                count: 1,
                texture_index: tex,
                clip: cmd.clip,
                shader_id: cmd.shader_id.0,
            }),
        }
    }
    batches
}

/// The four corners of a destination rect, in TL, TR, BR, BL order, rotated
/// clockwise about the rect's centre.
///
/// `rotation == 0.0` takes an exact fast path (no trig, no float drift), which is
/// what almost every sprite hits.
fn quad_corners(dst_rect: [f32; 4], rotation: f32) -> [[f32; 2]; 4] {
    let [x, y, w, h] = dst_rect;
    if rotation == 0.0 {
        return [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    // Screen space is y-down, so a positive angle reads as clockwise on screen.
    let (sin, cos) = rotation.sin_cos();
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let rotate = |px: f32, py: f32| {
        let ox = px - cx;
        let oy = py - cy;
        [cx + ox * cos - oy * sin, cy + ox * sin + oy * cos]
    };
    [
        rotate(x, y),
        rotate(x + w, y),
        rotate(x + w, y + h),
        rotate(x, y + h),
    ]
}

/// Convert a virtual-pixel clip rect into a physical scissor rect, clamped to the
/// surface. wgpu rejects a scissor rect that extends past the attachment.
fn scissor_rect(
    clip: [f32; 4],
    surface_width: u32,
    surface_height: u32,
    virtual_width: f32,
    virtual_height: f32,
) -> (u32, u32, u32, u32) {
    if virtual_width <= 0.0 || virtual_height <= 0.0 {
        return (0, 0, surface_width, surface_height);
    }
    let scale_x = surface_width as f32 / virtual_width;
    let scale_y = surface_height as f32 / virtual_height;

    // Floor the origin and ceil the far edge so a clip never crops a pixel the
    // caller meant to include.
    let x0 = (clip[0] * scale_x).floor().max(0.0) as u32;
    let y0 = (clip[1] * scale_y).floor().max(0.0) as u32;
    let x1 = ((clip[0] + clip[2]) * scale_x).ceil().max(0.0) as u32;
    let y1 = ((clip[1] + clip[3]) * scale_y).ceil().max(0.0) as u32;

    let x0 = x0.min(surface_width);
    let y0 = y0.min(surface_height);
    // `saturating_sub` keeps a fully-offscreen clip at zero extent instead of
    // wrapping into a huge rect.
    let w = x1.min(surface_width).saturating_sub(x0);
    let h = y1.min(surface_height).saturating_sub(y0);
    (x0, y0, w, h)
}

#[cfg(test)]
mod batching_tests {
    use super::*;

    fn cmd(texture: usize, layer: i32) -> DrawCommand {
        DrawCommand {
            texture_id: crate::TextureId(texture),
            layer,
            ..Default::default()
        }
    }

    fn clipped(texture: usize, clip: Option<[f32; 4]>) -> DrawCommand {
        DrawCommand {
            texture_id: crate::TextureId(texture),
            clip,
            ..Default::default()
        }
    }

    fn shaded(texture: usize, shader: usize) -> DrawCommand {
        DrawCommand {
            texture_id: crate::TextureId(texture),
            shader_id: crate::shader::ShaderId(shader),
            ..Default::default()
        }
    }

    // ── Sprite cap (the crash guard) ────────────────────────────────

    #[test]
    fn sprite_cap_truncates_instead_of_overrunning_the_buffer() {
        // The whole point: MAX_SPRITES+1 commands used to be written straight
        // into a fixed-size vertex buffer with no check, which is a wgpu buffer
        // overrun rather than a graceful degrade.
        let mut commands: Vec<DrawCommand> = (0..MAX_SPRITES + 500).map(|_| cmd(0, 0)).collect();
        let mut warned = false;
        enforce_sprite_cap(&mut commands, &mut warned);
        assert_eq!(commands.len(), MAX_SPRITES);
        assert!(warned, "overflow should be reported at least once");
    }

    #[test]
    fn sprite_cap_warns_only_once() {
        let mut warned = false;
        for _ in 0..3 {
            let mut commands: Vec<DrawCommand> = (0..MAX_SPRITES + 1).map(|_| cmd(0, 0)).collect();
            enforce_sprite_cap(&mut commands, &mut warned);
        }
        // Latched: a 60 Hz log flood would be worse than the dropped sprites.
        assert!(warned);
    }

    #[test]
    fn sprite_cap_leaves_normal_frames_untouched() {
        let mut commands: Vec<DrawCommand> = (0..100).map(|_| cmd(0, 0)).collect();
        let mut warned = false;
        enforce_sprite_cap(&mut commands, &mut warned);
        assert_eq!(commands.len(), 100);
        assert!(!warned);
    }

    // ── Layer ordering ──────────────────────────────────────────────

    #[test]
    fn sort_orders_layers_back_to_front() {
        let mut commands = vec![cmd(0, 5), cmd(1, -1), cmd(2, 0)];
        sort_by_layer(&mut commands);
        assert_eq!(
            commands.iter().map(|c| c.layer).collect::<Vec<_>>(),
            vec![-1, 0, 5]
        );
    }

    #[test]
    fn sort_is_stable_within_a_layer() {
        // Submission order must survive inside one layer, or painter's-algorithm
        // draws (e.g. a shadow then the sprite on top of it) would flip.
        let mut commands = vec![cmd(7, 0), cmd(3, 0), cmd(9, 0), cmd(1, 0)];
        sort_by_layer(&mut commands);
        assert_eq!(
            commands.iter().map(|c| c.texture_id.0).collect::<Vec<_>>(),
            vec![7, 3, 9, 1],
            "texture must NOT influence ordering within a layer"
        );
    }

    #[test]
    fn sort_preserves_submission_order_across_mixed_layers() {
        let mut commands = vec![cmd(1, 1), cmd(2, 0), cmd(3, 1), cmd(4, 0)];
        sort_by_layer(&mut commands);
        // Layer 0 first (2 then 4), then layer 1 (1 then 3) — each in submission order.
        assert_eq!(
            commands.iter().map(|c| c.texture_id.0).collect::<Vec<_>>(),
            vec![2, 4, 1, 3]
        );
    }

    // ── Batching ────────────────────────────────────────────────────

    #[test]
    fn consecutive_same_texture_commands_form_one_batch() {
        let commands = vec![cmd(0, 0), cmd(0, 0), cmd(0, 0)];
        let batches = compute_batches(&commands);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].start, 0);
        assert_eq!(batches[0].count, 3);
    }

    #[test]
    fn texture_change_breaks_the_batch() {
        // A,B,A,B is the pathological interleave: 4 draw calls, not 2.
        let commands = vec![cmd(0, 0), cmd(1, 0), cmd(0, 0), cmd(1, 0)];
        let batches = compute_batches(&commands);
        assert_eq!(batches.len(), 4);
        assert_eq!(
            batches.iter().map(|b| b.texture_index).collect::<Vec<_>>(),
            vec![0, 1, 0, 1]
        );
    }

    #[test]
    fn shader_change_breaks_the_batch_even_with_one_texture() {
        // Same texture, alternating pipelines: each switch is a set_pipeline, so
        // every command is its own batch (the shader is a batch key like texture).
        let commands = vec![shaded(0, 0), shaded(0, 1), shaded(0, 1), shaded(0, 0)];
        let batches = compute_batches(&commands);
        assert_eq!(batches.len(), 3);
        assert_eq!(
            batches.iter().map(|b| b.shader_id).collect::<Vec<_>>(),
            vec![0, 1, 0]
        );
        assert_eq!(batches[1].count, 2, "consecutive same-shader coalesce");
    }

    #[test]
    fn default_shader_commands_still_coalesce_by_texture() {
        // Regression guard: adding the shader key must not change batching when
        // everything is on the built-in pipeline (shader_id 0).
        let commands = vec![cmd(0, 0), cmd(0, 0), cmd(1, 0), cmd(1, 0)];
        let batches = compute_batches(&commands);
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].count, 2);
        assert_eq!(batches[1].count, 2);
    }

    #[test]
    fn clip_change_breaks_the_batch_even_with_one_texture() {
        let commands = vec![
            clipped(0, None),
            clipped(0, Some([0.0, 0.0, 10.0, 10.0])),
            clipped(0, Some([0.0, 0.0, 10.0, 10.0])),
            clipped(0, None),
        ];
        let batches = compute_batches(&commands);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].count, 1);
        assert_eq!(batches[1].count, 2, "identical clips should coalesce");
        assert_eq!(batches[2].count, 1);
    }

    #[test]
    fn batch_ranges_cover_every_command_exactly_once() {
        // The ranges index the vertex buffer, so a gap or overlap would render
        // the wrong sprites.
        let commands = vec![cmd(0, 0), cmd(0, 0), cmd(1, 0), cmd(2, 0), cmd(2, 0)];
        let batches = compute_batches(&commands);
        let mut covered = 0;
        let mut expected_start = 0;
        for b in &batches {
            assert_eq!(b.start, expected_start);
            expected_start += b.count;
            covered += b.count;
        }
        assert_eq!(covered, commands.len());
    }

    #[test]
    fn empty_command_list_produces_no_batches() {
        assert!(compute_batches(&[]).is_empty());
    }

    // ── Scissor conversion ──────────────────────────────────────────

    #[test]
    fn scissor_scales_virtual_to_physical() {
        // 512x480 virtual on a 1024x960 surface is exactly 2x.
        let (x, y, w, h) = scissor_rect([10.0, 20.0, 100.0, 50.0], 1024, 960, 512.0, 480.0);
        assert_eq!((x, y, w, h), (20, 40, 200, 100));
    }

    #[test]
    fn scissor_is_clamped_to_the_surface() {
        // wgpu rejects a rect that leaves the attachment, so an over-large clip
        // must be trimmed rather than passed through.
        let (x, y, w, h) = scissor_rect([0.0, 0.0, 10_000.0, 10_000.0], 800, 600, 400.0, 300.0);
        assert_eq!((x, y), (0, 0));
        assert!(x + w <= 800, "w={w} would exceed the surface");
        assert!(y + h <= 600, "h={h} would exceed the surface");
    }

    #[test]
    fn fully_offscreen_clip_yields_zero_extent_not_a_wrapped_rect() {
        // Naive subtraction here would underflow u32 into a huge rect.
        let (_, _, w, h) = scissor_rect([5000.0, 5000.0, 10.0, 10.0], 800, 600, 400.0, 300.0);
        assert_eq!((w, h), (0, 0));
    }

    /// A clip straddling the right edge must stay inside the attachment.
    ///
    /// wgpu validates `x + w <= width`, so the dangerous case is not the fully
    /// offscreen one (extent 0, skipped) but the *partly* offscreen one: the origin is
    /// still on screen and the far edge must be pulled back to it, not left hanging
    /// over.
    #[test]
    fn a_clip_crossing_the_right_edge_stays_inside_the_attachment() {
        let (x, y, w, h) = scissor_rect([390.0, 290.0, 100.0, 100.0], 800, 600, 400.0, 300.0);
        assert!(
            x + w <= 800 && y + h <= 600,
            "scissor {x},{y} {w}×{h} reaches past 800×600"
        );
        assert!(w > 0 && h > 0, "the on-screen part must survive");
    }

    #[test]
    fn negative_clip_origin_is_clamped_to_zero() {
        let (x, y, _, _) = scissor_rect([-50.0, -50.0, 100.0, 100.0], 800, 600, 400.0, 300.0);
        assert_eq!((x, y), (0, 0));
    }

    // ── Rotation ────────────────────────────────────────────────────

    #[test]
    fn unrotated_quad_uses_the_exact_fast_path() {
        // Must be bit-exact, not merely close: every existing sprite goes through
        // here and any float drift would soften pixel-art edges.
        let c = quad_corners([10.0, 20.0, 30.0, 40.0], 0.0);
        assert_eq!(c, [[10.0, 20.0], [40.0, 20.0], [40.0, 60.0], [10.0, 60.0]]);
    }

    #[test]
    fn quarter_turn_rotates_about_the_centre() {
        // A square rotated 90° maps onto itself, with corners cycled.
        let c = quad_corners([0.0, 0.0, 10.0, 10.0], std::f32::consts::FRAC_PI_2);
        let approx =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        // TL -> TR position (clockwise in y-down screen space).
        assert!(approx(c[0], [10.0, 0.0]), "got {:?}", c[0]);
        assert!(approx(c[1], [10.0, 10.0]), "got {:?}", c[1]);
        assert!(approx(c[2], [0.0, 10.0]), "got {:?}", c[2]);
        assert!(approx(c[3], [0.0, 0.0]), "got {:?}", c[3]);
    }

    #[test]
    fn rotation_preserves_the_centre_and_the_diagonal() {
        let rect = [5.0, 7.0, 20.0, 12.0];
        let (cx, cy) = (5.0 + 10.0, 7.0 + 6.0);
        for angle in [0.3_f32, 1.1, -2.0, 3.5] {
            let c = quad_corners(rect, angle);
            let mx = c.iter().map(|p| p[0]).sum::<f32>() / 4.0;
            let my = c.iter().map(|p| p[1]).sum::<f32>() / 4.0;
            assert!((mx - cx).abs() < 1e-3, "centre moved at angle {angle}");
            assert!((my - cy).abs() < 1e-3, "centre moved at angle {angle}");
            // Rigid rotation: the diagonal length is invariant.
            let d = ((c[2][0] - c[0][0]).powi(2) + (c[2][1] - c[0][1]).powi(2)).sqrt();
            let expected = (20.0_f32.powi(2) + 12.0_f32.powi(2)).sqrt();
            assert!(
                (d - expected).abs() < 1e-3,
                "diagonal changed at angle {angle}"
            );
        }
    }

    #[test]
    fn full_turn_returns_to_the_start() {
        let rect = [3.0, 4.0, 8.0, 6.0];
        let a = quad_corners(rect, 0.0);
        let b = quad_corners(rect, std::f32::consts::TAU);
        for i in 0..4 {
            assert!((a[i][0] - b[i][0]).abs() < 1e-3);
            assert!((a[i][1] - b[i][1]).abs() < 1e-3);
        }
    }

    #[test]
    fn degenerate_virtual_size_falls_back_to_full_surface() {
        // Guards against a divide-by-zero producing NaN scissor values.
        let (x, y, w, h) = scissor_rect([1.0, 1.0, 2.0, 2.0], 800, 600, 0.0, 0.0);
        assert_eq!((x, y, w, h), (0, 0, 800, 600));
    }
}
