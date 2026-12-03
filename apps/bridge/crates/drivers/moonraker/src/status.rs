//! Klipper's printer objects as the subscription reports them: the full
//! status from `printer.objects.subscribe`, with each `notify_status_update`
//! diff merged in, read into a [`KlipperStatus`].

use refab_driver::Temperature;
use serde_json::{Map, Value};

use crate::api::{bool_at, f32_at, str_at};
use crate::caps::{HeaterNames, is_filament_sensor};

/// The objects the driver subscribes to, before the heaters and filament
/// sensors this printer has (spec: Transports).
pub const BASE_OBJECTS: &[&str] = &[
    "webhooks",
    "print_stats",
    "virtual_sdcard",
    "idle_timeout",
    "pause_resume",
    "toolhead",
];

/// The objects to subscribe to on a printer whose `printer/objects/list` is
/// `available` (an empty list means "not known": subscribe to the base
/// objects and the heaters).
pub fn subscription_objects(available: &[String], heaters: &HeaterNames) -> Vec<String> {
    let known = |o: &str| available.is_empty() || available.iter().any(|a| a == o);
    let mut v: Vec<String> = BASE_OBJECTS
        .iter()
        .filter(|o| known(o))
        .map(|o| (*o).to_owned())
        .collect();
    for h in heaters.objects() {
        if known(&h) && !v.contains(&h) {
            v.push(h);
        }
    }
    for o in available.iter().filter(|o| is_filament_sensor(o)) {
        v.push(o.clone());
    }
    v
}

/// Whether Klipper is connected to Moonraker, and in what state.
#[derive(Clone, Debug, PartialEq)]
pub enum Klippy {
    Ready,
    Startup,
    /// `shutdown`, with Klipper's message.
    Shutdown(String),
    /// `error` (Klipper could not start: configuration, MCU), with its message.
    Error(String),
    /// Moonraker is up, Klipper is not connected to it.
    Disconnected,
}

/// The merged status of every subscribed object.
#[derive(Clone, Debug, Default)]
pub struct StatusStore {
    objects: Map<String, Value>,
    klippy_connected: bool,
}

impl StatusStore {
    pub fn new(klippy_connected: bool) -> Self {
        StatusStore {
            objects: Map::new(),
            klippy_connected,
        }
    }

    /// Replaces everything with a full status (`{"<object>": {…}, …}`).
    pub fn replace(&mut self, status: &Value) {
        self.objects = status.as_object().cloned().unwrap_or_default();
        self.klippy_connected = true;
    }

    /// Merges a `notify_status_update` diff.
    pub fn merge(&mut self, diff: &Value) {
        if let Some(d) = diff.as_object() {
            for (k, v) in d {
                merge_into(self.objects.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    }

    pub fn set_klippy_connected(&mut self, connected: bool) {
        self.klippy_connected = connected;
    }

    /// Marks Klipper as shut down when only the notification has come yet
    /// (its own status update, with the message, normally follows).
    pub fn note_shutdown(&mut self) {
        let wh = self
            .objects
            .entry("webhooks".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if str_at(wh, "state") != Some("shutdown") {
            merge_into(
                wh,
                &serde_json::json!({"state": "shutdown", "state_message": "Klipper shut down"}),
            );
        }
    }

    pub fn object(&self, name: &str) -> Option<&Value> {
        self.objects.get(name)
    }

    /// The normalized reading of the store.
    pub fn read(&self, heaters: &HeaterNames) -> KlipperStatus {
        let null = Value::Null;
        let wh = self.object("webhooks").unwrap_or(&null);
        let msg = str_at(wh, "state_message").unwrap_or("").trim().to_owned();
        let klippy = if !self.klippy_connected {
            Klippy::Disconnected
        } else {
            match str_at(wh, "state") {
                Some("startup") => Klippy::Startup,
                Some("shutdown") => Klippy::Shutdown(msg),
                Some("error") => Klippy::Error(msg),
                _ => Klippy::Ready,
            }
        };
        let ps = self.object("print_stats").unwrap_or(&null);
        let sd = self.object("virtual_sdcard").unwrap_or(&null);
        let it = self.object("idle_timeout").unwrap_or(&null);
        let pr = self.object("pause_resume").unwrap_or(&null);

        let mut temps = Vec::new();
        for name in heaters.objects() {
            let Some(h) = self.object(&name) else {
                continue;
            };
            let (Some(heater), Some(actual)) = (heaters.heater_of(&name), f32_at(h, "temperature"))
            else {
                continue;
            };
            temps.push(Temperature {
                heater,
                actual_c: actual,
                target_c: f32_at(h, "target").unwrap_or(0.0),
            });
        }

        let runout = self.objects.iter().any(|(k, v)| {
            is_filament_sensor(k)
                && bool_at(v, "enabled").unwrap_or(true)
                && bool_at(v, "filament_detected") == Some(false)
        });

        KlipperStatus {
            klippy,
            print_state: str_at(ps, "state").map(str::to_owned),
            print_message: str_at(ps, "message").unwrap_or("").trim().to_owned(),
            filename: str_at(ps, "filename")
                .filter(|f| !f.is_empty())
                .map(str::to_owned),
            progress: f32_at(sd, "progress").filter(|p| p.is_finite()),
            layer: ps
                .pointer("/info/current_layer")
                .and_then(Value::as_u64)
                .and_then(|l| u32::try_from(l).ok()),
            print_duration: ps.get("print_duration").and_then(Value::as_f64),
            idle_state: str_at(it, "state").map(str::to_owned),
            is_paused: bool_at(pr, "is_paused"),
            runout,
            temps,
        }
    }
}

/// A deep merge: objects merge key by key, anything else is replaced.
fn merge_into(target: &mut Value, diff: &Value) {
    match (target, diff) {
        (Value::Object(t), Value::Object(d)) => {
            for (k, v) in d {
                merge_into(t.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (t, d) => *t = d.clone(),
    }
}

/// What the driver reads from Klipper's objects.
#[derive(Clone, Debug, PartialEq)]
pub struct KlipperStatus {
    pub klippy: Klippy,
    /// `print_stats.state`: `standby`, `printing`, `paused`, `complete`,
    /// `cancelled`, `error`.
    pub print_state: Option<String>,
    pub print_message: String,
    pub filename: Option<String>,
    /// `virtual_sdcard.progress`, 0..=1.
    pub progress: Option<f32>,
    pub layer: Option<u32>,
    pub print_duration: Option<f64>,
    /// `idle_timeout.state`: `Idle`, `Ready`, `Printing`.
    pub idle_state: Option<String>,
    pub is_paused: Option<bool>,
    /// An enabled filament sensor reports no filament.
    pub runout: bool,
    pub temps: Vec<Temperature>,
}

impl KlipperStatus {
    /// An idle, ready printer (tests).
    pub fn ready_idle() -> Self {
        KlipperStatus {
            klippy: Klippy::Ready,
            print_state: Some("standby".into()),
            print_message: String::new(),
            filename: None,
            progress: Some(0.0),
            layer: None,
            print_duration: Some(0.0),
            idle_state: Some("Idle".into()),
            is_paused: Some(false),
            runout: false,
            temps: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::KlipperConfig;
    use crate::fixtures;
    use refab_driver::Heater;

    fn voron_heaters() -> HeaterNames {
        let cfg: Value = serde_json::from_str(fixtures::CONFIGFILE_VORON).unwrap();
        KlipperConfig::from_query(&cfg["result"])
            .unwrap()
            .heater_names()
    }

    #[test]
    fn subscription_covers_the_printers_objects() {
        let list: Value = serde_json::from_str(fixtures::OBJECTS_LIST_VORON).unwrap();
        let available: Vec<String> =
            serde_json::from_value(list["result"]["objects"].clone()).unwrap();
        let objs = subscription_objects(&available, &voron_heaters());
        for o in [
            "webhooks",
            "print_stats",
            "virtual_sdcard",
            "idle_timeout",
            "pause_resume",
            "toolhead",
            "extruder",
            "heater_bed",
            "heater_generic chamber_heater",
            "filament_switch_sensor runout",
        ] {
            assert!(objs.iter().any(|x| x == o), "{o} missing from {objs:?}");
        }
        assert!(!objs.iter().any(|x| x == "gcode_macro PAUSE"));
    }

    #[test]
    fn merges_diffs_into_the_full_status() {
        let sub: Value = serde_json::from_str(fixtures::SUBSCRIBE_VORON).unwrap();
        let mut store = StatusStore::new(true);
        store.replace(&sub["result"]["status"]);
        let heaters = voron_heaters();
        let idle = store.read(&heaters);
        assert_eq!(idle.klippy, Klippy::Ready);
        assert_eq!(idle.print_state.as_deref(), Some("standby"));
        assert_eq!(idle.temps.len(), 3);

        let n: Value = serde_json::from_str(fixtures::NOTIFY_STATUS_PRINTING).unwrap();
        store.merge(&n["params"][0]);
        let s = store.read(&heaters);
        assert_eq!(s.print_state.as_deref(), Some("printing"));
        assert_eq!(s.progress, Some(0.25));
        assert_eq!(s.layer, Some(12));
        assert_eq!(s.filename.as_deref(), Some("refab-job-1.gcode"));
        let nozzle = s
            .temps
            .iter()
            .find(|t| t.heater == Heater::Nozzle(0))
            .unwrap();
        assert_eq!((nozzle.actual_c, nozzle.target_c), (239.8, 240.0));
        // Untouched fields survive the merge.
        assert_eq!(
            store.object("print_stats").unwrap()["total_duration"],
            Value::from(0.0)
        );
        let chamber = s
            .temps
            .iter()
            .find(|t| t.heater == Heater::Chamber)
            .unwrap();
        assert_eq!(chamber.actual_c, 22.1);

        let shut: Value = serde_json::from_str(fixtures::NOTIFY_STATUS_SHUTDOWN).unwrap();
        store.merge(&shut["params"][0]);
        assert!(matches!(
            store.read(&heaters).klippy,
            Klippy::Shutdown(m) if m.starts_with("MCU 'mcu' shutdown: Timer too close")
        ));
    }
}
