//! What a module says about its charts.

use eventfull_chart_api::{ChartInfoOwned, ChartKind, ChartsOwned};
use eventfull_chart_module::need;
use eventfull_table_api::{InputInfoOwned, KindNeeded, RoleNeeded};

/// Two charts: one of a table, with tracks and properties, and an overlay.
pub fn list() -> ChartsOwned {
    let info = |id: &str, kind| ChartInfoOwned {
        id: id.to_owned(),
        label: format!("Trial {id}"),
        about: "A chart of the trial.".to_owned(),
        menu: "Trial".to_owned(),
        settings: vec!["org.example.trial".to_owned()],
        kind,
        inputs: vec![],
        tracks_max: 96,
        properties_max: 0,
    };
    let frames = InputInfoOwned {
        label: "Frames".to_owned(),
        tables_min: 1,
        tables_max: 2,
        needs: vec![
            need("Time", KindNeeded::Number, RoleNeeded::Independent),
            need("From", KindNeeded::Text, RoleNeeded::Label),
        ],
    };
    let tile = ChartInfoOwned {
        inputs: vec![frames],
        properties_max: 2,
        ..info("tile", ChartKind::Tile)
    };
    ChartsOwned { charts: vec![tile, info("over", ChartKind::Overlay)] }
}
