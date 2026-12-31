//! The timeline's look as code: colour tokens in a light and a dark value, the sizes, and the two bundled fonts.
//!
//! One [Theme] holds what every element paints with: [Colors] (the tokens), [Sizes] (points, on a 4 px grid where
//! the design allows) and the font ids of [Theme::label_font] and its siblings. Numbers, labels, track names and
//! times are JetBrains Mono (the NL cut, without ligatures, so `->` in a payload stays two characters); group names,
//! captions and UI text are IBM Plex Sans. Both are under the SIL Open Font License 1.1, their licence files beside
//! the fonts in `fonts/`.
//!
//! [install_fonts] adds the fonts to an egui context under their own family names; egui's `Proportional` and
//! `Monospace` families stay as they are, so a host's other widgets look the same with or without it.
//! [compact] is the look of the popovers where the app leaves egui's own.
//! [install_tooltip_delay] makes the context's tooltips show after [TOOLTIP_DELAY].

pub mod board;
mod controls;
mod filter;
mod fonts;
mod look;

pub use filter::{DIMMED_TEXT_CONTRAST_MIN, FilterDim, VerdictThemes};
pub use fonts::{FAMILY_MONO, FAMILY_MONO_BOLD, FAMILY_SANS, FAMILY_SANS_SEMIBOLD, install_fonts};
pub(crate) use look::within;
pub use look::{compact, field};

use std::time::Duration;

use egui::{Color32, FontFamily, FontId};
use eventfull_view::colour::{LaneColour, PALETTE as PALETTE_COUNT};
use eventfull_view::heatmap::ColourMap;

/// How long the pointer rests on a head or a button before its tooltip shows: longer than on a lane
/// ([Motion::card_rest]), as a head is passed on the way to its buttons.
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(500);

/// Makes every tooltip of `ctx` show after [TOOLTIP_DELAY]; egui keeps the delay per context, not per widget. Cheap
/// once set, so a host may call it every frame.
pub fn install_tooltip_delay(ctx: &egui::Context) {
    let delay = TOOLTIP_DELAY.as_secs_f32();
    if ctx.global_style().interaction.tooltip_delay.to_bits() != delay.to_bits() {
        ctx.all_styles_mut(|s| s.interaction.tooltip_delay = delay);
    }
}

/// Light or dark: which value of each token a [Theme] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// White ground, black ink.
    Light,
    /// Near-black ground, light ink.
    Dark,
}

/// The colour tokens.
///
/// Further tokens may come (a colour map per theme for waterfalls), so the struct is not built by hand outside this
/// crate: start from [Colors::LIGHT] or [Colors::DARK] and change fields.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Colors {
    /// The canvas behind lanes.
    pub bg: Color32,
    /// The header column, ruler, overview strip and readout bar.
    pub surface: Color32,
    /// The lanes past the project's ends (TL-311): a step beyond `bg` and `stripe`, so nothing reads as a lane there.
    pub outside: Color32,
    /// Alternate lanes and idle fills.
    pub stripe: Color32,
    /// Tooltips, menus and popovers, drawn with a soft shadow.
    pub raised: Color32,
    /// The time grid and lane separators.
    pub grid: Color32,
    /// The dashed zero line of a series lane (TL-308): a step stronger than the grid, under the samples.
    pub zero_line: Color32,
    /// Panel and column dividers.
    pub line: Color32,
    /// Main text and the selected item's outline.
    pub ink: Color32,
    /// Values and secondary text.
    pub ink2: Color32,
    /// Tick labels, hints and kind glyphs.
    pub ink3: Color32,
    /// Idle strokes and faint hatches.
    pub ink4: Color32,
    /// The cursor, selection edges, focus ring, Live and search hits.
    pub accent: Color32,
    /// The neutral ground of what is picked: the time selection, a selected lane's head, a tool that is on. The accent
    /// is its thin edge alone. Translucent.
    pub wash: Color32,
    /// The hover line (TL-188): the line at the pointer's time across the lanes, fainter than the cursor's accent.
    pub hover_line: Color32,
    /// Text on accent fills.
    pub on_accent: Color32,
    /// Error items and damaged chunks.
    pub error: Color32,
    /// The fill under errors.
    pub error_bg: Color32,
    /// Warnings and producer drops.
    pub warn: Color32,
    /// The fill under warnings.
    pub warn_bg: Color32,
    /// Unsaved runs, always with a dashed outline so they read apart from warnings.
    pub unsaved: Color32,
    /// What the debug overlay shows held in memory (TL-76): apart from the accent, which reads as damage.
    pub held: Color32,
    /// A span relation's line and lit head (TL-240): a track derived from a span of its source, apart from the
    /// accent of a relation over the whole source.
    pub span_link: Color32,
    /// A phosphor beam's light (TL-329), drawn with its brightness as alpha.
    pub beam: Color32,
    /// The beam's light where it is brightest.
    pub beam_hot: Color32,
    /// Item stroke and label per category.
    pub cat: [Color32; CATEGORIES],
    /// Item fill per category.
    pub cat_bg: [Color32; CATEGORIES],
    /// The lane palette (TL-161), in the order of [eventfull_view::colour::HUE_NAMES]: the hues every lane may take,
    /// then the warm and red hues of fault lanes. Every entry keeps [LANE_CONTRAST_MIN] against `bg` and `stripe`, and
    /// any two stay apart also without full colour vision.
    pub palette: [Color32; PALETTE],
    /// Opacity of items outside a highlight or a search.
    pub dim: f32,
    /// Opacity of a lane's own colour: below 1 in the colours of what a lane's filter dims (TL-387).
    pub lane_alpha: f32,
    /// The colour map of heat-map lanes (TL-225): its low end near [Colors::bg], so a quiet stretch reads as
    /// background; a host may set another.
    pub heat_map: ColourMap,
}

/// How many item categories the palette has.
pub const CATEGORIES: usize = 6;

/// How many entries the lane palette has.
pub const PALETTE: usize = PALETTE_COUNT as usize;

/// The least contrast of a lane palette entry against the lanes' backgrounds: 3 to 1, what WCAG 2.1 asks of
/// graphics that carry meaning.
pub const LANE_CONTRAST_MIN: f32 = 3.0;

/// The contrast ratio of `a` and `b` as WCAG 2.1 defines it, from 1 (the same luminance) to 21 (black on white);
/// alpha is not counted.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    };
    let (la, lb) = (lum(a), lum(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `0xRRGGBB` as an opaque colour.
const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// `0xRRGGBBAA` as a colour with straight alpha.
const fn rgba(c: u32) -> Color32 {
    Color32::from_rgba_unmultiplied_const((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8)
}

impl Colors {
    /// The light values.
    pub const LIGHT: Self = Self {
        bg: rgb(0xffffff),
        surface: rgb(0xf6f6f6),
        outside: rgb(0xe6e6e8),
        stripe: rgb(0xfafafa),
        raised: rgb(0xffffff),
        grid: rgb(0xededee),
        zero_line: rgb(0xc8c8cc),
        line: rgb(0xdcdcde),
        ink: rgb(0x1a1a1a),
        ink2: rgb(0x4a4a4c),
        ink3: rgb(0x6e6e72),
        ink4: rgb(0xb4b4b8),
        accent: rgb(0xc8141c),
        wash: rgba(0x00000012),
        hover_line: rgba(0xc8141c66),
        on_accent: rgb(0xffffff),
        error: rgb(0xc8141c),
        error_bg: rgb(0xfbe3e4),
        warn: rgb(0x96570a),
        warn_bg: rgb(0xfbecd2),
        unsaved: rgb(0x96570a),
        beam: rgb(0x1f9d4b),
        beam_hot: rgb(0x04401b),
        held: rgb(0x2f5f9e),
        span_link: rgb(0x7a3fc4),
        cat: [
            rgb(0x2f5f9e),
            rgb(0x7a3fa0),
            rgb(0x2e7d43),
            rgb(0x1f7070),
            rgb(0x8a5a1a),
            rgb(0x5a5a5e),
        ],
        cat_bg: [
            rgb(0xdbe7f6),
            rgb(0xece0f5),
            rgb(0xdcefe0),
            rgb(0xd7efef),
            rgb(0xf3e6d3),
            rgb(0xe8e8ea),
        ],
        // blue, orange, green, purple, olive, sky, vermilion, teal, magenta, violet, brown, slate; faults: red, rose, maroon
        palette: [
            rgb(0x142e9d),
            rgb(0xbf8115),
            rgb(0x419961),
            rgb(0x6d45a1),
            rgb(0x6f7122),
            rgb(0x0b98de),
            rgb(0xd82e03),
            rgb(0x076b6f),
            rgb(0xe832bd),
            rgb(0x763df3),
            rgb(0x6b4b3c),
            rgb(0x757e8c),
            rgb(0xa01d0b),
            rgb(0xbb2664),
            rgb(0x6e1728),
        ],
        dim: 0.28,
        lane_alpha: 1.0,
        heat_map: ColourMap::RedPurple,
    };

    /// The dark values.
    pub const DARK: Self = Self {
        bg: rgb(0x0f0f10),
        surface: rgb(0x161617),
        outside: rgb(0x050506),
        stripe: rgb(0x131314),
        raised: rgb(0x1e1e20),
        grid: rgb(0x1f1f21),
        zero_line: rgb(0x3e3e42),
        line: rgb(0x2c2c2f),
        ink: rgb(0xececec),
        ink2: rgb(0xc4c4c6),
        ink3: rgb(0x8e8e92),
        ink4: rgb(0x505054),
        accent: rgb(0xf24c44),
        wash: rgba(0xffffff14),
        hover_line: rgba(0xf24c4466),
        on_accent: rgb(0x0f0f10),
        error: rgb(0xf24c44),
        error_bg: rgb(0x3a1614),
        warn: rgb(0xe8b46a),
        warn_bg: rgb(0x33260f),
        unsaved: rgb(0xe8b46a),
        beam: rgb(0x3dff7a),
        beam_hot: rgb(0xe9ffee),
        held: rgb(0x9cc0ee),
        span_link: rgb(0xb38cf2),
        cat: [
            rgb(0x9cc0ee),
            rgb(0xcdaeea),
            rgb(0x8fd6a1),
            rgb(0x7fd0d0),
            rgb(0xe0bc8a),
            rgb(0xb0b0b4),
        ],
        cat_bg: [
            rgb(0x1c2a3d),
            rgb(0x2d2238),
            rgb(0x1b2e21),
            rgb(0x142c2c),
            rgb(0x33281a),
            rgb(0x262628),
        ],
        // blue, orange, green, purple, olive, sky, vermilion, teal, magenta, violet, brown, slate; faults: red, rose, maroon
        palette: [
            rgb(0x63b1fd),
            rgb(0xfdb12c),
            rgb(0x75b46c),
            rgb(0xb94dfb),
            rgb(0xd5ec6e),
            rgb(0x3499ba),
            rgb(0xfe701b),
            rgb(0x78f1f8),
            rgb(0xd266a1),
            rgb(0x9983e9),
            rgb(0xa3876e),
            rgb(0xb0bbc9),
            rgb(0xff2041),
            rgb(0xff8b9a),
            rgb(0xfec4b5),
        ],
        dim: 0.30,
        lane_alpha: 1.0,
        heat_map: ColourMap::Magma,
    };

    /// Entry `index` of the lane palette, counted modulo [PALETTE].
    ///
    /// # Panics
    ///
    /// Never: an index modulo [PALETTE] is below [PALETTE].
    pub fn hue(&self, index: usize) -> Color32 {
        *self.palette.get(index % PALETTE).expect("an index modulo PALETTE")
    }

    /// The colour `c` names: its palette entry, or its own sRGB; a colour of a newer version, unknown here, is `ink2`.
    pub fn lane(&self, c: LaneColour) -> Color32 {
        match c {
            LaneColour::Custom { rgb } => {
                let [_, r, g, b] = rgb.to_be_bytes();
                self.own(Color32::from_rgb(r, g, b))
            }
            LaneColour::Palette { index } => self.hue(usize::from(index)),
            LaneColour::Unknown(_) => self.ink2,
        }
    }

    /// Every colour token by name, the categories as `cat[0]` to `cat_bg[5]`, in the order of the design's table.
    pub fn named(&self) -> Vec<(String, Color32)> {
        let mut out: Vec<(String, Color32)> = [
            ("bg", self.bg),
            ("surface", self.surface),
            ("outside", self.outside),
            ("stripe", self.stripe),
            ("raised", self.raised),
            ("grid", self.grid),
            ("zero_line", self.zero_line),
            ("line", self.line),
            ("ink", self.ink),
            ("ink2", self.ink2),
            ("ink3", self.ink3),
            ("ink4", self.ink4),
            ("accent", self.accent),
            ("wash", self.wash),
            ("hover_line", self.hover_line),
            ("on_accent", self.on_accent),
            ("error", self.error),
            ("error_bg", self.error_bg),
            ("warn", self.warn),
            ("warn_bg", self.warn_bg),
            ("unsaved", self.unsaved),
            ("beam", self.beam),
            ("beam_hot", self.beam_hot),
        ]
        .into_iter()
        .map(|(n, c)| (n.to_owned(), c))
        .collect();
        out.extend(self.cat.iter().enumerate().map(|(i, c)| (format!("cat[{i}]"), *c)));
        out.extend(self.cat_bg.iter().enumerate().map(|(i, c)| (format!("cat_bg[{i}]"), *c)));
        out
    }
}

/// The thickness of the time ruler across its axis, per style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerThickness {
    /// Style A, the instrument scale: wall-time labels, one comb, the spine, offsets and landmarks.
    pub instrument_px: f32,
    /// Style B, the vernier: a wall-time comb and an offset comb facing across a hairline.
    pub vernier_px: f32,
    /// Style C, compact: wall-time labels over one comb of offsets.
    pub compact_px: f32,
}

/// The sizes, in points.
///
/// Like [Colors], start from [Sizes::DEFAULT] and change fields; more may come.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Sizes {
    /// The overview strip over the whole run.
    pub overview_px: f32,
    /// A marker lane grows from the first value to the second with its content.
    pub marker_lane_px: (f32, f32),
    /// The ruler with time running across: its height.
    pub ruler_across: RulerThickness,
    /// The ruler with time running down: its width.
    pub ruler_down: RulerThickness,
    /// A second clock's comb, under the ruler or on its lane group.
    pub clock_comb_px: f32,
    /// The readout bar.
    pub readout_px: f32,
    /// The header column on a wide view.
    pub header_px: f32,
    /// The header column on a narrow view, from the first value to the second.
    pub header_narrow_px: (f32, f32),
    /// The header column as a strip of names (TL-314).
    pub head_names_px: f32,
    /// The header column as a strip of icons, as wide as the shell's left rail.
    pub head_icons_px: f32,
    /// The head band as either strip with time running down.
    pub head_row_px: f32,
    /// The marker column with time running down: numbers only, and with names.
    pub marker_column_px: (f32, f32),
    /// The head band's group tier with time running down.
    pub head_group_tier_px: f32,
    /// The head band's track tier with time running down: plain, and over a lane with a scale.
    pub head_track_tier_px: (f32, f32),
    /// A folded group's column with time running down, its name written down it.
    pub group_column_px: f32,
    /// A clock lane group's comb column with time running down.
    pub clock_comb_down_px: f32,
    /// A micro lane, from the first value to the second (TRK-5).
    pub lane_micro_px: (f32, f32),
    /// A small lane.
    pub lane_small_px: f32,
    /// A medium lane.
    pub lane_medium_px: f32,
    /// A large lane starts here and grows.
    pub lane_large_px: f32,
    /// One lane of nested items under a parent.
    pub lane_nested_px: f32,
    /// One row of the commentary lane (MRK-5).
    pub comment_row_px: f32,
    /// A hairline: grid, separators, outlines.
    pub hairline_px: f32,
    /// An emphasised line.
    pub emphasis_px: f32,
    /// The selection outline and the focus ring.
    pub selection_px: f32,
    /// The hover line's width (TL-188).
    pub hover_line_px: f32,
    /// The bar along the near edge of a selected lane's head (TL-18).
    pub selected_bar_px: f32,
    /// An item's corner radius.
    pub corner_px: f32,
    /// A group's corner radius, smaller than an item's.
    pub corner_small_px: f32,
    /// Labels on items and lanes, mono.
    pub text_label_px: f32,
    /// Tick labels, mono.
    pub text_tick_px: f32,
    /// UI text, sans.
    pub text_ui_px: f32,
    /// Captions and group names, sans semibold.
    pub text_caption_px: f32,
    /// Half the size of an instant's diamond; never drawn smaller (TL-44).
    pub instant_half_px: f32,
    /// Half the size of an error instant's diamond.
    pub instant_error_half_px: f32,
    /// The debug overlay's piece band under a lane (TL-76).
    pub overlay_piece_px: f32,
    /// The debug overlay's chunk band.
    pub overlay_chunk_px: f32,
    /// The debug overlay's pyramid band, shared by its levels, the level that answered taking two shares.
    pub overlay_pyramid_px: f32,
    /// The debug overlay's memory total.
    pub overlay_memory_px: f32,
    /// Between the debug overlay's bands.
    pub overlay_gap_px: f32,
    /// A project's band inside its lane's source badge (TRK-22, TL-204).
    pub project_band_badge_px: f32,
    /// The torch: how much of a wide group the pointer lights and its card tells, along (TL-55). For a setting,
    /// [TORCH_RANGE_PX](eventfull_view::events::TORCH_RANGE_PX) are its limits.
    pub torch_px: f32,
}

impl Sizes {
    /// The sizes of the design.
    pub const DEFAULT: Self = Self {
        overview_px: 28.0,
        marker_lane_px: (20.0, 24.0),
        ruler_across: RulerThickness { instrument_px: 52.0, vernier_px: 48.0, compact_px: 36.0 },
        ruler_down: RulerThickness { instrument_px: 160.0, vernier_px: 150.0, compact_px: 76.0 },
        clock_comb_px: 26.0,
        readout_px: 28.0,
        header_px: 232.0,
        header_narrow_px: (128.0, 170.0),
        head_names_px: 96.0,
        head_icons_px: 44.0,
        head_row_px: 22.0,
        marker_column_px: (24.0, 76.0),
        head_group_tier_px: 22.0,
        head_track_tier_px: (54.0, 74.0),
        group_column_px: 30.0,
        clock_comb_down_px: 84.0,
        lane_micro_px: (6.0, 8.0),
        lane_small_px: 20.0,
        lane_medium_px: 32.0,
        lane_large_px: 72.0,
        lane_nested_px: 18.0,
        comment_row_px: 18.0,
        hairline_px: 1.0,
        emphasis_px: 1.5,
        selection_px: 2.0,
        hover_line_px: 1.0,
        selected_bar_px: 3.0,
        corner_px: 2.0,
        corner_small_px: 1.0,
        text_label_px: 11.0,
        text_tick_px: 10.0,
        text_ui_px: 12.0,
        text_caption_px: 13.0,
        instant_half_px: 4.0,
        instant_error_half_px: 5.0,
        overlay_piece_px: 14.0,
        overlay_chunk_px: 24.0,
        overlay_pyramid_px: 150.0,
        overlay_memory_px: 36.0,
        overlay_gap_px: 2.0,
        project_band_badge_px: 2.0,
        torch_px: 24.0,
    };
}

impl Default for Sizes {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What every timeline element paints with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// Which value of each token [Theme::colors] holds.
    pub mode: Mode,
    /// The colour tokens.
    pub colors: Colors,
    /// The sizes.
    pub sizes: Sizes,
    /// How long things take to move.
    pub motion: Motion,
    /// How far a lane's filter dims what does not match (TL-387).
    pub filter: FilterDim,
}

/// How things move, in seconds of wall time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// The pointer rests this long on a lane before the card under it shows (TL-182). Over content that moves, and after a
    /// press, a wheel or a key that moves the view put the card away, [Self::still] is the least.
    ///
    /// 0 by default: the card shows in the frame the pointer reaches something, unlike a button's tooltip
    /// ([TOOLTIP_DELAY]).
    pub card_rest: Duration,
    /// The card over one thing changes at most this often, as its data grows (TL-182) or the pointer moves along a wide
    /// group (TL-55). Another thing under the pointer changes it at once.
    ///
    /// 0.2 s by default: five times a second, about a glance per number; faster, the digits blur.
    pub card_update: Duration,
    /// The card under the pointer stays up this long over nothing before it goes (TL-182); 0 takes it down at once.
    ///
    /// 0.15 s by default: longer than a swipe takes to cross the gap between two lanes or a sparse lane's empty
    /// stretch, so the card goes from one to the next without blinking, and short enough that it is gone before a
    /// pointer at rest over nothing would read it as stale.
    pub hover_grace: Duration,
    /// Every jump of the window glides this long (TL-60,
    /// [ViewState::glide_length](eventfull_view::ViewState::glide_length)); 0 jumps at once, for a person who asks for
    /// less motion.
    ///
    /// 0.3 s by default: long enough to follow where the window went, short enough not to wait for it.
    pub glide: Duration,
    /// A lane that appears slides in, and one that goes slides out, over this long (TL-269); 0 shows and drops lanes at
    /// once.
    ///
    /// 0.25 s by default: long enough to see which lanes came and went, short enough not to hold up the view.
    pub lanes: Duration,
    /// A lane that changes place while a head is dragged, and the one dropped, eases there over this long (TL-18); 0
    /// moves it at once.
    ///
    /// 0.15 s by default: the lanes keep up with the pointer and still show which way they went.
    pub reorder: Duration,
    /// A value range that follows its data moves to a new one over this long (TL-340); 0 takes it at once. A peak is
    /// inside from its first frame whatever this says.
    ///
    /// 0.25 s by default: long enough to see that the scale changed, not the signal.
    pub range: Duration,
    /// The same marks stay under the pointer, and the lanes' content stands, this long before the rest of the lane dims
    /// (TL-206).
    ///
    /// 0 by default: the lane dims in the frame the pointer reaches an item.
    pub dim_settle: Duration,
    /// Content that a person or the host moved (a pan, a zoom, a scroll) counts as moving for this long after it, and dims
    /// nothing (TL-206). A button let go of or a file dropped counts the same. Over moving content, and once put away, a
    /// card waits as long for the pointer to rest (TL-182).
    ///
    /// 0.2 s by default: longer than the pause between two steps of a wheel, so lanes and card do not blink at each.
    pub still: Duration,
    /// A dimmed lane stays dimmed this long once the pointer left its marks (TL-206), unless another lane dims.
    ///
    /// 0.1 s by default: longer than a pointer takes to cross the few points between two marks, too short to see as a
    /// delay.
    pub dim_hold: Duration,
    /// Content that follow moved to a live edge counts as moving for this long after it (TL-206).
    ///
    /// 2 s by default: an edge that steps about once a second does not dim the lane between its steps.
    pub dim_live: Duration,
    /// The dimming comes and goes over this long (TL-206), see [Self::eased].
    ///
    /// 0 by default, at once: easing looks as if the lane were slow to answer.
    pub dim_ease: Duration,
}

impl Motion {
    /// The design's motion.
    pub const DEFAULT: Self = Self {
        card_rest: Duration::ZERO,
        card_update: Duration::from_millis(200),
        hover_grace: Duration::from_millis(150),
        glide: Duration::from_millis(300),
        lanes: Duration::from_millis(250),
        reorder: Duration::from_millis(150),
        range: Duration::from_millis(250),
        dim_settle: Duration::ZERO,
        still: Duration::from_millis(200),
        dim_hold: Duration::from_millis(100),
        dim_live: Duration::from_secs(2),
        dim_ease: Duration::ZERO,
    };

    /// This motion with the light around the pointed items coming and going over `ease` (TL-206); 0 at once.
    #[must_use]
    pub const fn eased(self, ease: Duration) -> Self {
        Self { dim_ease: ease, ..self }
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Theme {
    /// The light theme.
    pub const LIGHT: Self = Self {
        mode: Mode::Light,
        colors: Colors::LIGHT,
        sizes: Sizes::DEFAULT,
        motion: Motion::DEFAULT,
        filter: FilterDim::DEFAULT,
    };

    /// The dark theme.
    pub const DARK: Self = Self {
        mode: Mode::Dark,
        colors: Colors::DARK,
        sizes: Sizes::DEFAULT,
        motion: Motion::DEFAULT,
        filter: FilterDim::DEFAULT,
    };

    /// The theme of `mode`.
    pub fn of(mode: Mode) -> Self {
        match mode {
            Mode::Light => Self::LIGHT,
            Mode::Dark => Self::DARK,
        }
    }

    /// The theme matching egui's, so the timeline follows the host's light or dark switch.
    pub fn for_egui(theme: egui::Theme) -> Self {
        match theme {
            egui::Theme::Light => Self::LIGHT,
            egui::Theme::Dark => Self::DARK,
        }
    }

    /// Labels on items and lanes: 11 px mono.
    pub fn label_font(&self) -> FontId {
        FontId::new(self.sizes.text_label_px, FontFamily::Name(FAMILY_MONO.into()))
    }

    /// Bold labels: 11 px mono bold.
    pub fn label_bold_font(&self) -> FontId {
        FontId::new(self.sizes.text_label_px, FontFamily::Name(FAMILY_MONO_BOLD.into()))
    }

    /// The theme a ruler of size `factor` draws with ([RulerSize](eventfull_view::ruler::RulerSize), S30): its text
    /// (tick, label and UI sizes), ruler and comb thickness grow by it, thicknesses rounded to whole points; colours
    /// and lines stay.
    pub fn ruler_sized(&self, factor: f64) -> Self {
        let k = factor as f32;
        let thick = |t: RulerThickness| RulerThickness {
            instrument_px: (t.instrument_px * k).round(),
            vernier_px: (t.vernier_px * k).round(),
            compact_px: (t.compact_px * k).round(),
        };
        let mut out = *self;
        out.sizes.text_tick_px = self.sizes.text_tick_px * k;
        out.sizes.text_label_px = self.sizes.text_label_px * k;
        out.sizes.text_ui_px = self.sizes.text_ui_px * k;
        out.sizes.ruler_across = thick(self.sizes.ruler_across);
        out.sizes.ruler_down = thick(self.sizes.ruler_down);
        out.sizes.clock_comb_px = (self.sizes.clock_comb_px * k).round();
        out
    }

    /// The theme with its four text sizes times `factor`: an app's text size setting over the design's sizes. Lines,
    /// lanes and colours stay.
    pub fn text_scaled(&self, factor: f32) -> Self {
        let mut out = *self;
        let s = &mut out.sizes;
        s.text_label_px = self.sizes.text_label_px * factor;
        s.text_tick_px = self.sizes.text_tick_px * factor;
        s.text_ui_px = self.sizes.text_ui_px * factor;
        s.text_caption_px = self.sizes.text_caption_px * factor;
        out
    }

    /// Tick labels: 10 px mono.
    pub fn tick_font(&self) -> FontId {
        FontId::new(self.sizes.text_tick_px, FontFamily::Name(FAMILY_MONO.into()))
    }

    /// Bold tick labels, at the coarser ruler level: 10 px mono bold.
    pub fn tick_bold_font(&self) -> FontId {
        FontId::new(self.sizes.text_tick_px, FontFamily::Name(FAMILY_MONO_BOLD.into()))
    }

    /// UI text: 12 px sans.
    pub fn ui_font(&self) -> FontId {
        FontId::new(self.sizes.text_ui_px, FontFamily::Name(FAMILY_SANS.into()))
    }

    /// A card's group headings (TL-144): 12 px sans semibold.
    pub fn heading_font(&self) -> FontId {
        FontId::new(self.sizes.text_ui_px, FontFamily::Name(FAMILY_SANS_SEMIBOLD.into()))
    }

    /// Captions and group names: 13 px sans semibold.
    pub fn caption_font(&self) -> FontId {
        FontId::new(self.sizes.text_caption_px, FontFamily::Name(FAMILY_SANS_SEMIBOLD.into()))
    }
}
