//! WebGPU visual validation of a trained luminance model on compressed video.

use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use burn::tensor::Device;
use clap::Parser;
use nictus_trainer::inference::LumaEnhancer;
use nictus_trainer_app::{VideoInputArgs, VideoRoundTrip, VideoRoundTripOptions};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle},
    window::{Window, WindowId},
};

const WINDOW_WIDTH: f64 = 1280.0;
const WINDOW_HEIGHT: f64 = 720.0;
const PREVIEW_QUEUE_DEPTH: usize = 2;
const SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let position = positions[index];
    var output: VertexOutput;
    output.position = vec4<f32>(position, 0.0, 1.0);
    output.uv = vec2<f32>((position.x + 1.0) * 0.5, (1.0 - position.y) * 0.5);
    return output;
}

@group(0) @binding(0) var frame_texture: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let luma = textureSample(frame_texture, frame_sampler, input.uv).r;
    return vec4<f32>(luma, luma, luma, 1.0);
}
"#;

#[derive(Debug, Parser)]
#[command(
    name = "nictus-validate",
    about = "Compare compressed and model-enhanced luminance after an AV1 round trip"
)]
struct Args {
    #[command(flatten)]
    video: VideoInputArgs,

    /// Trainer checkpoint directory containing model.bpk and model-config.txt.
    #[arg(long, default_value = "checkpoints/nictus-luma")]
    checkpoint: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let (sender, receiver) = sync_channel(PREVIEW_QUEUE_DEPTH);
    let producer = spawn_validation(args, sender)?;
    let event_loop = EventLoop::new().context("create the validation event loop")?;
    let display_handle = event_loop.owned_display_handle();
    let mut application = ValidationApplication::new(receiver, producer, display_handle);
    let run_result = event_loop
        .run_app(&mut application)
        .context("run the validation event loop");
    let finish_result = application.finish();

    run_result?;
    let summary = finish_result?;
    println!(
        "validated {} frames at {}x{} and {} fps",
        summary.frames, summary.width, summary.height, summary.fps
    );

    Ok(())
}

struct ValidationSummary {
    frames: u64,
    width: u32,
    height: u32,
    fps: u8,
}

fn spawn_validation(
    args: Args,
    sender: SyncSender<PipelineMessage>,
) -> Result<JoinHandle<Result<ValidationSummary>>> {
    thread::Builder::new()
        .name("nictus-validation-source".to_owned())
        .spawn(move || {
            let device = Device::wgpu(Default::default());
            let enhancer = LumaEnhancer::from_checkpoint(device, &args.checkpoint)
                .with_context(|| format!("load model checkpoint {}", args.checkpoint.display()))?;
            let mut round_trip = VideoRoundTrip::open(
                &args.video.input,
                VideoRoundTripOptions {
                    bitrate: args.video.bitrate,
                    fps: args.video.fps,
                    include_original: false,
                },
            )?;

            let width = round_trip.width();
            let height = round_trip.height();
            let fps = round_trip.fps();

            if sender
                .send(PipelineMessage::Ready { width, height, fps })
                .is_err()
            {
                return Ok(ValidationSummary {
                    frames: 0,
                    width,
                    height,
                    fps,
                });
            }

            let run = round_trip.run(|frame| {
                let enhanced =
                    enhancer.enhance(frame.width, frame.height, frame.compressed.as_ref())?;

                let message = PipelineMessage::Frame(PreviewFrame {
                    width: frame.width,
                    height: frame.height,
                    presentation_time_us: frame.presentation_time_us,
                    compressed: frame.compressed.to_vec(),
                    enhanced,
                });

                Ok(sender.send(message).is_ok())
            })?;

            Ok(ValidationSummary {
                frames: run.frames,
                width,
                height,
                fps,
            })
        })
        .context("start the validation source thread")
}

enum PipelineMessage {
    Ready { width: u32, height: u32, fps: u8 },
    Frame(PreviewFrame),
}

struct PreviewFrame {
    width: u32,
    height: u32,
    presentation_time_us: u64,
    compressed: Vec<f32>,
    enhanced: Vec<f32>,
}

struct PendingFrame {
    frame: PreviewFrame,
    ready_at: Instant,
}

struct ValidationApplication {
    receiver: Option<Receiver<PipelineMessage>>,
    producer: Option<JoinHandle<Result<ValidationSummary>>>,
    display_handle: Option<OwnedDisplayHandle>,
    window: Option<std::sync::Arc<Window>>,
    renderer: Option<WgpuPreview>,
    pending: Option<PendingFrame>,
    timeline: Option<(Instant, u64)>,
    rendered_frames: u64,
    completed: Option<ValidationSummary>,
    error: Option<anyhow::Error>,
}

impl ValidationApplication {
    fn new(
        receiver: Receiver<PipelineMessage>,
        producer: JoinHandle<Result<ValidationSummary>>,
        display_handle: OwnedDisplayHandle,
    ) -> Self {
        Self {
            receiver: Some(receiver),
            producer: Some(producer),
            display_handle: Some(display_handle),
            window: None,
            renderer: None,
            pending: None,
            timeline: None,
            rendered_frames: 0,
            completed: None,
            error: None,
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        event_loop.exit();
    }

    fn poll_pipeline(&mut self) -> Result<Option<PreviewFrame>> {
        loop {
            let Some(receiver) = &self.receiver else {
                return Ok(None);
            };

            match receiver.try_recv() {
                Ok(PipelineMessage::Ready { width, height, fps }) => {
                    let Some(window) = &self.window else {
                        return Ok(None);
                    };

                    let display_handle = self
                        .display_handle
                        .take()
                        .ok_or_else(|| anyhow!("WebGPU display handle was already consumed"))?;

                    let renderer = WgpuPreview::new(window.clone(), display_handle, width, height)?;

                    self.renderer = Some(renderer);
                    self.timeline = None;

                    eprintln!(
                        "WebGPU preview ready: {width}x{height} at {fps} fps, \
                         left=compressed right=enhanced"
                    );
                }
                Ok(PipelineMessage::Frame(frame)) => return Ok(Some(frame)),
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    self.receiver = None;

                    return self
                        .join_producer()
                        .map(|summary| {
                            self.completed = Some(summary);
                            None
                        })
                        .map_err(Into::into);
                }
            }
        }
    }

    fn join_producer(&mut self) -> Result<ValidationSummary> {
        let producer = self
            .producer
            .take()
            .ok_or_else(|| anyhow!("validation producer was already joined"))?;

        producer
            .join()
            .map_err(|_| anyhow!("validation producer thread panicked"))?
    }

    fn schedule(&mut self, frame: PreviewFrame) {
        let (origin_instant, origin_time_us) = *self
            .timeline
            .get_or_insert_with(|| (Instant::now(), frame.presentation_time_us));

        let elapsed =
            Duration::from_micros(frame.presentation_time_us.saturating_sub(origin_time_us));

        let ready_at = origin_instant + elapsed;

        self.pending = Some(PendingFrame { frame, ready_at });
    }

    fn finish(&mut self) -> Result<ValidationSummary> {
        self.receiver = None;

        let producer_result = self.producer.take().map(|producer| {
            producer
                .join()
                .map_err(|_| anyhow!("validation producer thread panicked"))?
        });

        if let Some(error) = self.error.take() {
            return Err(error);
        }

        let summary = match self.completed.take() {
            Some(summary) => summary,
            None => producer_result
                .transpose()?
                .ok_or_else(|| anyhow!("validation producer produced no summary"))?,
        };

        self.renderer = None;
        self.window = None;

        Ok(summary)
    }
}

impl ApplicationHandler for ValidationApplication {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = Window::default_attributes()
            .with_title(
                "Nictus validation  |  left: compressed  |  right: model enhanced  |  close to exit",
            )
            .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = match event_loop.create_window(attributes) {
            Ok(window) => std::sync::Arc::new(window),
            Err(error) => {
                self.fail(event_loop, error.into());

                return;
            }
        };

        window.request_redraw();

        self.window = Some(window);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer
                    && let Err(error) = renderer.resize(size.width, size.height)
                {
                    self.fail(event_loop, error);

                    return;
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(renderer) = &mut self.renderer
                    && let Err(error) = renderer.render()
                {
                    self.fail(event_loop, error);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.error.is_some() {
            event_loop.exit();

            return;
        }

        if self.completed.is_some() {
            event_loop.set_control_flow(ControlFlow::Wait);

            return;
        }

        if self.pending.is_none() {
            match self.poll_pipeline() {
                Ok(Some(frame)) => self.schedule(frame),
                Ok(None) if self.receiver.is_none() => {
                    event_loop.set_control_flow(ControlFlow::Wait);

                    return;
                }
                Ok(None) => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(
                        Instant::now() + Duration::from_millis(5),
                    ));

                    return;
                }
                Err(error) => {
                    self.fail(event_loop, error);

                    return;
                }
            }
        }

        let Some(pending) = &self.pending else {
            return;
        };

        let now = Instant::now();
        if now < pending.ready_at {
            event_loop.set_control_flow(ControlFlow::WaitUntil(pending.ready_at));

            return;
        }

        let frame = self
            .pending
            .take()
            .expect("pending frame checked immediately above")
            .frame;
        let Some(renderer) = &mut self.renderer else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(5),
            ));

            return;
        };

        if let Err(error) = renderer.upload(&frame) {
            self.fail(event_loop, error);

            return;
        }

        self.rendered_frames += 1;

        if let Some(window) = &self.window {
            window.request_redraw();
        }

        if self.rendered_frames == 1 || self.rendered_frames.is_multiple_of(60) {
            eprintln!("validated frame {}", self.rendered_frames);
        }

        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(5),
        ));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.receiver = None;
    }
}

struct WgpuPreview {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    compressed_texture: wgpu::Texture,
    enhanced_texture: wgpu::Texture,
    compressed_bind_group: wgpu::BindGroup,
    enhanced_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

impl WgpuPreview {
    fn new(
        window: std::sync::Arc<Window>,
        display_handle: OwnedDisplayHandle,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display_handle),
        ));
        let surface = instance
            .create_surface(window)
            .context("create the WebGPU window surface")?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("select a WebGPU adapter")?;

        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .context("create the WebGPU preview device")?;

        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| anyhow!("WebGPU surface has no default configuration"))?;

        let capabilities = surface.get_capabilities(&adapter);
        if let Some(format) = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| !format.is_srgb())
        {
            config.format = format;
        }

        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nictus-preview-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nictus-preview-bind-group-layout"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nictus-preview-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("nictus-preview-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nictus-preview-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let compressed_texture = create_luma_texture(&device, width, height, "compressed");
        let enhanced_texture = create_luma_texture(&device, width, height, "enhanced");
        let compressed_view = compressed_texture.create_view(&Default::default());
        let enhanced_view = enhanced_texture.create_view(&Default::default());
        let compressed_bind_group = create_bind_group(
            &device,
            &bind_group_layout,
            &compressed_view,
            &sampler,
            "compressed",
        );

        let enhanced_bind_group = create_bind_group(
            &device,
            &bind_group_layout,
            &enhanced_view,
            &sampler,
            "enhanced",
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            compressed_texture,
            enhanced_texture,
            compressed_bind_group,
            enhanced_bind_group,
            width,
            height,
        })
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }

        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);

        Ok(())
    }

    fn upload(&self, frame: &PreviewFrame) -> Result<()> {
        if frame.width != self.width || frame.height != self.height {
            return Err(anyhow!(
                "preview frame {}x{} does not match texture {}x{}",
                frame.width,
                frame.height,
                self.width,
                self.height
            ));
        }

        let compressed = to_luma_bytes(&frame.compressed);
        let enhanced = to_luma_bytes(&frame.enhanced);

        write_luma_texture(
            &self.queue,
            &self.compressed_texture,
            &compressed,
            self.width,
            self.height,
        );
        write_luma_texture(
            &self.queue,
            &self.enhanced_texture,
            &enhanced,
            self.width,
            self.height,
        );

        Ok(())
    }

    fn render(&mut self) -> Result<()> {
        let (surface_texture, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);

                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);

                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return Ok(()),
        };

        if suboptimal {
            self.surface.configure(&self.device, &self.config);
        }

        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nictus-preview-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("nictus-preview-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });

            pass.set_pipeline(&self.pipeline);

            let half = self.config.width / 2;
            let left = fit_viewport(half, self.config.height, self.width, self.height, 0);
            let right = fit_viewport(
                self.config.width - half,
                self.config.height,
                self.width,
                self.height,
                half,
            );

            pass.set_bind_group(0, &self.compressed_bind_group, &[]);
            pass.set_viewport(left.0, left.1, left.2, left.3, 0.0, 1.0);
            pass.draw(0..3, 0..1);
            pass.set_bind_group(0, &self.enhanced_bind_group, &[]);
            pass.set_viewport(right.0, right.1, right.2, right.3, 0.0, 1.0);
            pass.draw(0..3, 0..1);
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(surface_texture);

        Ok(())
    }
}

fn create_luma_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn write_luma_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    pixels: &[u8],
    width: u32,
    height: u32,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn fit_viewport(
    area_width: u32,
    area_height: u32,
    source_width: u32,
    source_height: u32,
    x_offset: u32,
) -> (f32, f32, f32, f32) {
    let scale = f32::min(
        area_width as f32 / source_width as f32,
        area_height as f32 / source_height as f32,
    );
    
    let width = (source_width as f32 * scale).round().max(1.0);
    let height = (source_height as f32 * scale).round().max(1.0);
    let x = x_offset as f32 + (area_width as f32 - width) * 0.5;
    let y = (area_height as f32 - height) * 0.5;

    (x, y, width, height)
}

fn to_luma_bytes(source: &[f32]) -> Vec<u8> {
    source
        .iter()
        .map(|sample| (sample.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}
