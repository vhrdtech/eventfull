//! The fuzz target `camera-replies`: `eventfull_camera_v4l2::fuzz::replies` over libFuzzer's bytes (CAM-2).
#![no_main]

libfuzzer_sys::fuzz_target!(|input: &[u8]| {
    eventfull_camera_v4l2::fuzz::replies(input);
});
