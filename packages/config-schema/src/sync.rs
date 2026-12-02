//! The serde form of resolved views inside `config.sync` (bridge ↔ hub
//! protocol). The protocol carries settings as opaque JSON objects
//! ([`Settings`]); these functions turn a typed view into one and back.

use refab_protocol::PrinterId;
use refab_protocol::commands::{ConfigSync, PrinterSettings, Settings};
use serde_json::Value;

use crate::error::{Refusal, RefusalReason};
use crate::fields::{FIELDS, get_path};
use crate::layer::parse_view;
use crate::views::{ResolvedBridge, ResolvedPrinter, SettingsView};

/// A view as a `config.sync` settings object.
pub fn to_settings<T: SettingsView>(view: &T) -> Settings {
    match serde_json::to_value(view).expect("a view serializes") {
        Value::Object(map) => Settings::new(map),
        _ => unreachable!("every view is a struct"),
    }
}

/// Parse a `config.sync` settings object into a view. Every field of the
/// view must be present: a missing key is refused, never filled with a
/// default, so the bridge never loosens a limit on incomplete data. The
/// view's rules are checked too.
pub fn from_settings<T: SettingsView>(settings: &Settings) -> Result<T, Vec<Refusal>> {
    let json = Value::Object(settings.as_map().clone());
    let missing: Vec<Refusal> = FIELDS
        .iter()
        .filter(|f| f.view == T::VIEW && get_path(&json, f.path()).is_none())
        .map(|f| Refusal::new(f.key, RefusalReason::InvalidValue("missing".into())))
        .collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    let view: T = parse_view(json)?;
    let violations = view.violations();
    if violations.is_empty() {
        Ok(view)
    } else {
        Err(violations)
    }
}

/// Build a `config.sync` payload from resolved views.
pub fn config_sync(
    config_version: u64,
    bridge: &ResolvedBridge,
    printers: &[(PrinterId, ResolvedPrinter)],
) -> ConfigSync {
    ConfigSync {
        config_version,
        bridge: to_settings(bridge),
        printers: printers
            .iter()
            .map(|(id, p)| PrinterSettings {
                printer_id: id.clone(),
                settings: to_settings(p),
            })
            .collect(),
    }
}
