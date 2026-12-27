//! Terminal UI: a browser of every module and setting, opened on an About
//! page. Enter opens a dialog to change the selected setting, which saves
//! through sudo when needed (see "TUI apply" in ARCHITECTURE.md).

mod app;
mod apply;
mod components;
mod theme;

use std::time::Duration;

use tunecraft_core::model::Value;

pub use app::run;
pub use theme::Theme;

/// Longest time between the two clicks of a double-click. Terminals report
/// only single clicks.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A value, or `-` when there is none.
fn show(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "-".into(), Value::to_string)
}
