use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor, Rgb};
use anyhow::{Context, Result, anyhow};
use bytemuck::{Pod, Zeroable};
use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, Style,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight,
};
use wgpu::{
    Backends, BindGroup, BindGroupLayout, BlendState, BufferDescriptor, BufferUsages,
    ColorTargetState, ColorWrites, CommandEncoderDescriptor, CompositeAlphaMode, DeviceDescriptor,
    FragmentState, Instance, InstanceDescriptor, LoadOp, MemoryHints, MultisampleState, Operations,
    PipelineLayoutDescriptor, PresentMode, PrimitiveState, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, RequestAdapterOptions,
    ShaderModuleDescriptor, ShaderSource, StoreOp, Surface, SurfaceConfiguration, TextureFormat,
    TextureViewDescriptor, VertexBufferLayout, VertexState, VertexStepMode,
};
use winit::dpi::PhysicalSize;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::config::{Palette, mix};
use crate::layout::{ChromeLayout, Divider, PaneId, Rect, truncate_title};
use crate::search::SearchMatch;
use crate::terminal::{EventProxy, resolve_color, resolve_named};

const BG_OVERLAP: f32 = 0.5;
const MIN_VERTEX_CAPACITY: usize = 16_384;
const UNDERLINE_FACTOR: f32 = 0.07;

const SHADER_TEMPLATE: &str = r#"
struct Globals {
    size: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(input: VsIn) -> VsOut {
    var out: VsOut;
    let ndc = vec2<f32>(
        input.pos.x / globals.size.x * 2.0 - 1.0,
        1.0 - input.pos.y / globals.size.y * 2.0,
    );
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.color = vec4<f32>(__CONVERT__(input.color.rgb), input.color.a);
    return out;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    return input.color;
}
"#;

const CONVERT_SRGB: &str = "srgb_to_linear";
const CONVERT_PASSTHROUGH: &str = "passthrough";

const LINEAR_CONVERT_FN: &str = r#"
fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(color.r),
        srgb_to_linear_channel(color.g),
        srgb_to_linear_channel(color.b),
    );
}
"#;

const PASSTHROUGH_FN: &str = r#"
fn passthrough(color: vec3<f32>) -> vec3<f32> {
    return color;
}
"#;

/// Measured cell geometry for the active font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub font_size: f32,
    pub cell_w: f32,
    pub cell_h: f32,
}

/// Everything the renderer needs for one pane.
pub struct FrameInfo<'a> {
    pub palette: &'a Palette,
    pub cols: usize,
    pub rows: usize,
    pub metrics: LayoutMetrics,
    pub padding_x: f32,
    pub padding_y: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub font_family: &'a str,
    pub cursor_visible: bool,
    pub focused: bool,
    pub search_matches: &'a [SearchMatch],
    pub search_current: Option<usize>,
}

pub struct SearchFrame<'a> {
    pub rect: Rect,
    pub label: &'a str,
    pub status: &'a str,
}

pub struct ChromeTab<'a> {
    pub title: &'a str,
    pub active: bool,
}

pub struct ChromeFrame<'a> {
    pub layout: &'a ChromeLayout,
    pub tabs: &'a [ChromeTab<'a>],
    pub dividers: &'a [Divider],
    pub search: Option<SearchFrame<'a>>,
    pub palette: &'a Palette,
    pub font_family: &'a str,
    pub font_size: f32,
    pub char_w: f32,
}

pub struct PaneFrame<'a> {
    pub pane_id: PaneId,
    pub term: &'a Term<EventProxy>,
    pub info: FrameInfo<'a>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadVertex {
    pos: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    size: [f32; 2],
    _pad: [f32; 2],
}

/// A styled run of text inside one terminal row.
#[derive(Debug, Clone, PartialEq)]
struct TextRun {
    text: String,
    color: [u8; 3],
    bold: bool,
    italic: bool,
}

/// A contiguous piece of a row starting at an exact column. ASCII cells share a
/// segment (monospace advances are exact); non-ASCII cells get their own so
/// fallback fonts with different advances cannot shift later cells.
#[derive(Debug, Clone, PartialEq)]
struct SegmentSpec {
    col: usize,
    runs: Vec<TextRun>,
}

struct CachedSegment {
    col: usize,
    runs: Vec<TextRun>,
    buffer: Buffer,
}

struct CachedRow {
    segments: Vec<CachedSegment>,
}

struct MetricsKey {
    font_family: String,
    font_size: f32,
    cell_h: f32,
}

#[derive(Default)]
struct PaneCache {
    rows: Vec<CachedRow>,
    metrics_key: Option<MetricsKey>,
}

#[derive(Clone, PartialEq)]
struct ChromeLabel {
    text: String,
    bold: bool,
    color: Rgb,
    font_size: f32,
    family: String,
}

pub struct Renderer {
    instance: Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Surface<'static>,
    surface_config: SurfaceConfiguration,
    window: Arc<Window>,

    font_system: FontSystem,
    swash_cache: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text_renderer: TextRenderer,

    quad_pipeline: RenderPipeline,
    quad_bind_group: BindGroup,
    globals_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,

    pane_cache: HashMap<PaneId, PaneCache>,
    chrome_labels: Vec<ChromeLabel>,
    chrome_buffers: Vec<Buffer>,
    chrome_positions: Vec<(f32, f32)>,
}

impl Renderer {
    pub fn new(window: Arc<Window>, display: OwnedDisplayHandle) -> Result<Self> {
        let mut errors = Vec::new();
        for backends in backend_order() {
            match Self::with_backends(window.clone(), display.clone(), backends) {
                Ok(renderer) => return Ok(renderer),
                Err(err) => errors.push(format!("{backends:?}: {err:#}")),
            }
        }
        Err(anyhow!(
            "no usable graphics backend ({})",
            errors.join("; ")
        ))
    }

    fn with_backends(
        window: Arc<Window>,
        display: OwnedDisplayHandle,
        backends: Backends,
    ) -> Result<Self> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let mut descriptor = InstanceDescriptor::new_with_display_handle(Box::new(display));
        descriptor.backends = backends;
        let instance = Instance::new(descriptor);
        let surface = instance
            .create_surface(window.clone())
            .context("create surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|err| anyhow!("no graphics adapter: {err}"))?;
        let device_descriptor = DeviceDescriptor {
            memory_hints: MemoryHints::MemoryUsage,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor))
            .map_err(|err| anyhow!("request device: {err}"))?;

        let mut surface_config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| anyhow!("surface has no default configuration"))?;
        surface_config.present_mode = PresentMode::Fifo;
        surface_config.alpha_mode = CompositeAlphaMode::Opaque;
        surface_config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &surface_config);

        let format = surface_config.format;

        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, format);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);

        let (quad_pipeline, globals_buffer, quad_bind_group, vertex_buffer) =
            build_quad_pipeline(&device, format);

        Ok(Self {
            instance,
            device,
            queue,
            surface,
            surface_config,
            window,
            font_system,
            swash_cache,
            viewport,
            atlas,
            text_renderer,
            quad_pipeline,
            quad_bind_group,
            globals_buffer,
            vertex_buffer,
            vertex_capacity: MIN_VERTEX_CAPACITY,
            pane_cache: HashMap::new(),
            chrome_labels: Vec::new(),
            chrome_buffers: Vec::new(),
            chrome_positions: Vec::new(),
        })
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.surface_config.width = size.width;
        self.surface_config.height = size.height;
        self.surface.configure(&self.device, &self.surface_config);
    }

    /// Return the requested family when installed, else the first available fallback.
    pub fn resolve_family(&self, requested: &str) -> String {
        const FALLBACKS: &[&str] = &["Cascadia Mono", "Cascadia Code", "Consolas", "Courier New"];
        let installed = |name: &str| {
            self.font_system.db().faces().any(|face| {
                face.families
                    .iter()
                    .any(|(family, _)| family.eq_ignore_ascii_case(name))
            })
        };

        if installed(requested) {
            return requested.to_string();
        }
        for fallback in FALLBACKS {
            if installed(fallback) {
                return (*fallback).to_string();
            }
        }
        requested.to_string()
    }

    /// Measure the cell box for a font family/size. Cell width comes from shaping ten "M"s.
    pub fn measure(
        &mut self,
        font_family: &str,
        font_size: f32,
        line_height: f32,
    ) -> LayoutMetrics {
        let font_size = font_size.max(4.0);
        let cell_h = (font_size * line_height).round().max(font_size.ceil());
        let metrics = Metrics::new(font_size, cell_h);
        let attrs = Attrs::new().family(Family::Name(font_family));

        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        buffer.set_wrap(glyphon::Wrap::None);
        buffer.set_size(None, None);

        const SAMPLE: &str = "MMMMMMMMMM";
        buffer.set_text(SAMPLE, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);

        let advance = buffer
            .layout_runs()
            .next()
            .map(|run| run.line_w / SAMPLE.chars().count() as f32)
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(font_size * 0.6);

        LayoutMetrics {
            font_size,
            cell_w: advance,
            cell_h,
        }
    }

    /// Shape all visible panes and chrome, collecting quads and preparing text.
    fn prepare_scene(
        &mut self,
        chrome: &ChromeFrame,
        panes: &[PaneFrame],
    ) -> Result<Vec<QuadVertex>> {
        let width = self.surface_config.width;
        let height = self.surface_config.height;

        // First quad fills the window with the theme background.
        let mut quads: Vec<QuadVertex> = Vec::new();
        push_rect(
            &mut quads,
            0.0,
            0.0,
            width as f32,
            height as f32,
            rgb_array(chrome.palette.background),
        );
        draw_chrome_quads(chrome, &mut quads);

        let visible_ids: Vec<PaneId> = panes.iter().map(|pane| pane.pane_id).collect();
        self.pane_cache.retain(|id, _| visible_ids.contains(id));

        for pane in panes {
            let specs = build_scene(pane.term, &pane.info, &mut quads);
            let metrics = Metrics::new(pane.info.metrics.font_size, pane.info.metrics.cell_h);
            let cache = self.pane_cache.entry(pane.pane_id).or_default();
            sync_rows(cache, &mut self.font_system, &specs, &pane.info, metrics);
        }

        let divider_color = rgb_array(mix(
            chrome.palette.background,
            chrome.palette.foreground,
            0.16,
        ));
        for line in chrome.dividers {
            let r = line.rect;
            push_rect(&mut quads, r.x, r.y, r.w, r.h, divider_color);
        }

        // Re-shape chrome labels only when their text, style or font changes.
        let chrome_specs = build_chrome_labels(chrome);
        let labels_changed = chrome_specs.len() != self.chrome_labels.len()
            || chrome_specs
                .iter()
                .zip(self.chrome_labels.iter())
                .any(|((label, _), cached)| label != cached);
        if labels_changed {
            let font_size = chrome.font_size.max(8.0);
            let metrics = Metrics::new(font_size, (font_size * 1.25).round());
            self.chrome_labels.clear();
            self.chrome_buffers.clear();
            self.chrome_positions.clear();
            for (label, position) in &chrome_specs {
                let buffer = shape_label(
                    &mut self.font_system,
                    metrics,
                    &label.family,
                    &label.text,
                    label.bold,
                    label.color,
                );
                self.chrome_labels.push(label.clone());
                self.chrome_buffers.push(buffer);
                self.chrome_positions.push(*position);
            }
        } else {
            for (slot, (_, position)) in self.chrome_positions.iter_mut().zip(chrome_specs.iter()) {
                *slot = *position;
            }
        }

        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let default_color = to_glyphon_color(chrome.palette.foreground);
        let mut areas: Vec<TextArea<'_>> = Vec::new();
        for pane in panes {
            let cache = &self.pane_cache[&pane.pane_id];
            let origin_x = pane.info.origin_x + pane.info.padding_x;
            let origin_y = pane.info.origin_y + pane.info.padding_y;
            for (row_index, row) in cache.rows.iter().enumerate().take(pane.info.rows) {
                let top = origin_y + row_index as f32 * pane.info.metrics.cell_h;
                for segment in &row.segments {
                    areas.push(TextArea {
                        buffer: &segment.buffer,
                        left: origin_x + segment.col as f32 * pane.info.metrics.cell_w,
                        top,
                        scale: 1.0,
                        bounds,
                        default_color,
                        custom_glyphs: &[],
                    });
                }
            }
        }
        for (buffer, (left, top)) in self.chrome_buffers.iter().zip(self.chrome_positions.iter()) {
            areas.push(TextArea {
                buffer,
                left: *left,
                top: *top,
                scale: 1.0,
                bounds,
                default_color,
                custom_glyphs: &[],
            });
        }

        self.viewport
            .update(&self.queue, Resolution { width, height });
        self.text_renderer
            .prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut self.swash_cache,
            )
            .map_err(|err| anyhow!("text prepare failed: {err:?}"))?;

        Ok(quads)
    }

    /// Render all visible panes and the tab strip into the window surface.
    pub fn render(&mut self, chrome: &ChromeFrame, panes: &[PaneFrame]) -> Result<()> {
        let quads = self.prepare_scene(chrome, panes)?;
        let width = self.surface_config.width;
        let height = self.surface_config.height;

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                self.window.request_redraw();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                self.surface.configure(&self.device, &self.surface_config);
                self.window.request_redraw();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.surface = self.instance.create_surface(self.window.clone())?;
                self.surface.configure(&self.device, &self.surface_config);
                self.window.request_redraw();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(anyhow!("surface validation error"));
            }
        };

        let view = frame.texture.create_view(&TextureViewDescriptor::default());
        self.encode_and_submit(&quads, &view, width, height)?;
        self.queue.present(frame);
        self.atlas.trim();
        Ok(())
    }

    fn encode_and_submit(
        &mut self,
        quads: &[QuadVertex],
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        // Upload the quad geometry for backgrounds, cursor and decorations.
        self.ensure_vertex_capacity(quads.len());
        let globals = Globals {
            size: [width as f32, height as f32],
            _pad: [0.0; 2],
        };
        self.queue
            .write_buffer(&self.globals_buffer, 0, bytemuck::bytes_of(&globals));
        if !quads.is_empty() {
            self.queue
                .write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(quads));
        }

        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("sertty encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("sertty pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(wgpu::Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if !quads.is_empty() {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.quad_bind_group, &[]);
                pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                pass.draw(0..quads.len() as u32, 0..1);
            }

            self.text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)
                .map_err(|err| anyhow!("text render failed: {err:?}"))?;
        }

        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    fn ensure_vertex_capacity(&mut self, vertices: usize) {
        if vertices <= self.vertex_capacity {
            return;
        }
        let capacity = vertices.next_power_of_two();
        self.vertex_buffer = self.device.create_buffer(&BufferDescriptor {
            label: Some("sertty quad vertices"),
            size: (capacity * std::mem::size_of::<QuadVertex>()) as u64,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.vertex_capacity = capacity;
    }
}

/// Re-shape only the row segments whose text or column changed.
fn sync_rows(
    cache: &mut PaneCache,
    font_system: &mut FontSystem,
    row_specs: &[Vec<SegmentSpec>],
    info: &FrameInfo,
    metrics: Metrics,
) {
    let new_key = MetricsKey {
        font_family: info.font_family.to_string(),
        font_size: info.metrics.font_size,
        cell_h: info.metrics.cell_h,
    };
    let metrics_changed = match &cache.metrics_key {
        Some(key) => {
            key.font_family != new_key.font_family
                || key.font_size != new_key.font_size
                || key.cell_h != new_key.cell_h
        }
        None => true,
    };
    if metrics_changed {
        cache.rows.clear();
        cache.metrics_key = Some(new_key);
    }

    while cache.rows.len() < info.rows {
        cache.rows.push(CachedRow {
            segments: Vec::new(),
        });
    }
    cache.rows.truncate(info.rows);

    for (row, specs) in cache.rows.iter_mut().zip(row_specs.iter()) {
        if row.segments.len() > specs.len() {
            row.segments.truncate(specs.len());
        }

        for (index, spec) in specs.iter().enumerate() {
            if index >= row.segments.len() {
                let mut buffer = Buffer::new(font_system, metrics);
                buffer.set_wrap(glyphon::Wrap::None);
                buffer.set_size(None, None);
                row.segments.push(CachedSegment {
                    col: spec.col,
                    runs: spec.runs.clone(),
                    buffer,
                });
            } else if row.segments[index].col == spec.col && row.segments[index].runs == spec.runs {
                continue;
            } else {
                let segment = &mut row.segments[index];
                segment.col = spec.col;
                segment.runs = spec.runs.clone();
            }

            let segment = &mut row.segments[index];
            let spans: Vec<(&str, Attrs)> = segment
                .runs
                .iter()
                .map(|run| {
                    let attrs = Attrs::new()
                        .family(Family::Name(info.font_family))
                        .weight(if run.bold {
                            Weight::BOLD
                        } else {
                            Weight::NORMAL
                        })
                        .style(if run.italic {
                            Style::Italic
                        } else {
                            Style::Normal
                        })
                        .color(Color::rgb(run.color[0], run.color[1], run.color[2]));
                    (run.text.as_str(), attrs)
                })
                .collect();
            let default_attrs = Attrs::new().family(Family::Name(info.font_family));
            segment
                .buffer
                .set_rich_text(spans, &default_attrs, Shaping::Advanced, None);
            segment.buffer.shape_until_scroll(font_system, false);
        }
    }
}

fn draw_chrome_quads(chrome: &ChromeFrame, quads: &mut Vec<QuadVertex>) {
    let palette = chrome.palette;
    let layout = chrome.layout;
    let bar_color = rgb_array(mix(palette.background, palette.foreground, 0.06));
    let bg = rgb_array(palette.background);
    let accent = rgb_array(palette.ansi[4]);
    let bar = layout.bar;
    push_rect(quads, bar.x, bar.y, bar.w, bar.h, bar_color);

    for (index, slot) in layout.tabs.iter().enumerate() {
        if index != layout.active {
            continue;
        }
        push_rect(
            quads,
            slot.rect.x,
            slot.rect.y,
            slot.rect.w,
            slot.rect.h,
            bg,
        );
        let line_h = (2.0 * layout.scale).max(1.0);
        push_rect(
            quads,
            slot.rect.x,
            slot.rect.bottom() - line_h,
            slot.rect.w,
            line_h,
            accent,
        );
    }

    if let Some(search) = &chrome.search {
        let rect = search.rect;
        let search_bg = rgb_array(mix(palette.background, palette.foreground, 0.09));
        let border = rgb_array(mix(palette.background, palette.foreground, 0.22));
        push_rect(quads, rect.x, rect.y, rect.w, rect.h, search_bg);
        push_rect(quads, rect.x, rect.bottom() - 1.0, rect.w, 1.0, border);
    }
}

fn build_chrome_labels(chrome: &ChromeFrame) -> Vec<(ChromeLabel, (f32, f32))> {
    let layout = chrome.layout;
    let palette = chrome.palette;
    let font_size = chrome.font_size.max(8.0);
    let line_height = (font_size * 1.25).round();
    let bar = layout.bar;
    let top = bar.y + ((bar.h - line_height) * 0.5).max(0.0);
    let tab_bg = mix(palette.background, palette.foreground, 0.06);
    let dim = mix(tab_bg, palette.foreground, 0.62);
    let close_dim = mix(tab_bg, palette.foreground, 0.45);
    let family = chrome.font_family.to_string();
    let mut labels: Vec<(ChromeLabel, (f32, f32))> = Vec::new();

    let push = |labels: &mut Vec<(ChromeLabel, (f32, f32))>,
                text: &str,
                bold: bool,
                color: Rgb,
                position: (f32, f32)| {
        labels.push((
            ChromeLabel {
                text: text.to_string(),
                bold,
                color,
                font_size,
                family: family.clone(),
            },
            position,
        ));
    };

    for (index, tab) in chrome.tabs.iter().enumerate() {
        let Some(slot) = layout.tabs.get(index) else {
            continue;
        };
        let title = truncate_title(tab.title, slot.max_chars);
        let color = if tab.active { palette.foreground } else { dim };
        push(&mut labels, &title, tab.active, color, (slot.label.x, top));

        let close_color = if tab.active {
            palette.foreground
        } else {
            close_dim
        };
        push(
            &mut labels,
            "\u{00d7}",
            false,
            close_color,
            (slot.close.x + (slot.close.w - chrome.char_w) * 0.5, top),
        );
    }

    push(
        &mut labels,
        "+",
        false,
        close_dim,
        (layout.plus.x + (layout.plus.w - chrome.char_w) * 0.5, top),
    );

    if let Some(search) = &chrome.search {
        let rect = search.rect;
        let search_top = rect.y + ((rect.h - line_height) * 0.5).max(0.0);
        let pad = 10.0 * layout.scale;
        push(
            &mut labels,
            search.label,
            false,
            palette.foreground,
            (rect.x + pad, search_top),
        );

        if !search.status.is_empty() {
            let chars = search.status.chars().count() as f32;
            push(
                &mut labels,
                search.status,
                false,
                dim,
                (
                    (rect.right() - pad - chars * chrome.char_w).max(rect.x + pad),
                    search_top,
                ),
            );
        }
    }

    labels
}

fn shape_label(
    font_system: &mut FontSystem,
    metrics: Metrics,
    family: &str,
    text: &str,
    bold: bool,
    color: Rgb,
) -> Buffer {
    let mut buffer = Buffer::new(font_system, metrics);
    buffer.set_wrap(glyphon::Wrap::None);
    buffer.set_size(None, None);
    let attrs = Attrs::new()
        .family(Family::Name(family))
        .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
        .color(Color::rgb(color.r, color.g, color.b));
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    buffer
}

#[cfg(target_os = "windows")]
fn default_backends() -> Vec<Backends> {
    // Prefer OpenGL: on Windows the GL driver footprint is far smaller than
    // DX12/Vulkan (roughly 40 MB vs 250 MB private bytes on Intel GPUs).
    vec![Backends::GL, Backends::DX12]
}

#[cfg(target_os = "macos")]
fn default_backends() -> Vec<Backends> {
    vec![Backends::METAL]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_backends() -> Vec<Backends> {
    vec![Backends::GL, Backends::VULKAN]
}

fn backend_order() -> Vec<Backends> {
    if let Ok(value) = std::env::var("SERTTY_BACKEND") {
        match value.to_ascii_lowercase().as_str() {
            "gl" => return vec![Backends::GL],
            "dx12" => return vec![Backends::DX12],
            "vulkan" => return vec![Backends::VULKAN],
            "metal" => return vec![Backends::METAL],
            _ => {}
        }
    }
    default_backends()
}

fn to_glyphon_color(rgb: alacritty_terminal::vte::ansi::Rgb) -> Color {
    Color::rgb(rgb.r, rgb.g, rgb.b)
}

fn build_quad_pipeline(
    device: &wgpu::Device,
    format: TextureFormat,
) -> (RenderPipeline, wgpu::Buffer, BindGroup, wgpu::Buffer) {
    // The surface format decides whether shader colors need sRGB->linear conversion.
    let (convert_name, convert_fn) = if format.is_srgb() {
        (CONVERT_SRGB, LINEAR_CONVERT_FN)
    } else {
        (CONVERT_PASSTHROUGH, PASSTHROUGH_FN)
    };
    let source = format!(
        "{convert_fn}\n{}",
        SHADER_TEMPLATE.replace("__CONVERT__", convert_name)
    );
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("sertty quad shader"),
        source: ShaderSource::Wgsl(Cow::Owned(source)),
    });

    let bind_group_layout: BindGroupLayout =
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sertty quad globals layout"),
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

    let globals_buffer = device.create_buffer(&BufferDescriptor {
        label: Some("sertty quad globals"),
        size: std::mem::size_of::<Globals>() as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sertty quad globals bind group"),
        layout: &bind_group_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals_buffer.as_entire_binding(),
        }],
    });

    let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("sertty quad pipeline layout"),
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });

    let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("sertty quad pipeline"),
        layout: Some(&pipeline_layout),
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(VertexBufferLayout {
                array_stride: std::mem::size_of::<QuadVertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
            })],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let vertex_buffer = device.create_buffer(&BufferDescriptor {
        label: Some("sertty quad vertices"),
        size: (MIN_VERTEX_CAPACITY * std::mem::size_of::<QuadVertex>()) as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    (pipeline, globals_buffer, bind_group, vertex_buffer)
}

fn push_rect(quads: &mut Vec<QuadVertex>, x: f32, y: f32, w: f32, h: f32, color: [u8; 3]) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let c = [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        1.0,
    ];
    let (x1, y1) = (x + w, y + h);
    quads.extend_from_slice(&[
        QuadVertex {
            pos: [x, y],
            color: c,
        },
        QuadVertex {
            pos: [x1, y],
            color: c,
        },
        QuadVertex {
            pos: [x, y1],
            color: c,
        },
        QuadVertex {
            pos: [x, y1],
            color: c,
        },
        QuadVertex {
            pos: [x1, y],
            color: c,
        },
        QuadVertex {
            pos: [x1, y1],
            color: c,
        },
    ]);
}

fn rgb_array(rgb: alacritty_terminal::vte::ansi::Rgb) -> [u8; 3] {
    [rgb.r, rgb.g, rgb.b]
}

/// Walk the visible grid and produce (a) row text runs and (b) background/cursor/decor quads.
fn build_scene(
    term: &Term<EventProxy>,
    info: &FrameInfo,
    quads: &mut Vec<QuadVertex>,
) -> Vec<Vec<SegmentSpec>> {
    let palette = info.palette;
    let dynamic = term.colors();
    let grid = term.grid();
    let display_offset = grid.display_offset() as i32;
    let content = term.renderable_content();
    let cursor_point = content.cursor.point;
    let cursor_shape = content.cursor.shape;
    let selection = term.selection.as_ref().and_then(|s| s.to_range(term));

    let cw = info.metrics.cell_w;
    let ch = info.metrics.cell_h;
    let pad_x = info.origin_x + info.padding_x;
    let pad_y = info.origin_y + info.padding_y;
    let bg_default = rgb_array(palette.background);
    let selection_color = rgb_array(palette.selection);
    let cursor_color = rgb_array(resolve_named(NamedColor::Cursor, dynamic, palette));
    let highlight_normal = rgb_array(mix(palette.background, palette.ansi[3], 0.42));
    let highlight_current = rgb_array(mix(palette.ansi[3], palette.foreground, 0.18));

    let cursor_visible = info.cursor_visible && cursor_shape != CursorShape::Hidden;
    let block_fill = cursor_visible && info.focused && cursor_shape == CursorShape::Block;
    let underline_h = (info.metrics.font_size * UNDERLINE_FACTOR).round().max(1.0);

    // Search matches are sorted by line then column (produced by search scanning).
    let search = info.search_matches;
    let mut match_cursor = 0usize;
    let mut rows: Vec<Vec<SegmentSpec>> = Vec::with_capacity(info.rows);

    for row in 0..info.rows {
        let line = Line(row as i32 - display_offset);
        while match_cursor < search.len() && search[match_cursor].line < line.0 {
            match_cursor += 1;
        }
        let line_start = match_cursor;
        while match_cursor < search.len() && search[match_cursor].line == line.0 {
            match_cursor += 1;
        }
        let line_matches = &search[line_start..match_cursor];
        let row_top = pad_y + row as f32 * ch;
        let mut specs: Vec<SegmentSpec> = Vec::new();
        let mut current: Option<SegmentSpec> = None;
        let mut bg_run: Option<(usize, [u8; 3])> = None;

        let flush_bg =
            |quads: &mut Vec<QuadVertex>, bg_run: &mut Option<(usize, [u8; 3])>, end: usize| {
                if let Some((start, color)) = bg_run.take() {
                    let x = pad_x + start as f32 * cw;
                    let w = (end - start) as f32 * cw + BG_OVERLAP;
                    push_rect(quads, x, row_top, w, ch, color);
                }
            };

        for col in 0..info.cols {
            let point = Point::new(line, Column(col));
            let cell: &Cell = &grid[point];
            let flags = cell.flags;

            // Resolve fg/bg, applying SGR reverse and dim.
            let mut fg = resolve_color(cell.fg, dynamic, palette);
            let mut bg = resolve_color(cell.bg, dynamic, palette);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::DIM) {
                fg = mix(bg, fg, 0.66);
            }

            let selected = selection
                .as_ref()
                .is_some_and(|range| range.contains(point));
            let is_cursor_cell = block_fill && cursor_point == point;
            let search_hit = line_matches.iter().enumerate().find_map(|(offset, m)| {
                (col >= m.start_col && col <= m.end_col).then_some(line_start + offset)
            });

            let mut cell_bg = rgb_array(bg);
            let mut text_fg = rgb_array(fg);
            if selected {
                cell_bg = selection_color;
            }
            if let Some(match_index) = search_hit {
                if Some(match_index) == info.search_current {
                    cell_bg = highlight_current;
                    text_fg = bg_default;
                } else {
                    cell_bg = highlight_normal;
                }
            }
            if is_cursor_cell {
                // Cursor card overrides selection; glyph is painted in the old background color.
                cell_bg = cursor_color;
                text_fg = rgb_array(bg);
            }

            // Merge horizontal runs of identical non-default background.
            match &bg_run {
                Some((_, color)) if *color == cell_bg && cell_bg != bg_default => {}
                Some(_) => {
                    flush_bg(quads, &mut bg_run, col);
                    if cell_bg != bg_default {
                        bg_run = Some((col, cell_bg));
                    }
                }
                None => {
                    if cell_bg != bg_default {
                        bg_run = Some((col, cell_bg));
                    }
                }
            }

            // Underline and strikethrough decorations.
            let underline_color = cell
                .underline_color()
                .map(|c| rgb_array(resolve_color(c, dynamic, palette)))
                .unwrap_or(text_fg);
            let x = pad_x + col as f32 * cw;
            if flags.intersects(Flags::ALL_UNDERLINES) {
                let y = row_top + ch - underline_h - 0.5;
                if flags.contains(Flags::DOUBLE_UNDERLINE) {
                    push_rect(quads, x, y, cw, underline_h, underline_color);
                    push_rect(
                        quads,
                        x,
                        y - underline_h * 1.5,
                        cw,
                        underline_h,
                        underline_color,
                    );
                } else {
                    push_rect(quads, x, y, cw, underline_h, underline_color);
                }
            }
            if flags.contains(Flags::STRIKEOUT) {
                let y = row_top + ch * 0.5 - underline_h * 0.5;
                push_rect(quads, x, y, cw, underline_h, text_fg);
            }

            // Collect text, skipping spacers used by wide glyphs.
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let hidden = flags.contains(Flags::HIDDEN);
            let ch = if hidden { ' ' } else { cell.c };
            let extras = if hidden { None } else { cell.zerowidth() };
            let bold = flags.contains(Flags::BOLD);
            let italic = flags.contains(Flags::ITALIC);
            let non_ascii =
                !ch.is_ascii() || extras.is_some_and(|list| list.iter().any(|c| !c.is_ascii()));
            if non_ascii {
                // Isolate non-ASCII cells so fallback advances cannot shift later cells.
                if let Some(segment) = current.take() {
                    specs.push(segment);
                }
                let mut text = String::with_capacity(4);
                text.push(ch);
                if let Some(list) = extras {
                    text.extend(list.iter());
                }
                specs.push(SegmentSpec {
                    col,
                    runs: vec![TextRun {
                        text,
                        color: text_fg,
                        bold,
                        italic,
                    }],
                });
                continue;
            }

            let segment = current.get_or_insert_with(|| SegmentSpec {
                col,
                runs: Vec::with_capacity(1),
            });
            match segment.runs.last_mut() {
                Some(last)
                    if last.color == text_fg && last.bold == bold && last.italic == italic =>
                {
                    last.text.push(ch);
                    if let Some(list) = extras {
                        last.text.extend(list.iter());
                    }
                }
                _ => {
                    let mut text = String::with_capacity(8);
                    text.push(ch);
                    if let Some(list) = extras {
                        text.extend(list.iter());
                    }
                    segment.runs.push(TextRun {
                        text,
                        color: text_fg,
                        bold,
                        italic,
                    });
                }
            }
        }
        if let Some(segment) = current.take() {
            specs.push(segment);
        }
        flush_bg(quads, &mut bg_run, info.cols);
        trim_trailing_spaces(&mut specs);
        rows.push(specs);
    }

    // Draw cursor shapes that are not inverted cell backgrounds.
    if cursor_visible {
        let cursor_row = cursor_point.line.0 + display_offset;
        let cursor_col = cursor_point.column.0;
        let in_view =
            cursor_row >= 0 && (cursor_row as usize) < info.rows && cursor_col < info.cols;
        if in_view {
            let row = cursor_row as usize;
            let x = pad_x + cursor_col as f32 * cw;
            let y = pad_y + row as f32 * ch;
            match cursor_shape {
                CursorShape::Block if !block_fill => stroke_rect(quads, x, y, cw, ch, cursor_color),
                CursorShape::HollowBlock => stroke_rect(quads, x, y, cw, ch, cursor_color),
                CursorShape::Beam => {
                    let w = (cw * 0.12).clamp(1.5, 3.0);
                    push_rect(quads, x, y, w, ch, cursor_color);
                }
                CursorShape::Underline => {
                    let h = (ch * 0.1).clamp(1.5, 3.0);
                    push_rect(quads, x, y + ch - h, cw, h, cursor_color);
                }
                _ => {}
            }
        }
    }

    rows
}

fn stroke_rect(quads: &mut Vec<QuadVertex>, x: f32, y: f32, w: f32, h: f32, color: [u8; 3]) {
    let t = 2.0_f32;
    push_rect(quads, x, y, w, t, color);
    push_rect(quads, x, y + h - t, w, t, color);
    push_rect(quads, x, y, t, h, color);
    push_rect(quads, x + w - t, y, t, h, color);
}

/// Remove trailing blanks so blank rows don't need shaping and comparisons stay stable.
fn trim_trailing_spaces(specs: &mut Vec<SegmentSpec>) {
    while let Some(segment) = specs.last_mut() {
        if segment.runs.is_empty() {
            specs.pop();
            continue;
        }
        let last = segment.runs.last_mut().unwrap();
        while last.text.ends_with(' ') {
            last.text.pop();
        }
        if !last.text.is_empty() {
            break;
        }
        segment.runs.pop();
        if segment.runs.is_empty() {
            specs.pop();
        } else {
            break;
        }
    }
}
