//! The bundled fonts and their egui families.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{FontData, FontFamily};

/// The family of JetBrains Mono NL Regular: numbers, labels, track names, times.
pub const FAMILY_MONO: &str = "eventfull-mono";
/// The family of JetBrains Mono NL Bold.
pub const FAMILY_MONO_BOLD: &str = "eventfull-mono-bold";
/// The family of IBM Plex Sans Regular: UI text.
pub const FAMILY_SANS: &str = "eventfull-sans";
/// The family of IBM Plex Sans SemiBold: captions and group names.
pub const FAMILY_SANS_SEMIBOLD: &str = "eventfull-sans-semibold";

/// egui's name of its own monospace font, and the name it is added under as the last fallback.
const EGUI_MONO: &str = "Hack";
const FALLBACK: &str = "eventfull-fallback";

const MONO: &[u8] = include_bytes!("../../fonts/JetBrainsMonoNL-Regular.ttf");
const MONO_BOLD: &[u8] = include_bytes!("../../fonts/JetBrainsMonoNL-Bold.ttf");
const SANS: &[u8] = include_bytes!("../../fonts/IBMPlexSans-Regular.ttf");
const SANS_SEMIBOLD: &[u8] = include_bytes!("../../fonts/IBMPlexSans-SemiBold.ttf");

fn family(name: &str, priority: FontPriority) -> InsertFontFamily {
    InsertFontFamily { family: FontFamily::Name(name.into()), priority }
}

/// Adds the four fonts to `ctx` under the `FAMILY_*` names; true once they are bound.
///
/// Each family falls back to the other typeface for a glyph its own lacks, then to egui's Hack where `ctx` has it: the
/// raised minus of "10⁻⁶" is in neither typeface, and egui's
/// proportional family gets it last too. egui binds new fonts at the start of the
/// next frame, and laying out text in a family not bound yet panics inside egui. So call it at the top of every frame
/// and draw no text in the theme's fonts while it answers false; it asks for that next frame itself. A font already
/// added is skipped, so the call is cheap.
pub fn install_fonts(ctx: &egui::Context) -> bool {
    let bound = ctx.fonts(|f| {
        let families = &f.definitions().families;
        [FAMILY_MONO, FAMILY_MONO_BOLD, FAMILY_SANS, FAMILY_SANS_SEMIBOLD]
            .iter()
            .all(|name| families.contains_key(&FontFamily::Name((*name).into())))
    });
    if bound {
        return true;
    }
    use FontPriority::{Highest, Lowest};
    let inserts = [
        (
            "JetBrainsMonoNL-Regular",
            MONO,
            vec![
                family(FAMILY_MONO, Highest),
                family(FAMILY_MONO_BOLD, Lowest),
                family(FAMILY_SANS, Lowest),
                family(FAMILY_SANS_SEMIBOLD, Lowest),
            ],
        ),
        ("JetBrainsMonoNL-Bold", MONO_BOLD, vec![family(FAMILY_MONO_BOLD, Highest)]),
        (
            "IBMPlexSans-Regular",
            SANS,
            vec![
                family(FAMILY_SANS, Highest),
                family(FAMILY_SANS_SEMIBOLD, Highest),
                family(FAMILY_MONO, Lowest),
            ],
        ),
        ("IBMPlexSans-SemiBold", SANS_SEMIBOLD, vec![family(FAMILY_SANS_SEMIBOLD, Highest)]),
    ];
    for (name, bytes, families) in inserts {
        ctx.add_font(FontInsert::new(name, FontData::from_static(bytes), families));
    }
    let hack = ctx.fonts(|f| f.definitions().font_data.get(EGUI_MONO).map(|data| FontData::clone(data)));
    if let Some(hack) = hack {
        let own = [FAMILY_MONO, FAMILY_MONO_BOLD, FAMILY_SANS, FAMILY_SANS_SEMIBOLD].map(|name| family(name, Lowest));
        let proportional = InsertFontFamily { family: FontFamily::Proportional, priority: Lowest };
        ctx.add_font(FontInsert::new(FALLBACK, hack, own.into_iter().chain([proportional]).collect()));
    }
    ctx.request_repaint();
    false
}
