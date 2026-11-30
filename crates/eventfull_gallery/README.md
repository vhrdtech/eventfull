# eventfull_gallery

The frame of eventfull's window: its UI elements live, one page per element, at the display's real pixels. The
binary `eventfull-scenarios` (crate `eventfull_scenarios_app`) opens it, with the scenarios' page beside the elements.

```sh
just scenarios               # cargo run -p eventfull_scenarios_app --profile deploy
```

## The window

- The **page list** on the left, by group. The chosen page fills the middle, painted on the theme's `bg`.
- **Switches** on top; every page honours them:
  - theme: light or dark (`eventfull_timeline::theme::Theme`), egui's own widgets follow;
  - orientation: time running left to right or top to bottom;
  - zoom: 100 %, 125 %, 150 % or 200 % of the display's native scale (100 % by default), the resulting pixels per
    point beside it; keyboard zoom is off;
  - repaint continuously: a frame every vsync, so the frame times show the full frame rate.
- **Frame times**: last, median and worst of the last 240 frames: time between frames and eframe's CPU time of a frame
  (the app plus tessellation). Without continuous repaint, idle time between events counts as frame
  time.
- The switches, the chosen page and the window's size and place are kept between runs (eframe storage, app id
  `eventfull-scenarios`).

## Pages

| Group | Page | Shows |
|---|---|---|
| Foundations | Theme | the swatch board of both themes (the theme kittest's board, live); each text role at its size and each bundled family from 9 to 24 px; a pixel grid: 1 px lines at pixel centres and at pixel edges as egui segments, as paths, as 1 pt strokes and as 1 px rects, and a 1 px checkerboard, to judge crispness at the chosen scale |
| Foundations | View model | two `eventfull_view::ViewState`s on synthetic tracks (`eventfull_datagen`), linked through one `ViewContext`: drag to pan, wheel to zoom about the pointer, click for the cursor, Shift+drag for a selection; each view's window, cursor, selection and hover printed in exact ticks, and the shared context below; unlink or pin a view to see what it keeps |

## Adding a page

A page is a struct implementing `Page` in a new module under `src/pages/`, registered beside it:

```rust
inventory::submit! { PageEntry { name: "Ruler", group: "Elements", make: || Box::new(RulerPage::default()) } }

impl Page for RulerPage {
    fn ui(&mut self, ui: &mut egui::Ui, g: &Globals) { /* paint with g.theme, honour g.orientation */ }
}
```

Then add `mod ruler;` to `src/pages/mod.rs` and the page's name to `EXPECTED` in `tests/it/pages.rs`.

The page is made the first time it is shown and keeps its state while the gallery runs. The theme's fonts are bound
before `ui` is called.

## Tests

`cargo nextest run -p eventfull_gallery`: the registry holds the expected pages; every page runs in both themes and
both orientations. Every scale applies; a drag in one linked view moves the other.

## Build

eframe with the wgpu renderer (the one egui_kittest already builds), Wayland and X11 through winit. Both are loaded at
run time (dlopen): no C library is linked at build time.

Heavy GUI dependencies stay in this crate; `eventfull_view`
and `eventfull_timeline` do not depend on it.
