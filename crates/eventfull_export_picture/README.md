# eventfull_export_picture

What a view shows as a picture for a report: PNG at a chosen size, SVG with lines and text as shapes.

- `Offscreen` lays the view out again without a window and renders it.
- `Drawing` turns its shapes into SVG elements; what the GPU draws is embedded as pixels.
- A line below the view says where it is from.
