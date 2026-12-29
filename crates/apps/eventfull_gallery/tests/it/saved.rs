//! What was saved on egui 0.36 opens: the gallery's settings, and where egui kept the place of a window that was moved. The two
//! files of `tests/saved/egui_0_36/` are the values of eframe's storage, written by the gallery on egui 0.36.

use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Gallery, Orientation, Scale, Settings, TextSize, ThemeChoice};

use crate::scale::Memory;

/// The gallery's settings, under eframe's app key.
const SETTINGS: &str = include_str!("../saved/egui_0_36/app.ron");
/// egui's memory, under eframe's own key.
const EGUI_MEMORY: &str = include_str!("../saved/egui_0_36/egui.ron");
/// eframe's key of egui's memory.
const EGUI_KEY: &str = "egui";
/// Where the info window's Close button lay when the files were written, the window dragged from (848, 454).
const CLOSE_AT: Pos2 = pos2(678.0, 394.0);

/// The settings as they were when the files were written.
fn settings() -> Settings {
    Settings {
        page: "Lane info".to_owned(),
        theme: ThemeChoice::Dark,
        orientation: Orientation::Vertical,
        wheel: "eventfull".to_owned(),
        scale: Scale::Z125,
        text: TextSize::T130,
        continuous: true,
        self_perf: true,
        self_perf_bound_mib: Some(48),
        trace: true,
        trace_bound_mib: Some(96),
    }
}

/// The page of a lane's info window, that window drawn.
fn lane_info(settings: Settings, memory: Option<egui::Memory>) -> Harness<'static, Gallery> {
    let mut h = crate::gallery(settings);
    if let Some(memory) = memory {
        h.ctx.memory_mut(|m| *m = memory);
    }
    h.run_steps(8);
    h
}

/// Where the info window's Close button lies, at the end of its header.
fn close(h: &Harness<'_, Gallery>) -> Pos2 {
    h.get_by_label("Close").rect().center()
}

#[test]
fn the_settings_saved_with_egui_0_36_open() {
    let mut storage = Memory::default();
    eframe::Storage::set_string(&mut storage, eframe::APP_KEY, SETTINGS.to_owned());
    assert_eq!(Settings::restore(Some(&storage)), settings());
}

/// One gallery alone, as a window's id counts the timelines of its process: nextest runs each test in its own.
#[test]
fn a_window_moved_under_egui_0_36_is_found_at_its_place() {
    let mut storage = Memory::default();
    eframe::Storage::set_string(&mut storage, EGUI_KEY, EGUI_MEMORY.to_owned());
    let memory = eframe::get_value(&storage, EGUI_KEY).expect("egui's memory reads");
    let h = lane_info(Settings { page: "Lane info".to_owned(), ..Settings::default() }, Some(memory));
    let off = close(&h) - CLOSE_AT;
    assert!(off.length() < 1.0, "the window's Close lies {off:?} from where it was left");
}
