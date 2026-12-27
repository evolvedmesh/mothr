//! The viewer's drawing, on the GPU: the decoded picture's planes go up as textures as they are
//! (no conversion on the processor), and one draw turns them to RGB and scales them into place.

use crate::yuv::{Format, Picture};
use anyhow::{Context as _, bail};
use std::sync::Arc;
use winit::window::Window;

const SHADER: &str = r#"
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

// One triangle that covers the viewport.
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4f(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2f(p.x, 1.0 - p.y);
    return o;
}

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma1: texture_2d<f32>;
@group(0) @binding(2) var chroma2: texture_2d<f32>;
@group(0) @binding(3) var picture_sampler: sampler;

// BT.709, limited range.
fn rgb(y: f32, u: f32, v: f32) -> vec4f {
    let l = (y - 16.0 / 255.0) * (255.0 / 219.0);
    let cb = (u - 128.0 / 255.0) * (255.0 / 224.0);
    let cr = (v - 128.0 / 255.0) * (255.0 / 224.0);
    return vec4f(clamp(vec3f(l + 1.5748 * cr, l - 0.1873 * cb - 0.4681 * cr, l + 1.8556 * cb), vec3f(0.0), vec3f(1.0)), 1.0);
}

@fragment
fn nv12(i: Out) -> @location(0) vec4f {
    let uv = textureSample(chroma1, picture_sampler, i.uv).rg;
    return rgb(textureSample(luma, picture_sampler, i.uv).r, uv.x, uv.y);
}

// The control panel: colours as they are, premultiplied.
@fragment
fn over(i: Out) -> @location(0) vec4f {
    return textureSample(luma, picture_sampler, i.uv);
}

@fragment
fn i420(i: Out) -> @location(0) vec4f {
    return rgb(textureSample(luma, picture_sampler, i.uv).r, textureSample(chroma1, picture_sampler, i.uv).r, textureSample(chroma2, picture_sampler, i.uv).r);
}
"#;

/// A picture's planes on the GPU.
struct Planes {
    size: (u32, u32),
    format: Format,
    textures: Vec<wgpu::Texture>,
    bind: wgpu::BindGroup,
}

/// A picture that lies over the stream.
struct Over {
    size: (u32, u32),
    bind: wgpu::BindGroup,
}

/// Where a picture goes in the window: x, y, width, height, in its pixels.
pub type Rect = (u32, u32, u32, u32);

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// What is drawn into: the surface's format without the sRGB encoding (the picture's
    /// values are already gamma-encoded).
    view_format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    nv12: wgpu::RenderPipeline,
    i420: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
    panel: Option<Over>,
    /// One dark pixel, over a stream that isn't being controlled.
    shade: Option<Over>,
    sampler: wgpu::Sampler,
    planes: Option<Planes>,
    /// What draws, for the log.
    pub adapter: String,
}

impl Renderer {
    pub fn new(window: Arc<Window>) -> anyhow::Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(window.clone())));
        let surface = instance.create_surface(window.clone()).context("no surface to draw on")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: Some(&surface), apply_limit_buckets: false })).context("no GPU to draw with")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("mothr-view"), required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()), ..Default::default() })).context("the GPU didn't open")?;
        let size = window.inner_size();
        let mut config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).context("the window can't be drawn on")?;
        let caps = surface.get_capabilities(&adapter);
        // The newest picture as soon as it's ready, without tearing; else in step with the screen.
        config.present_mode = [wgpu::PresentMode::Mailbox, wgpu::PresentMode::FifoRelaxed].into_iter().find(|m| caps.present_modes.contains(m)).unwrap_or(wgpu::PresentMode::Fifo);
        config.desired_maximum_frame_latency = 1;
        let view_format = config.format.remove_srgb_suffix();
        if view_format != config.format {
            config.view_formats = vec![view_format];
        }
        surface.configure(&device, &config);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("yuv"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yuv"),
            entries: &[texture(0), texture(1), texture(2), wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("yuv"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = |entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: view_format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (nv12, i420) = (pipeline("nv12", None), pipeline("i420", None));
        let over = pipeline("over", Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("yuv"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let info = adapter.get_info();
        let mut me = Self { surface, device, queue, config, view_format, layout, nv12, i420, over, panel: None, shade: None, sampler, planes: None, adapter: format!("{} ({:?})", info.name, info.backend) };
        me.shade = Some(me.make_over(1, 1, &[0, 0, 0, 110]));
        Ok(me)
    }

    /// Follow the window's size.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Put a picture on the GPU, to be drawn next.
    pub fn upload(&mut self, pic: &Picture) {
        if self.planes.as_ref().is_none_or(|p| p.size != (pic.width, pic.height) || p.format != pic.format) {
            self.planes = Some(self.make_planes(pic));
        }
        let planes = self.planes.as_ref().expect("made above");
        let (cw, ch) = pic.chroma();
        for (i, tex) in planes.textures.iter().enumerate() {
            let (w, h) = if i == 0 { (pic.width, pic.height) } else { (cw, ch) };
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &pic.planes[i],
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pic.stride(i) as u32), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
    }

    /// The control panel as it looks now (RGBA, premultiplied).
    pub fn set_panel(&mut self, width: u32, height: u32, data: &[u8]) {
        self.panel = Some(self.make_over(width, height, data));
    }

    fn make_over(&self, width: u32, height: u32, data: &[u8]) -> Over {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("over"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
            size,
        );
        let view = texture.create_view(&Default::default());
        // The layout has three pictures; this one stands in for all.
        let bind = self.bind([&view, &view, &view]);
        Over { size: (width, height), bind }
    }

    fn bind(&self, views: [&wgpu::TextureView; 3]) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yuv"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(views[1]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(views[2]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    fn make_planes(&self, pic: &Picture) -> Planes {
        let (cw, ch) = pic.chroma();
        let plane = |label, w, h, format| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let textures = match pic.format {
            Format::Nv12 => vec![plane("y", pic.width, pic.height, wgpu::TextureFormat::R8Unorm), plane("uv", cw, ch, wgpu::TextureFormat::Rg8Unorm)],
            Format::I420 => vec![plane("y", pic.width, pic.height, wgpu::TextureFormat::R8Unorm), plane("u", cw, ch, wgpu::TextureFormat::R8Unorm), plane("v", cw, ch, wgpu::TextureFormat::R8Unorm)],
        };
        let views: Vec<wgpu::TextureView> = textures.iter().map(|t| t.create_view(&Default::default())).collect();
        // NV12 has no third plane: its second stands in, unread.
        let third = views.get(2).unwrap_or(&views[1]);
        let bind = self.bind([&views[0], &views[1], third]);
        Planes { size: (pic.width, pic.height), format: pic.format, textures, bind }
    }

    /// Draw the picture into `place`, black around it; darker with `shaded`; the panel over it
    /// with its corner at `panel`.
    pub fn draw(&mut self, place: Rect, shaded: bool, panel: Option<(u32, u32)>) -> anyhow::Result<()> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Ok(()),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => bail!("the window's surface refused the frame"),
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(self.view_format), ..Default::default() });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("draw") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let (across, down) = (self.config.width, self.config.height);
            let mut put = |pipeline: &wgpu::RenderPipeline, bind: &wgpu::BindGroup, (x, y, w, h): Rect| {
                let (x, y) = (x.min(across - 1), y.min(down - 1));
                let (w, h) = (w.clamp(1, across - x), h.clamp(1, down - y));
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..3, 0..1);
            };
            if let Some(planes) = &self.planes {
                put(if planes.format == Format::Nv12 { &self.nv12 } else { &self.i420 }, &planes.bind, place);
                if let Some(shade) = self.shade.as_ref().filter(|_| shaded) {
                    put(&self.over, &shade.bind, place);
                }
            }
            if let (Some((x, y)), Some(p)) = (panel, &self.panel) {
                put(&self.over, &p.bind, (x, y, p.size.0, p.size.1));
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shader_compiles() {
        let module = naga::front::wgsl::parse_str(super::SHADER).expect("the shader parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).expect("the shader is valid");
        for entry in ["vs", "nv12", "i420", "over"] {
            assert!(module.entry_points.iter().any(|e| e.name == entry), "{entry}");
        }
    }
}
