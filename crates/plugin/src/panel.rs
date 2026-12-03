//! What the Toolpaths and Tool Database panels share: per-user values and list rows.

use crate::craft::plugin::types::{Datum, PluginError, Value as UiValue};
use crate::craft::plugin::user_storage;
use serde_json::json;

pub fn datum(path: String, value: UiValue) -> Datum {
    Datum { path, value }
}

/// A per-user value, kept as JSON; None when it was never set or can't be read.
pub fn stored<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
    user_storage::get(key).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
}

pub fn store<T: serde::Serialize>(key: &str, v: &T) -> Result<(), PluginError> {
    user_storage::set(key, &json!(v).to_string())
}

/// The next value of a per-user counter. A list's row ids carry it, so they change on every redraw:
/// the app keeps a list's row highlight itself and a plugin can't move it, so after a move or a
/// delete it would mark the wrong row. The picked row is marked » instead.
pub fn next_rev(key: &str) -> u64 {
    let r = stored::<u64>(key).unwrap_or(0) + 1;
    let _ = store(key, &r);
    r
}

/// A row id without its redraw counter.
pub fn row_key(row: &str) -> &str {
    row.rsplit_once('#').map_or(row, |(k, _)| k)
}
