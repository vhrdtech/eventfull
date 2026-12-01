# eventfull_image

Still pictures for eventfull, pure Rust, no native code; builds for `wasm32-unknown-unknown`.

- `decode_picture`: a PNG's or a JPEG's bytes as an `eventfull_picture::Picture` (gray, RGB or RGBA).
- `Stills`: a still or a folder's PNG and JPEG files as an `eventfull_picture::VideoRead`, each shown for a set time; scaled shapes convert to every pixel format.
- `encode_jpeg(picture, quality)`: a gray, RGB or RGBA picture as JPEG bytes in memory.

Depends on `eventfull_picture` and `eventfull_time`, and on `image` with its `png` and `jpeg` features only.
