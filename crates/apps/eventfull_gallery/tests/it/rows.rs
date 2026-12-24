//! The page of overlapping items in rows (TL-199): its switches set the lanes' rows, in both orientations.

use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};
use eventfull_view::ROWS_SHOWN_DEFAULT;

use crate::gallery;
use crate::panel::H;

const PAGE: &str = "Overlapping items in rows";

/// The rows each panel shows, from its status line ("... · 212 marks · 8 rows shown").
fn rows_shown(h: &H) -> Vec<u16> {
    h.query_all_by_label_contains(" rows shown")
        .filter_map(|n| n.accesskit_node().value())
        .map(|s| {
            let n = s.rsplit(" · ").next().and_then(|t| t.strip_suffix(" rows shown")).unwrap_or_default();
            n.parse().unwrap_or_else(|_| panic!("rows in {s:?}"))
        })
        .collect()
}

#[test]
fn the_switches_set_the_rows() {
    for o in Orientation::ALL {
        let mut h = gallery(Settings { page: PAGE.to_owned(), orientation: o, ..Settings::default() });
        h.run_steps(3);
        assert_eq!(rows_shown(&h), [ROWS_SHOWN_DEFAULT; 2], "{o:?}: both panels fold past the default");
        h.get_by_label("a row per piece").click();
        h.get_by_label("show all rows").click();
        h.run_steps(3);
        let pieces = u16::try_from(eventfull_samples::pieces::PIECES).expect("a few pieces");
        // the second panel, past the window now, is not laid out
        assert_eq!(rows_shown(&h).first(), Some(&pieces), "{o:?}: a row per piece, all shown");
    }
}
