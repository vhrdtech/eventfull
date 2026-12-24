# eventfull_headless

`cpu_harness`: an egui_kittest harness that renders on a CPU rasteriser (Mesa's llvmpipe, else lavapipe), never on a GPU, so a rendered picture is the same on every machine.

The timeline's snapshot tests and `eventfull_book_shots` build their harnesses with it. llvmpipe is listed only with `LIBGL_ALWAYS_SOFTWARE=1`, which `.config/nextest.toml` sets for the crates that render.
