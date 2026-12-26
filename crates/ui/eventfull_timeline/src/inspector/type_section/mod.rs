//! The Type section: the type of a track's items as its definition describes it, and that definition as `ww_self`
//! keeps it, beside each field the values it takes in this track.
//!
//! Every name, text, number and unit comes from the file, so a new type of items needs no code here.

mod numbers;
mod record;
mod structure;

use std::sync::Arc;

use egui::Ui;
use eventfull_core::RunId;
use eventfull_store::describe::Described;
use eventfull_view::group_digits;
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::type_tree::{FoundIn, SavedType, TypeError, TypeTree};
use eventfull_view::inspect::words::unit_symbol;
use eventfull_view::known_types::{Differs, KnownTypes};
use ve_theme::segments::{Segment, Segments};
use ww_tape::{ForeignOwned, ItemsOwned, TrackDefOwned, TrackKindOwned};

use self::numbers::NumbersPage;
use self::record::RecordPage;
use self::structure::StructurePage;
use super::contents::{CountAsk, Ink};
use super::parts;
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx};

/// What stands where nothing is known.
const DASH: &str = "–";

/// The two ways to see a type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    /// Its fields with their units and texts.
    #[default]
    Structure,
    /// Its record in the definition.
    Record,
}

/// What a read of a type gives.
#[derive(Debug)]
enum Read {
    /// The type and its tree.
    Found(Box<(SavedType, TypeTree)>),
    /// The track names no type, and no definition of the run tells it by the track's path.
    Untold,
    /// The run keeps no definition of the type, nor does the program.
    NoDefinition,
    /// The run keeps no definition of the type, and the program knows its crate at other versions only.
    Differs(Box<Differs>),
}

/// What a read was asked for: the run, the items, and whether the run held the definition of their type then.
type Key = (RunId, ItemsOwned, bool);

/// The Type section of one window.
#[derive(Debug, Default)]
pub(super) struct TypeSection {
    tab: Tab,
    read: Reader<Key, Read>,
    /// The pages over the type read.
    pages: Option<Pages>,
    /// The page of a track whose items have no type to show, for a run and its number of clocks.
    numbers: Option<((RunId, usize), NumbersPage)>,
}

#[derive(Debug)]
struct Pages {
    /// The number of the value read they show ([Reader::taken]).
    of: u64,
    structure: StructurePage,
    record: RecordPage,
}

impl InspectorSection for TypeSection {
    fn section(&self) -> Section {
        Section::Type
    }

    fn fact(&self, cx: &SectionCx<'_>) -> Option<String> {
        cx.def().map(fact_of)
    }

    fn is_reading(&self) -> bool {
        self.read.is_reading()
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        let theme = cx.theme;
        let tabs = [
            (Tab::Structure, Segment::text("Structure", "Its fields with their units and texts")),
            (Tab::Record, Segment::text("ww_self", "The definition itself, entry by entry, as ww_self keeps it")),
        ];
        let picked = Segments::new("inspector-type-tabs")
            .choice(&self.tab, tabs)
            .look(theme.segment_look())
            .show(ui)
            .picked;
        self.tab = picked.unwrap_or(self.tab);
        let described = match cx.described {
            Reading::Waiting => {
                parts::quiet(ui, theme, "Reading the definitions of the run.");
                return None;
            }
            // the window's head says why
            Reading::Failed(_) => {
                parts::quiet(ui, theme, "Without the definitions of the run the type is not known.");
                return None;
            }
            Reading::Ready(d) => d,
        };
        let Some(def) = cx.def() else {
            parts::quiet(ui, theme, "The run shown does not define this track.");
            return None;
        };
        let of = type_of(&def.items);
        let Some(of) = of.filter(|_| self.tab == Tab::Record || !matches!(def.items, ItemsOwned::Numbers { .. })) else {
            self.untyped_ui(ui, cx, (def, described));
            return None;
        };
        let key: Key = (cx.run, def.items.clone(), described.bundles.contains_key(of.bundle));
        let (asked, held, known) = (def.items.clone(), Arc::clone(described), cx.known.clone());
        self.read.get(ui.ctx(), key, move || read(&asked, &held.bundles, &known));
        let nth = self.read.taken();
        match self.read.reading() {
            Reading::Waiting => parts::quiet(ui, theme, "Reading the definition of the type."),
            Reading::Failed(why) => {
                parts::heading(ui, theme, of.name, of.krate);
                parts::trouble(ui, theme, &format!("The definition could not be read: {why}"));
            }
            Reading::Ready(Read::Untold) => self.untyped_ui(ui, cx, (def, described)),
            Reading::Ready(Read::NoDefinition) => {
                parts::heading(ui, theme, of.name, of.krate);
                parts::quiet(ui, theme, &nowhere_text(cx.known.host()));
            }
            Reading::Ready(Read::Differs(differs)) => {
                parts::heading(ui, theme, of.name, of.krate);
                parts::quiet(ui, theme, &differs_text(differs));
            }
            Reading::Ready(Read::Found(found)) => {
                let (saved, tree) = &**found;
                if self.pages.as_ref().is_none_or(|p| p.of != nth) {
                    self.pages = Some(Pages {
                        of: nth,
                        structure: StructurePage::new(tree.clone(), (saved.found(), cx.known.host()), def),
                        record: RecordPage::new(saved),
                    });
                }
                if let Some(pages) = &mut self.pages {
                    match self.tab {
                        Tab::Structure => structure_ui(ui, cx, &mut pages.structure),
                        Tab::Record => {
                            parts::say(ui, theme, &source_text(saved.found(), cx.known.host()));
                            pages.record.ui(ui, theme, saved);
                        }
                    }
                }
            }
        }
        None
    }
}

impl TypeSection {
    /// Draws the page of `def`, whose items have no type to show, by what the track itself says.
    fn untyped_ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>, (def, described): (&TrackDefOwned, &Described)) {
        if self.tab == Tab::Record {
            parts::quiet(ui, cx.theme, "The items name no type, so the file keeps no definition of one.");
            return;
        }
        let key = (cx.run, described.clocks.len());
        if self.numbers.as_ref().is_none_or(|(k, _)| *k != key) {
            self.numbers = Some((key, NumbersPage::new(def, described.clocks.get(&def.clock.0.0))));
        }
        if let Some((_, page)) = &mut self.numbers {
            page.ui(ui, cx.theme);
        }
    }
}

/// Draws `page` with what the track's count has of each field.
fn structure_ui(ui: &mut Ui, cx: &SectionCx<'_>, page: &mut StructurePage) {
    let mut tally = cx.tally.borrow_mut();
    let ink = Ink { theme: cx.theme, colour: cx.colour };
    let counted = tally.count(ui.ctx(), cx);
    let asked = page.ui(ui, ink, counted);
    if asked == Some(CountAsk::Again) {
        tally.again(ui.ctx());
    }
}

/// Where a definition was found, in words: `Known to Scopewright, not in this file.`
fn source_text(found: FoundIn, host: &str) -> String {
    match found {
        FoundIn::Project(_) => "From this file.".to_owned(),
        FoundIn::Known(None) => format!("Known to {host}, not in this file."),
        FoundIn::Known(Some(_)) => format!("Known to {host}, not in this file: a later revision, which reads the items."),
    }
}

/// What stands in place of a definition that neither the file nor `host` has.
fn nowhere_text(host: &str) -> String {
    format!("This file holds no definition of this type, only its name, and {host} does not know it.")
}

/// What stands in place of a definition the program knows at other versions only.
fn differs_text(differs: &Differs) -> String {
    let Differs { krate, file, host, known } = differs;
    format!(
        "This file holds no definition of this type, only its name. It names {krate} {file}; {host} knows {krate} {known}, \
         whose definition may differ, so it is not shown."
    )
}

/// Reads the type of `items` from `bundles`, else from `known`, off the UI's thread.
fn read(items: &ItemsOwned, bundles: &std::collections::BTreeMap<Vec<u8>, Arc<[u8]>>, known: &KnownTypes) -> Result<Read, String> {
    let why = |e: TypeError| match std::error::Error::source(&e) {
        Some(source) => format!("{e}: {source}"),
        None => e.to_string(),
    };
    let saved = match SavedType::of_items(items, bundles, known) {
        Ok(None) => return Ok(Read::Untold),
        Ok(Some(saved)) => saved,
        Err(TypeError::NoBundle) => return Ok(Read::NoDefinition),
        Err(TypeError::Differs(differs)) => return Ok(Read::Differs(differs)),
        Err(e) => return Err(why(e)),
    };
    let tree = saved.structure(&|version| known.resolve(version)).map_err(why)?;
    Ok(Read::Found(Box::new((saved, tree))))
}

/// Where the type of a track's items is asked for.
struct TypeOf<'d> {
    /// The hash of the bundle that defines it.
    bundle: &'d Vec<u8>,
    /// What a page without its definition is headed: its name, else its API's crate.
    name: &'d str,
    /// The crate it is of.
    krate: &'d str,
}

/// The type of `items`: their own, the one their path in an API tells, or the unit of plain numbers.
fn type_of(items: &ItemsOwned) -> Option<TypeOf<'_>> {
    match items {
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } | ItemsOwned::Numbers { unit: Some(t), .. } => {
            Some(TypeOf {
                bundle: &t.bundle,
                name: last_name(&t.path),
                krate: &t.krate.crate_id,
            })
        }
        ItemsOwned::WireWeaver { api, bundle, item: None, .. } => Some(TypeOf { bundle, name: &api.crate_id, krate: "" }),
        _ => None,
    }
}

/// The name of a type without its modules: `Burst`.
fn last_name(path: &str) -> &str {
    // the modules of a generic type's arguments are not its own
    let own = path.find('<').unwrap_or(path.len());
    let from = path.get(..own).and_then(|p| p.rfind("::")).map_or(0, |at| at + 2);
    path.get(from..).unwrap_or(path)
}

/// The rail's fact: `Burst, wire w4.15`, `i16, 1 channel`, `i16 dB, 1 axis`.
fn fact_of(def: &TrackDefOwned) -> String {
    let count = |n: u64, one: &str, more: &str| format!("{} {}", group_digits(n), if n == 1 { one } else { more });
    match &def.items {
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => match &t.wire {
            Some(wire) => format!("{}, wire {wire}", last_name(&t.path)),
            None => last_name(&t.path).to_owned(),
        },
        ItemsOwned::Numbers { element, unit } => {
            let unit = unit.as_ref().map_or_else(String::new, |u| format!(" {}", unit_symbol(u)));
            match &def.kind {
                TrackKindOwned::Series(g) if g.axes.is_empty() => {
                    format!("{element}{unit}, {}", count(u64::from(g.channels.0), "channel", "channels"))
                }
                TrackKindOwned::Series(g) => format!("{element}{unit}, {}", count(g.axes.len() as u64, "axis", "axes")),
                _ => format!("{element}{unit}"),
            }
        }
        ItemsOwned::WireWeaver { api, .. } => format!("defined by {}", api.crate_id),
        ItemsOwned::RawBytes => "raw bytes".to_owned(),
        ItemsOwned::Foreign(f) => foreign_name(f).to_owned(),
        ItemsOwned::Unknown(_) => "unknown to this build".to_owned(),
    }
}

/// What another program's format is called: its name, else its media type; a dash where the track gives neither.
fn foreign_name(f: &ForeignOwned) -> &str {
    [&f.name, &f.media_type].into_iter().find(|t| !t.is_empty()).map_or(DASH, String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_without_a_name_is_a_dash_in_the_rail() {
        let of = |name: &str, media_type: &str| {
            let f = ForeignOwned {
                name: name.to_owned(),
                media_type: media_type.to_owned(),
                version: String::new(),
                schema: Vec::new(),
            };
            foreign_name(&f).to_owned()
        };
        assert_eq!(of("log line", "text/plain"), "log line");
        assert_eq!(of("", "text/plain"), "text/plain");
        assert_eq!(of("", ""), DASH);
    }

    #[test]
    fn a_name_is_the_last_of_its_path_and_keeps_its_arguments() {
        assert_eq!(last_name("burst::Burst"), "Burst");
        assert_eq!(last_name("Burst"), "Burst");
        assert_eq!(
            last_name("fixed::Fixed<units::Ampere, prefix::Milli, i32>"),
            "Fixed<units::Ampere, prefix::Milli, i32>"
        );
    }
}
