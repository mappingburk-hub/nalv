//! GPU drawing. A frame is two layers (base and overlay), each made of solid
//! rectangles with monospace text on top.

use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::vte::ansi::Rgb;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glyphon::{
    Attrs, Buffer, Cache, Color, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping,
    Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight,
};
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

const MAX_CACHED_GLYPHS: usize = 8_000;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

struct Glyph {
    key: GlyphKey,
    x: f32,
    y: f32,
    color: Rgb,
}

#[derive(Default)]
pub struct Layer {
    rects: Vec<Vertex>,
    glyphs: Vec<Glyph>,
}

impl Layer {
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
        let color = [
            f32::from(c.r) / 255.0,
            f32::from(c.g) / 255.0,
            f32::from(c.b) / 255.0,
        ];
        let v = |x, y| Vertex {
            position: [x, y],
            color,
        };
        self.rects.extend_from_slice(&[
            v(x, y),
            v(x + w, y),
            v(x, y + h),
            v(x, y + h),
            v(x + w, y),
            v(x + w, y + h),
        ]);
    }

    /// Place one grid cell's worth of text with its top-left corner at (x, y).
    pub fn glyph(&mut self, key: GlyphKey, x: f32, y: f32, color: Rgb) {
        self.glyphs.push(Glyph { key, x, y, color });
    }

    /// Lay out a single line of UI text on the cell grid.
    pub fn text(&mut self, text: &str, x: f32, y: f32, cell_width: f32, color: Rgb) {
        let mut offset = 0.0;
        for c in text.chars() {
            if c != ' ' {
                let key = GlyphKey {
                    text: c.to_string(),
                    bold: false,
                    italic: false,
                };
                self.glyph(key, x + offset, y, color);
            }
            offset += cell_width * char_width(c) as f32;
        }
    }
}

/// Columns a character occupies (East Asian wide characters take two).
pub fn char_width(c: char) -> usize {
    match u32::from(c) {
        0x0300..=0x036f | 0x200b..=0x200f | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe4f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1f64f
        | 0x1f900..=0x1f9ff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 2],
    color: [f32; 3],
}

const SHADER: &str = r"
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec3<f32> };
@vertex fn vs(@location(0) position: vec2<f32>, @location(1) color: vec3<f32>) -> Out {
    return Out(vec4<f32>(position, 0.0, 1.0), color);
}
@fragment fn fs(input: Out) -> @location(0) vec4<f32> {
    return vec4<f32>(input.color, 1.0);
}
";

pub struct Renderer {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    font_system: FontSystem,
    swash: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text: [TextRenderer; 2],
    cache: HashMap<GlyphKey, Buffer>,
    family: String,
    font_px: f32,
    pub cell_width: f32,
    pub cell_height: f32,
    // Declared last so the surface is dropped before the window.
    window: Arc<Window>,
}

impl Renderer {
    pub fn new(
        window: Arc<Window>,
        display: OwnedDisplayHandle,
        family: &str,
        font_px: f32,
    ) -> Result<Self> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(display)),
        );
        let surface = instance
            .create_surface(window.clone())
            .context("cannot create a drawing surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .context("no compatible graphics adapter found")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .context("cannot open the graphics device")?;

        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .context("the graphics adapter cannot draw to this window")?;
        let formats = surface.get_capabilities(&adapter).formats;
        // Colors are specified in sRGB, so prefer a format that stores them unchanged.
        config.format = formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(config.format);
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rects"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rects"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let font_system = FontSystem::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas =
            TextAtlas::with_color_mode(&device, &queue, &cache, config.format, ColorMode::Web);
        let text = [(); 2].map(|()| {
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None)
        });

        let mut renderer = Self {
            instance,
            surface,
            device,
            queue,
            config,
            pipeline,
            font_system,
            swash: SwashCache::new(),
            viewport,
            atlas,
            text,
            cache: HashMap::new(),
            family: family.to_owned(),
            font_px,
            cell_width: 1.0,
            cell_height: 1.0,
            window,
        };
        renderer.set_font_size(font_px);
        Ok(renderer)
    }

    fn buffer(
        font_system: &mut FontSystem,
        family: &str,
        px: f32,
        line: f32,
        key: &GlyphKey,
    ) -> Buffer {
        let family = if family.is_empty() {
            Family::Monospace
        } else {
            Family::Name(family)
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(if key.bold {
                Weight::BOLD
            } else {
                Weight::NORMAL
            })
            .style(if key.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        let mut buffer = Buffer::new(font_system, Metrics::new(px, line));
        buffer.set_size(None, None);
        buffer.set_text(&key.text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(font_system, false);
        buffer
    }

    /// Change the font size in physical pixels and re-measure the cell.
    pub fn set_font_size(&mut self, px: f32) {
        self.font_px = px;
        self.cache.clear();
        self.cell_height = (px * 1.3).round();
        let probe = GlyphKey {
            text: "M".into(),
            bold: false,
            italic: false,
        };
        let buffer = Self::buffer(
            &mut self.font_system,
            &self.family,
            px,
            self.cell_height,
            &probe,
        );
        let width = buffer
            .layout_runs()
            .next()
            .map_or(px * 0.6, |run| run.line_w);
        self.cell_width = width.round().max(1.0);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn size(&self) -> (f32, f32) {
        (self.config.width as f32, self.config.height as f32)
    }

    pub fn draw(&mut self, clear: Rgb, layers: [Layer; 2]) -> Result<()> {
        if self.cache.len() > MAX_CACHED_GLYPHS {
            self.cache.clear();
        }
        for glyph in layers.iter().flat_map(|l| &l.glyphs) {
            if !self.cache.contains_key(&glyph.key) {
                let buffer = Self::buffer(
                    &mut self.font_system,
                    &self.family,
                    self.font_px,
                    self.cell_height,
                    &glyph.key,
                );
                self.cache.insert(glyph.key.clone(), buffer);
            }
        }

        let (width, height) = (self.config.width, self.config.height);
        self.viewport
            .update(&self.queue, Resolution { width, height });
        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };

        for (layer, renderer) in layers.iter().zip(&mut self.text) {
            let areas = layer.glyphs.iter().map(|g| TextArea {
                buffer: &self.cache[&g.key],
                left: g.x,
                top: g.y,
                scale: 1.0,
                bounds,
                default_color: Color::rgb(g.color.r, g.color.g, g.color.b),
                custom_glyphs: &[],
            });
            renderer
                .prepare(
                    &self.device,
                    &self.queue,
                    &mut self.font_system,
                    &mut self.atlas,
                    &self.viewport,
                    areas,
                    &mut self.swash,
                )
                .context("cannot prepare text")?;
        }

        let buffers = layers.map(|layer| {
            let mut vertices = layer.rects;
            for v in &mut vertices {
                v.position = [
                    v.position[0] / width as f32 * 2.0 - 1.0,
                    1.0 - v.position[1] / height as f32 * 2.0,
                ];
            }
            let bytes: &[u8] = bytemuck::cast_slice(&vertices);
            (!bytes.is_empty()).then(|| {
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("rects"),
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.queue.write_buffer(&buffer, 0, bytes);
                (buffer, vertices.len() as u32)
            })
        });

        use wgpu::CurrentSurfaceTexture as Frame;
        let frame = match self.surface.get_current_texture() {
            Frame::Success(frame) | Frame::Suboptimal(frame) => frame,
            Frame::Occluded => return Ok(()),
            Frame::Timeout => {
                self.window.request_redraw();
                return Ok(());
            }
            Frame::Outdated => {
                self.surface.configure(&self.device, &self.config);
                self.window.request_redraw();
                return Ok(());
            }
            Frame::Lost => {
                self.surface = self.instance.create_surface(self.window.clone())?;
                self.surface.configure(&self.device, &self.config);
                self.window.request_redraw();
                return Ok(());
            }
            Frame::Validation => anyhow::bail!("graphics validation error"),
        };

        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let channel = |v: u8| f64::from(v) / 255.0;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: channel(clear.r),
                            g: channel(clear.g),
                            b: channel(clear.b),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (rects, text) in buffers.iter().zip(&self.text) {
                if let Some((buffer, count)) = rects {
                    pass.set_pipeline(&self.pipeline);
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..*count, 0..1);
                }
                text.render(&self.atlas, &self.viewport, &mut pass)
                    .context("cannot draw text")?;
            }
        }
        self.queue.submit(Some(encoder.finish()));
        self.window.pre_present_notify();
        self.queue.present(frame);
        self.atlas.trim();
        Ok(())
    }
}
