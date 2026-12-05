//! Recorded Moonraker responses for the fake Moonraker and the tests.
//!
//! Moonraker is GPL-3.0 (docs/licensing.md): nothing here is copied from its
//! source or its test files. Every response was written by hand, in the
//! shapes Moonraker's public API documentation gives, for two made-up
//! printers: a CoreXY "Voron" (350 × 350 × 340 mm, probe and bed mesh,
//! chamber heater, filament sensor) and a Klipper-flashed Ender 3 (cartesian,
//! no probe).

/// `GET /server/info`.
pub const SERVER_INFO: &str = include_str!("server_info.json");
/// `GET /printer/info`.
pub const PRINTER_INFO: &str = include_str!("printer_info.json");
/// `GET /printer/objects/list` on the Voron.
pub const OBJECTS_LIST_VORON: &str = include_str!("objects_list_voron.json");
/// `GET /printer/objects/query?configfile=settings` on the Voron.
pub const CONFIGFILE_VORON: &str = include_str!("configfile_voron.json");
/// `GET /printer/objects/list` on the Ender 3.
pub const OBJECTS_LIST_ENDER3: &str = include_str!("objects_list_ender3.json");
/// `GET /printer/objects/query?configfile=settings` on the Ender 3.
pub const CONFIGFILE_ENDER3: &str = include_str!("configfile_ender3.json");
/// `GET /printer/objects/query?bed_mesh` on the Voron.
pub const BED_MESH_VORON: &str = include_str!("bed_mesh_voron.json");
/// `GET /machine/system_info`.
pub const SYSTEM_INFO: &str = include_str!("system_info.json");
/// `POST /server/files/upload` (201); `FILE_PATH` is replaced by the name.
pub const UPLOAD_CREATED: &str = include_str!("upload_created.json");
/// The answer to `printer.objects.subscribe` on an idle Voron.
pub const SUBSCRIBE_VORON: &str = include_str!("subscribe_voron.json");
/// A `notify_status_update` mid-print.
pub const NOTIFY_STATUS_PRINTING: &str = include_str!("notify_status_printing.json");
/// A `notify_status_update` as Klipper shuts down (MCU timer error).
pub const NOTIFY_STATUS_SHUTDOWN: &str = include_str!("notify_status_shutdown.json");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fixture_is_valid_json() {
        for (name, text) in [
            ("server_info", SERVER_INFO),
            ("printer_info", PRINTER_INFO),
            ("objects_list_voron", OBJECTS_LIST_VORON),
            ("configfile_voron", CONFIGFILE_VORON),
            ("objects_list_ender3", OBJECTS_LIST_ENDER3),
            ("configfile_ender3", CONFIGFILE_ENDER3),
            ("bed_mesh_voron", BED_MESH_VORON),
            ("system_info", SYSTEM_INFO),
            ("upload_created", UPLOAD_CREATED),
            ("subscribe_voron", SUBSCRIBE_VORON),
            ("notify_status_printing", NOTIFY_STATUS_PRINTING),
            ("notify_status_shutdown", NOTIFY_STATUS_SHUTDOWN),
        ] {
            serde_json::from_str::<serde_json::Value>(text)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}
