//! The worker's glyph widths: printable ASCII measured at once per font, any other character on first use, each
//! through egui's fonts. Then read without the context's lock: a warm frame never waits for the UI thread, and never
//! parks there, which allocates the first time.

use std::cell::RefCell;
use std::collections::BTreeMap;

use egui::{Context, FontId};

/// Characters below this are kept in an array, the rest in a map.
const DIRECT: usize = 128;

/// Glyph widths of one font in points, filled on first use.
pub(crate) struct Glyphs {
    font: Option<FontId>,
    direct: [Option<f32>; DIRECT],
    other: BTreeMap<char, f32>,
}

impl Glyphs {
    pub(crate) fn new() -> Self {
        Self { font: None, direct: [None; DIRECT], other: BTreeMap::new() }
    }

    /// Keeps the widths when `font` is the one measured, else measures printable ASCII anew in one call through
    /// `ctx` and forgets the rest.
    pub(crate) fn use_font(&mut self, ctx: &Context, font: &FontId) {
        if self.font.as_ref() == Some(font) {
            return;
        }
        self.font = Some(font.clone());
        self.other.clear();
        let direct = &mut self.direct;
        ctx.fonts_mut(|f| {
            for (i, slot) in direct.iter_mut().enumerate() {
                let c = u8::try_from(i).ok().map(char::from).filter(|c| !c.is_ascii_control());
                *slot = c.map(|c| f.glyph_width(font, c));
            }
        });
    }

    /// The width of `c`, measured through `ctx` the first time.
    fn width(&mut self, ctx: &Context, c: char) -> f32 {
        let font = self.font.as_ref();
        let measure = |c| font.map_or(0.0, |font| ctx.fonts_mut(|f| f.glyph_width(font, c)));
        match usize::try_from(u32::from(c)).ok().and_then(|i| self.direct.get_mut(i)) {
            Some(slot) => *slot.get_or_insert_with(|| measure(c)),
            None => *self.other.entry(c).or_insert_with(|| measure(c)),
        }
    }

    /// The width of `text` in points.
    pub(crate) fn text(cell: &RefCell<&mut Self>, ctx: &Context, text: &str) -> f64 {
        let mut g = cell.borrow_mut();
        text.chars().map(|c| f64::from(g.width(ctx, c))).sum()
    }
}
