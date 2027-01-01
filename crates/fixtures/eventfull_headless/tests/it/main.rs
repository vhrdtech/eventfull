//! What a harness leaves behind.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_headless::gpu_harness;

/// wgpu tells that work is done only to who waits for the device, and nothing here does but the harness.
#[test]
fn a_harness_that_drops_leaves_its_device_idle() {
    let (builder, render_state) = gpu_harness::<()>();
    let harness = builder.build_ui(|_| {});
    let encoder = render_state.device.create_command_encoder(&Default::default());
    render_state.queue.submit([encoder.finish()]);
    let is_done = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&is_done);
    render_state.queue.on_submitted_work_done(move || done.store(true, Ordering::Release));
    drop(harness);
    assert!(is_done.load(Ordering::Acquire), "the harness waited for what was submitted");
}
