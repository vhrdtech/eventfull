//! A program of the tests that computes on the GPU, as a module with that grant does: through wgpu, without a window.
//!
//! It gets no argument and no environment, as a module, so what to do is one line on its standard input: `adapter` looks
//! for a GPU, `work` multiplies 16 million numbers there too and checks every one, first with few buffers and then with
//! 512 MiB of them. The last line it says is `yes`, `no adapter` where it finds no GPU, or `failed` and why. A GPU that
//! the processor imitates is none.

use std::error::Error;
use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use wgpu::{
    Adapter, Backends, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages, CommandEncoderDescriptor,
    ComputePassDescriptor, ComputePipeline, ComputePipelineDescriptor, Device, DeviceDescriptor, DeviceType, Instance, InstanceDescriptor,
    InstanceFlags, MapMode, PipelineCompilationOptions, PollType, Queue, ShaderModuleDescriptor, ShaderSource,
};

/// How many numbers are multiplied: 256 rows of 65536. An `f32` holds every whole number up to here exactly.
const NUMBERS: u64 = 1 << 24;
/// The bytes of one buffer with all of them, 64 MiB.
const BUFFER: u64 = NUMBERS * 4;
/// What a pass multiplies by. A power of two, so every product is exact on every GPU.
const FACTOR: f32 = -0.5;
/// The numbers, one pass and a buffer to read back.
const BUFFERS_FEW: usize = 3;
/// 512 MiB, and more passes in between.
const BUFFERS_MANY: usize = 8;
/// How long the GPU may take for one round. Shorter than the tests wait, so a GPU that hangs is named.
const ROUND_MAX: Duration = Duration::from_secs(8);

const SHADER: &str = "
@group(0) @binding(0) var<storage, read> numbers: array<f32>;
@group(0) @binding(1) var<storage, read_write> products: array<f32>;

@compute @workgroup_size(256)
fn multiply(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.y * 65536u + id.x;
    products[at] = numbers[at] * -0.5;
}
";

fn main() -> ExitCode {
    let mut order = String::new();
    let done = io::stdin().read_line(&mut order).map_err(Box::from).and_then(|_| run(order.trim_end()));
    let (answer, code) = match done {
        Ok(true) => ("yes".to_owned(), ExitCode::SUCCESS),
        Ok(false) => ("no adapter".to_owned(), ExitCode::FAILURE),
        Err(error) => (format!("failed: {error}"), ExitCode::FAILURE),
    };
    match writeln!(io::stdout(), "{answer}") {
        Ok(()) => code,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Does what `order` says. False where there is no GPU.
fn run(order: &str) -> Result<bool, Box<dyn Error>> {
    let Some(adapter) = adapter() else { return Ok(false) };
    let info = adapter.get_info();
    writeln!(io::stdout(), "adapter {} ({} {})", info.name, info.driver, info.driver_info)?;
    match order {
        "adapter" => {}
        "work" => work(&adapter)?,
        _ => return Err(format!("an unknown order {order}").into()),
    }
    Ok(true)
}

/// The GPU of this PC, one with memory of its own first.
fn adapter() -> Option<Adapter> {
    let mut flags = InstanceFlags::default();
    // wgpu hides a driver that has not passed Vulkan's conformance tests, as Mesa's for Apple's GPUs, though it computes
    flags.insert(InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER);
    let instance = Instance::new(InstanceDescriptor {
        backends: Backends::PRIMARY,
        flags,
        ..InstanceDescriptor::new_without_display_handle()
    });
    let adapters = block_on(instance.enumerate_adapters(Backends::PRIMARY));
    let real = adapters.into_iter().filter(|adapter| adapter.get_info().device_type != DeviceType::Cpu);
    real.min_by_key(|adapter| match adapter.get_info().device_type {
        DeviceType::DiscreteGpu => 0,
        DeviceType::IntegratedGpu => 1,
        _ => 2,
    })
}

/// Both rounds on `adapter`, and how long each took.
fn work(adapter: &Adapter) -> Result<(), Box<dyn Error>> {
    let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let shader = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADER.into()) });
    let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("multiply"),
        compilation_options: PipelineCompilationOptions::default(),
        cache: None,
    });
    let bytes: Vec<u8> = numbers().flat_map(f32::to_ne_bytes).collect();
    for buffers in [BUFFERS_FEW, BUFFERS_MANY] {
        let started = Instant::now();
        round(&device, &queue, &pipeline, &bytes, buffers)?;
        let took = started.elapsed().as_millis();
        writeln!(io::stdout(), "{NUMBERS} numbers, {buffers} buffers of {BUFFER} bytes: {took} ms")?;
    }
    Ok(())
}

/// What the GPU multiplies: 1, 2, 3 and so on, so that a product in a wrong place shows.
fn numbers() -> impl Iterator<Item = f32> {
    let rows = 0..=u16::from(u8::MAX);
    rows.flat_map(|row| (0..=u16::MAX).map(move |column| f32::from(row) * 65536.0 + f32::from(column) + 1.0))
}

/// Multiplies `bytes` from buffer to buffer, reads the last of the `buffers` back and checks every number.
fn round(device: &Device, queue: &Queue, pipeline: &ComputePipeline, bytes: &[u8], buffers: usize) -> Result<(), Box<dyn Error>> {
    let passes = buffers.saturating_sub(2);
    let read = buffer(device, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let first = buffer(device, BufferUsages::STORAGE | BufferUsages::COPY_DST);
    queue.write_buffer(&first, 0, bytes);

    let mut commands = device.create_command_encoder(&CommandEncoderDescriptor::default());
    let mut last = first;
    let mut factor = 1.0;
    for _ in 0..passes {
        let next = buffer(device, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry { binding: 0, resource: last.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: next.as_entire_binding() },
            ],
        });
        let mut pass = commands.begin_compute_pass(&ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        // groups of 256 numbers: 256 of them are a row
        pass.dispatch_workgroups(256, 256, 1);
        drop(pass);
        last = next;
        factor *= FACTOR;
    }
    commands.copy_buffer_to_buffer(&last, 0, &read, 0, BUFFER);
    queue.submit([commands.finish()]);

    let (sender, mapped) = mpsc::channel();
    // nobody waits any more: the round has failed already
    read.map_async(MapMode::Read, .., move |result| drop(sender.send(result)));
    device.poll(PollType::Wait { submission_index: None, timeout: Some(ROUND_MAX) })?;
    mapped.try_recv()??;
    let products = read.get_mapped_range(..)?;
    let mut pairs = products.chunks_exact(4).zip(numbers());
    match pairs.position(|(product, number)| product != (number * factor).to_ne_bytes().as_slice()) {
        Some(wrong) => Err(format!("the product at {wrong} is wrong, with {buffers} buffers").into()),
        None => Ok(()),
    }
}

fn buffer(device: &Device, usage: BufferUsages) -> Buffer {
    device.create_buffer(&BufferDescriptor { label: None, size: BUFFER, usage, mapped_at_creation: false })
}
