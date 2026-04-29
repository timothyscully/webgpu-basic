use std::sync::Arc;

use log::{error, info};
use wasm_bindgen::prelude::*;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::web::WindowAttributesExtWebSys,
    window::Window,
};

const WORKGROUP_SIZE: u32 = 8;

pub struct Application {
    instance: Arc<wgpu::Instance>,
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
}

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    compute_pipeline: wgpu::ComputePipeline,
    render_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    compute_bind_group_layout: wgpu::BindGroupLayout,
    render_bind_group_layout: wgpu::BindGroupLayout,
    target: ComputeTarget,
}

struct ComputeTarget {
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
    compute_bind_group: wgpu::BindGroup,
    render_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

impl Application {
    fn new() -> Self {
        Self {
            instance: Arc::new(wgpu::Instance::new(&wgpu::InstanceDescriptor::default())),
            window: None,
            gpu: None,
        }
    }

    fn create_window(event_loop: &ActiveEventLoop) -> Result<Arc<Window>, JsValue> {
        use wasm_bindgen::JsCast;

        let web_window = web_sys::window().ok_or_else(|| JsValue::from_str("missing window"))?;
        let document = web_window
            .document()
            .ok_or_else(|| JsValue::from_str("missing document"))?;
        let canvas = document
            .get_element_by_id("canvas")
            .ok_or_else(|| JsValue::from_str("missing #canvas element"))?;
        let html_canvas = canvas.unchecked_into::<web_sys::HtmlCanvasElement>();

        let attrs = Window::default_attributes().with_canvas(Some(html_canvas));
        event_loop
            .create_window(attrs)
            .map(Arc::new)
            .map_err(|err| JsValue::from_str(&err.to_string()))
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };

        let width = width.max(1);
        let height = height.max(1);

        if gpu.config.width == width && gpu.config.height == height {
            return;
        }

        gpu.config.width = width;
        gpu.config.height = height;
        gpu.surface.configure(&gpu.device, &gpu.config);
        gpu.target = create_compute_target(
            &gpu.device,
            &gpu.sampler,
            &gpu.compute_bind_group_layout,
            &gpu.render_bind_group_layout,
            width,
            height,
        );

        self.request_redraw();
    }

    fn render(&mut self) -> Result<(), wgpu::SurfaceError> {
        let Some(gpu) = &mut self.gpu else {
            return Ok(());
        };

        let surface_texture = gpu.surface.get_current_texture()?;
        let surface_view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame encoder"),
            });

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("compute image pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&gpu.compute_pipeline);
            pass.set_bind_group(0, &gpu.target.compute_bind_group, &[]);
            pass.dispatch_workgroups(
                gpu.target.width.div_ceil(WORKGROUP_SIZE),
                gpu.target.height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fullscreen triangle pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&gpu.render_pipeline);
            pass.set_bind_group(0, &gpu.target.render_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        gpu.queue.submit(Some(encoder.finish()));
        surface_texture.present();

        Ok(())
    }
}

impl ApplicationHandler<GpuEvent> for Application {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            match Self::create_window(event_loop) {
                Ok(window) => self.window = Some(window),
                Err(err) => {
                    error!("failed to create window: {err:?}");
                    event_loop.exit();
                    return;
                }
            }
        }

        if self.gpu.is_none() {
            let instance = self.instance.clone();
            let window = self.window.as_ref().expect("window").clone();

            wasm_bindgen_futures::spawn_local(async move {
                info!("initialising WebGPU");
                if let Err(err) = init_gpu(instance, window).await {
                    error!("failed to initialise WebGPU: {err:?}");
                }
            });
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => self.resize(size.width, size.height),
            WindowEvent::RedrawRequested => match self.render() {
                Ok(()) => self.request_redraw(),
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    if let Some(gpu) = &self.gpu {
                        self.resize(gpu.config.width, gpu.config.height);
                    }
                }
                Err(wgpu::SurfaceError::OutOfMemory) => event_loop.exit(),
                Err(wgpu::SurfaceError::Timeout) => {}
                Err(wgpu::SurfaceError::Other) => {}
            },
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: GpuEvent) {
        match event {
            GpuEvent::Ready(gpu) => {
                self.gpu = Some(*gpu);
                self.request_redraw();
            }
        }
    }
}

enum GpuEvent {
    Ready(Box<GpuState>),
}

pub fn run() -> Result<(), JsValue> {
    let event_loop = EventLoop::<GpuEvent>::with_user_event()
        .build()
        .map_err(|err| JsValue::from_str(&err.to_string()))?;
    let proxy = event_loop.create_proxy();

    APP_PROXY.with(|cell| {
        *cell.borrow_mut() = Some(proxy);
    });

    let mut app = Application::new();
    event_loop
        .run_app(&mut app)
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

thread_local! {
    static APP_PROXY: std::cell::RefCell<Option<winit::event_loop::EventLoopProxy<GpuEvent>>> =
        const { std::cell::RefCell::new(None) };
}

async fn init_gpu(instance: Arc<wgpu::Instance>, window: Arc<Window>) -> Result<(), JsValue> {
    let size = window.inner_size();
    let surface = instance
        .create_surface(window)
        .map_err(|err| JsValue::from_str(&err.to_string()))?;

    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })
        .await
        .map_err(|err| JsValue::from_str(&err.to_string()))?;

    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|err| JsValue::from_str(&err.to_string()))?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|format| format.is_srgb())
        .unwrap_or(caps.formats[0]);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: caps
            .present_modes
            .iter()
            .copied()
            .find(|mode| *mode == wgpu::PresentMode::Fifo)
            .unwrap_or(caps.present_modes[0]),
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);

    let compute_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("compute example shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/compute_example.wgsl").into()),
    });
    let fullscreen_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fullscreen triangle shader"),
        source: wgpu::ShaderSource::Wgsl(
            include_str!("../shaders/fullscreen_triangle.wgsl").into(),
        ),
    });

    let compute_bind_group_layout =
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("compute bind group layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            }],
        });

    let render_bind_group_layout =
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render bind group layout"),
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

    let compute_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("compute pipeline layout"),
        bind_group_layouts: &[&compute_bind_group_layout],
        push_constant_ranges: &[],
    });
    let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("compute pipeline"),
        layout: Some(&compute_pipeline_layout),
        module: &compute_shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });

    let render_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("render pipeline layout"),
        bind_group_layouts: &[&render_bind_group_layout],
        push_constant_ranges: &[],
    });
    let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("fullscreen triangle pipeline"),
        layout: Some(&render_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &fullscreen_shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &fullscreen_shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("compute texture sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let target = create_compute_target(
        &device,
        &sampler,
        &compute_bind_group_layout,
        &render_bind_group_layout,
        config.width,
        config.height,
    );

    let gpu = GpuState {
        surface,
        device,
        queue,
        config,
        compute_pipeline,
        render_pipeline,
        sampler,
        compute_bind_group_layout,
        render_bind_group_layout,
        target,
    };

    APP_PROXY.with(|cell| {
        if let Some(proxy) = cell.borrow().as_ref() {
            let _ = proxy.send_event(GpuEvent::Ready(Box::new(gpu)));
        }
    });

    Ok(())
}

fn create_compute_target(
    device: &wgpu::Device,
    sampler: &wgpu::Sampler,
    compute_layout: &wgpu::BindGroupLayout,
    render_layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
) -> ComputeTarget {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("compute output texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let compute_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("compute bind group"),
        layout: compute_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    let render_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render bind group"),
        layout: render_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });

    ComputeTarget {
        _texture: texture,
        _view: view,
        compute_bind_group,
        render_bind_group,
        width,
        height,
    }
}
