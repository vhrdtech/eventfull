//! A headless wgpu device, an offscreen target, GPU timestamps around a render pass and reading the target back.

use std::time::Duration;

/// The target's format: gamma space, as egui's renderer wants it.
pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The longest wait for the GPU to finish a frame.
const WAIT_MAX: Duration = Duration::from_secs(30);

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Which adapter to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    /// The PC's GPU, a discrete or integrated one first.
    Gpu,
    /// A CPU adapter (lavapipe, llvmpipe, WARP): the software fallback.
    Software,
    /// A CPU adapter where there is one, else any: the tests' pick, as egui_kittest's.
    Any,
}

/// A device and its queue, with timestamps when the adapter has them.
pub(crate) struct Gpu {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// The adapter's name, driver and type.
    pub(crate) name: String,
    timestamps: Option<Timestamps>,
}

struct Timestamps {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    period_ns: f64,
}

impl Gpu {
    /// The adapter of `pick` and a device with its limits; timestamps when it has them.
    pub(crate) fn new(pick: Pick) -> Res<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY | wgpu::Backends::GL));
        let rank = |a: &wgpu::Adapter| {
            let cpu = a.get_info().device_type == wgpu::DeviceType::Cpu;
            match (pick, cpu) {
                (Pick::Gpu, false) | (Pick::Software | Pick::Any, true) => 0,
                (Pick::Any, false) => 1,
                _ => 2,
            }
        };
        let adapter = adapters.into_iter().min_by_key(rank).ok_or("no wgpu adapter")?;
        let info = adapter.get_info();
        if rank(&adapter) > 1 {
            return Err(format!("no {pick:?} adapter; the only one is {} ({:?})", info.name, info.device_type).into());
        }
        let has_timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let features = if has_timestamps {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gpu-rows"),
            required_features: features,
            required_limits: adapter.limits(),
            ..Default::default()
        }))?;
        let timestamps = has_timestamps.then(|| Timestamps {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("pass"), ty: wgpu::QueryType::Timestamp, count: 2 }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timestamps"),
                size: 16,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timestamps read"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            period_ns: f64::from(queue.get_timestamp_period()),
        });
        let name = format!("{} ({:?}, {:?}, {})", info.name, info.device_type, info.backend, info.driver_info);
        Ok(Gpu { device, queue, name, timestamps })
    }

    /// The timestamp writes of a render pass, at its start and end; none without timestamps.
    pub(crate) fn pass_timestamps(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.timestamps.as_ref().map(|t| wgpu::RenderPassTimestampWrites {
            query_set: &t.set,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        })
    }

    /// Copies the pass's timestamps out after it, in the same encoder.
    pub(crate) fn resolve_timestamps(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(t) = &self.timestamps {
            encoder.resolve_query_set(&t.set, 0..2, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.read, 0, 16);
        }
    }

    /// Waits for the GPU to finish what was submitted.
    pub(crate) fn wait(&self) -> Res<()> {
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(WAIT_MAX) })?;
        Ok(())
    }

    /// The last pass's GPU time in milliseconds, after [Self::wait]; none without timestamps.
    pub(crate) fn pass_ms(&self) -> Res<Option<f64>> {
        let Some(t) = &self.timestamps else { return Ok(None) };
        let slice = t.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.wait()?;
        let ticks: [u64; 2] = {
            let view = slice.get_mapped_range()?;
            let mut v = [0u64; 2];
            bytemuck::cast_slice_mut::<u64, u8>(&mut v).copy_from_slice(&view);
            v
        };
        t.read.unmap();
        Ok(Some(ticks[1].wrapping_sub(ticks[0]) as f64 * t.period_ns / 1e6))
    }
}

/// An offscreen colour target `w` by `h` pixels that can be read back.
pub(crate) struct Target {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) w: u32,
    pub(crate) h: u32,
}

impl Target {
    pub(crate) fn new(gpu: &Gpu, w: u32, h: u32) -> Target {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Target { texture, view, w, h }
    }

    /// The target's pixels, RGBA rows top down, `w * 4` bytes a row.
    pub(crate) fn read(&self, gpu: &Gpu) -> Res<Vec<u8>> {
        let row = self.w * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(padded) * u64::from(self.h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(self.h),
                },
            },
            wgpu::Extent3d { width: self.w, height: self.h, depth_or_array_layers: 1 },
        );
        gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        gpu.wait()?;
        let view = slice.get_mapped_range()?;
        let mut out = Vec::with_capacity((row * self.h) as usize);
        for r in view.chunks(padded as usize) {
            out.extend_from_slice(r.get(..row as usize).ok_or("a short row")?);
        }
        Ok(out)
    }
}
