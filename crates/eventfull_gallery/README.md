# eventfull_gallery

The frame of eventfull's window: its UI elements live, one page per element, at the display's real pixels. The
binary `eventfull-scenarios` (crate `eventfull_scenarios_app`) opens it, with the scenarios' page beside the elements.

```sh
just scenarios               # cargo run -p eventfull_scenarios_app --profile deploy
cargo run --release -p eventfull_gallery --example xy_view   # the window on the XY view's page
```

## The window

- The **page list** on the left: groups, then elements, an element with several pages folding them under its name,
  simplest first. The chosen page fills the middle, painted on the theme's `bg`, under its **story**: the problem as
  a concrete situation, what the page sets up, what to try, and how the element solves it.
- **Switches** on top; every page honours them:
  - theme: light or dark (`eventfull_timeline::theme::Theme`), egui's own widgets follow;
  - orientation: time running left to right or top to bottom;
  - zoom: 100 %, 125 %, 150 % or 200 % of the display's native scale (100 % by default), the resulting pixels per
    point beside it; keyboard zoom is off;
  - text: 1x, 1.15x (the default), 1.3x or 1.5x the design's text sizes, egui's text styles and the theme's
    (`Theme::text_scaled`) alike, apart from the zoom;
  - repaint continuously: a frame every vsync, so the frame times show the full frame rate.
- **Frame times**: last, median and worst of the last 240 frames: time between frames and eframe's CPU time of a frame
  (the app plus tessellation). Without continuous repaint, idle time between events counts as frame
  time.
- The switches, the chosen page and the window's size and place are kept between runs (eframe storage, app id
  `eventfull-scenarios`).

## Pages

![The gallery on the page "Idle stretch folded": the list, the story, the knobs and the ruler](tests/snapshots/page_idle_stretch_folded.png)

Each page shows one variant of one element. The list (`tests/it/pages.rs` `EXPECTED` holds it in order):

- Foundations: Theme (colour tokens, fonts and text sizes, pixel grid), View model.
- Elements: Ruler (a page per rung of the ladder, rung 11 a page per extreme), Event lane (five zooms of a CAN run and
  the group glyph board), Series lane (samples, envelope, lanes per channel, change of scale, NaN, a grown range, an
  autoranging meter), Packet rows (five zooms), Debug overlay (three event lane zooms, series samples and summaries).
- Assembly: Window, Store, Transport, Video, XY view (a path beside the timeline), Media. Live: the live stream. Scenarios (from `eventfull_scenarios_ui`).

## Adding a page

A page is a struct implementing `Page`, registered beside it with its place in the list and its story:

```rust
inventory::submit! {
    PageEntry {
        name: "Wall time alone",
        group: "Elements",
        element: "Ruler",
        order: 100,
        story: Story { problem: "...", setup: "...", try_it: "...", solution: "..." },
        make: || Box::new(RulerPage::new(1, None)),
    }
}

impl Page for RulerPage {
    fn ui(&mut self, ui: &mut egui::Ui, g: &Globals) { /* paint with g.theme, honour g.orientation */ }
}
```

`order` sorts the list: a group and an element come where their first page does. A new module goes in
`src/pages/mod.rs`, the page's line in `EXPECTED` in `tests/it/pages.rs`, and its snapshot is written by
`UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_gallery -E 'test(snapshot)'` (`just snapshots`).

The page is made the first time it is shown and keeps its state while the gallery runs. The theme's fonts are bound
before `ui` is called. A story tells only what the element does today.

## Tests

`cargo nextest run -p eventfull_gallery`: the registry holds the expected pages in order, each with its story; every
page runs in both themes and both orientations, at every zoom and text size, and matches its snapshot
(`tests/snapshots/page_*.png`, below the switches). Every scale applies; a drag in one linked view moves the other.

## Build

eframe with the wgpu renderer (the one egui_kittest already builds), Wayland and X11 through winit. Both are loaded at
run time (dlopen): no C library is linked at build time.

Heavy GUI dependencies stay in this crate; `eventfull_view`
and `eventfull_timeline` do not depend on it.
