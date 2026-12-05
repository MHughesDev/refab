//! The printer profile (ADR-0033; spec `printers-api.md`, "Printer
//! profile"): storing what a printer reported about itself, and serving the
//! effective profile.
//!
//! A `printer.capabilities` report is stored as the printer layer's
//! `capabilities.*` keys, applied as [`Actor::Detection`] through the same
//! change rules as every other settings change, so it can write nothing but
//! detected keys. The profile is read-only: nothing here writes `machine.*`
//! (only a person does, through the settings routes).

use refab_config::{
    Actor, EffectiveProfile, Layer, LayerStack, ResolvedPrinter, Scope, Write, apply_change,
    capability_writes,
};
use refab_protocol::commands::ConfigSync;
use refab_protocol::events::CapabilitiesReport;
use refab_protocol::{DeviceId, PrinterId, Timestamp};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::config::{self, Target};
use crate::db::{Tx, ts};
use crate::error::ServiceError;
use crate::principal::Principal;
use crate::state::AppState;

/// A stored layer: its settings and version (0 before the first change).
async fn load(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
) -> Result<(Map<String, Value>, i64), ServiceError> {
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT settings, version FROM settings_layers WHERE scope = ? AND scope_id = ?",
    )
    .bind(scope)
    .bind(scope_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(match row {
        Some((text, version)) => match serde_json::from_str(&text) {
            Ok(Value::Object(m)) => (m, version),
            _ => (Map::new(), version),
        },
        None => (Map::new(), 0),
    })
}

fn layer(
    scope: Scope,
    printer: Option<PrinterId>,
    map: Map<String, Value>,
) -> Result<Layer, ServiceError> {
    Layer::from_map(scope, printer, map)
        .map_err(|r| ServiceError::Internal(format!("stored layer is invalid: {r}")))
}

fn writes_json(writes: &[Write]) -> Value {
    Value::Array(
        writes
            .iter()
            .map(|w| match &w.value {
                Some(v) => json!({"key": w.key, "value": v}),
                None => json!({"key": w.key, "unset": true}),
            })
            .collect(),
    )
}

/// Store a `printer.capabilities` report from `device` as the printer's
/// detected settings (`capabilities.*`, actor `detection`). A report that
/// changes nothing writes nothing and answers `None`; one that changes
/// something is one version of the printer's layer, logged as
/// `printer.capabilities_detected` with the system as the actor, and
/// answers the `config.sync` each affected bridge now needs.
///
/// The caller checked that the printer is `device`'s.
pub async fn store_capabilities(
    tx: &mut Tx,
    device: &DeviceId,
    printer: &PrinterId,
    report: &CapabilitiesReport,
    now: Timestamp,
) -> Result<Option<Vec<(DeviceId, ConfigSync)>>, ServiceError> {
    let (install, _) = load(tx, "install", "install").await?;
    let (bridge, _) = load(tx, "bridge", device.as_str()).await?;
    let (current, version) = load(tx, "printer", printer.as_str()).await?;
    let current = layer(Scope::Printer, Some(printer.clone()), current)?;

    let writes = capability_writes(&current, report);
    if writes.is_empty() {
        return Ok(None);
    }
    let before = Value::Object(current.to_map());
    let stack = LayerStack::new(vec![
        layer(Scope::Install, None, install)?,
        layer(Scope::Bridge, None, bridge)?,
        current,
    ])
    .map_err(ServiceError::internal)?;
    // The owner rule lets detection write only `detected` keys; a refusal
    // here is a bug in the writes, never a reason to store part of them.
    let applied = apply_change(&stack, Scope::Printer, &Actor::Detection, now, &writes)
        .map_err(|r| ServiceError::Internal(format!("detected settings refused: {r}")))?;

    let version = version + 1;
    let after = Value::Object(applied.layer.to_map());
    let settings = after.to_string();
    let writes = writes_json(&applied.writes);
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', ?, ?, ?, ?)
         ON CONFLICT (scope, scope_id) DO UPDATE SET settings = excluded.settings,
             version = excluded.version, updated_at = excluded.updated_at",
    )
    .bind(printer.as_str())
    .bind(&settings)
    .bind(version)
    .bind(ts(now))
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_versions (scope, scope_id, version, settings, writes,
                                        actor_kind, actor_id, reverts_version, created_at)
         VALUES ('printer', ?, ?, ?, ?, 'detection', NULL, NULL, ?)",
    )
    .bind(printer.as_str())
    .bind(version)
    .bind(&settings)
    .bind(writes.to_string())
    .bind(ts(now))
    .execute(&mut **tx)
    .await?;
    let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
    activity::record(
        tx,
        Entry::new(
            ActorRef::system(),
            "printer.capabilities_detected",
            Outcome::Ok,
        )
        .printer(printer)
        .subject(format!("printer:{printer}"))
        .detail(json!({"version": version, "keys": keys})),
    )
    .await?;
    // What changed on the printer since the last report goes in its
    // logbook (printer-logbook spec, "Detected events"); the first report
    // is the baseline.
    for (event, detail) in super::logbook::capability_events(&before, &after) {
        super::logbook::detected(tx, printer, event, detail, ts(now)).await?;
    }
    // An OctoPrint is known by its address alone: another machine there
    // must not inherit this printer's profile. A changed firmware name,
    // machine type or build volume holds it until a person confirms.
    let driver: Option<(String,)> =
        sqlx::query_as("SELECT driver FROM printers WHERE printer_id = ?")
            .bind(printer.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    if let Some((driver,)) = driver {
        let changed = super::network::identity_changes(&driver, &before, &after);
        if !changed.is_empty() {
            super::network::hold_for_identity(tx, printer, &changed).await?;
        }
    }
    let syncs = config::bump_and_build_syncs(tx, &Target::Printer(printer.clone())).await?;
    Ok(Some(syncs))
}

/// A printer's effective profile (`{profile}` of the printers-api spec).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrinterProfile {
    /// `prn_…`.
    pub printer_id: String,
    /// The catalog profile, the values with their sources, and the caps.
    #[serde(flatten)]
    pub profile: EffectiveProfile,
}

/// The profile with the version of the printer's layer it was read at
/// (`{profile}` of the HTTP route; G-04). A profile change sends it back as
/// `base_version`, so a change made against values that moved on since is
/// the settings route's `409 version_conflict`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VersionedProfile {
    /// `prn_…`.
    pub printer_id: String,
    /// The printer settings layer's version (0 before its first change).
    pub version: i64,
    /// The catalog profile, the values with their sources, and the caps.
    #[serde(flatten)]
    pub profile: EffectiveProfile,
}

/// Read a printer's effective profile. Anyone who may view the printer may
/// read it; a printer `who` does not reach is not found. The agent tool's
/// shape: without the version (no tool writes the profile).
pub async fn printer_profile(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
) -> Result<PrinterProfile, ServiceError> {
    let read = versioned_printer_profile(app, who, printer).await?;
    Ok(PrinterProfile {
        printer_id: read.printer_id,
        profile: read.profile,
    })
}

/// [`printer_profile`] with the layer's version, read in the same
/// transaction as the values (`GET /v1/printers/{printer_id}/profile`).
pub async fn versioned_printer_profile(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
) -> Result<VersionedProfile, ServiceError> {
    if !who.reaches(printer) {
        return Err(ServiceError::NotFound("printer"));
    }
    let mut tx = app.db.read().await?;
    let doc = config::get(&mut tx, &Target::Printer(printer.clone())).await?;
    tx.rollback().await?;
    // The resolved view as stored; read even if it breaks a rule (the
    // profile shows what is known, the policy refuses what is unsafe).
    let view: ResolvedPrinter =
        serde_json::from_value(doc.resolved).map_err(ServiceError::internal)?;
    Ok(VersionedProfile {
        printer_id: printer.to_string(),
        version: doc.version,
        profile: view.effective_profile(),
    })
}

#[cfg(test)]
mod tests {
    //! Storing reports and serving the profile, through the real database,
    //! the change rules and both listeners with real credentials.

    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};

    use super::*;
    use crate::listen::testing::{World, call};

    /// An Ender 3 with a BLTouch, as its bridge reports it.
    fn bltouch() -> CapabilitiesReport {
        serde_json::from_value(json!({
            "firmware": "Marlin 2.0.8.2", "firmware_version": "2.0.8.2",
            "machine_type": "Ender-3",
            "sd_upload": true, "auto_temp_report": true, "filament_sensor": false,
            "abl": true, "camera": false, "material_slots": 1,
            "leveling": "mesh", "mesh_saved": true, "heated_bed": true,
            "probe_offset_mm": {"x": -44.0, "y": -6.0, "z": -2.05},
            "max_feedrate_mm_s": {"x": 500.0, "y": 450.5, "z": 5.0, "e": 25.0},
            "max_accel_mm_s2": {"x": 500.0, "y": 500.0, "z": 100.0, "e": 5000.0},
        }))
        .unwrap()
    }

    /// A bridge with one printer, stored directly.
    async fn printer(w: &World) -> (DeviceId, PrinterId) {
        let mut tx = w.app.db.write().await.unwrap();
        let device = crate::fleet::create_device(&mut tx, "Workshop PC", None)
            .await
            .unwrap();
        let printer = crate::ids::printer();
        sqlx::query(
            "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
             VALUES (?, ?, 'Ender 3', 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM3\"}', unixepoch())",
        )
        .bind(printer.as_str())
        .bind(device.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        (device, printer)
    }

    async fn store(
        w: &World,
        device: &DeviceId,
        printer: &PrinterId,
        report: &CapabilitiesReport,
    ) -> Option<Vec<(DeviceId, ConfigSync)>> {
        let mut tx = w.app.db.write().await.unwrap();
        let out = store_capabilities(&mut tx, device, printer, report, w.app.clock.now())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        out
    }

    async fn layer(w: &World, printer: &PrinterId) -> (Value, i64) {
        let (settings, version): (String, i64) = sqlx::query_as(
            "SELECT settings, version FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
        )
        .bind(printer.as_str())
        .fetch_one(w.app.db.pool())
        .await
        .unwrap();
        (serde_json::from_str(&settings).unwrap(), version)
    }

    /// `(actor_kind, actor_id)` of every version of the printer's layer.
    async fn version_actors(w: &World, printer: &PrinterId) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT actor_kind, actor_id FROM settings_versions
             WHERE scope = 'printer' AND scope_id = ? ORDER BY version",
        )
        .bind(printer.as_str())
        .fetch_all(w.app.db.pool())
        .await
        .unwrap()
    }

    /// `(actor_kind, actor_id, detail)` of every `printer.capabilities_detected`.
    async fn detected_log(w: &World) -> Vec<(String, Option<String>, Value)> {
        let rows: Vec<(String, Option<String>, String)> = sqlx::query_as(
            "SELECT actor_kind, actor_id, detail FROM activity
             WHERE action = 'printer.capabilities_detected' ORDER BY seq",
        )
        .fetch_all(w.app.db.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(|(k, id, d)| (k, id, serde_json::from_str(&d).unwrap()))
            .collect()
    }

    /// A report is stored as `capabilities.*` by detection, logged with the
    /// system as the actor, and the bridge gets a fresh `config.sync`; the
    /// same report again writes nothing; a value no longer reported is
    /// unset, and one out of range is left out. A person cannot write a
    /// detected key either.
    #[tokio::test]
    async fn server_stores_detected_capabilities_as_system() {
        let w = World::new().await;
        let (device, p) = printer(&w).await;

        let syncs = store(&w, &device, &p, &bltouch()).await.expect("changed");
        let (stored, version) = layer(&w, &p).await;
        assert_eq!(version, 1);
        assert_eq!(stored["capabilities.firmware"], "Marlin 2.0.8.2");
        assert_eq!(stored["capabilities.leveling"], "mesh");
        assert_eq!(stored["capabilities.mesh_saved"], true);
        assert_eq!(
            stored["capabilities.probe_offset_mm"],
            json!({"x": -44.0, "y": -6.0, "z": -2.05})
        );
        assert!(
            stored
                .as_object()
                .unwrap()
                .keys()
                .all(|k| k.starts_with("capabilities.")),
            "a report writes only detected keys: {stored}"
        );
        assert_eq!(version_actors(&w, &p).await, [("detection".into(), None)]);
        let log = detected_log(&w).await;
        assert_eq!(log.len(), 1);
        assert_eq!((log[0].0.as_str(), log[0].1.as_deref()), ("system", None));
        assert_eq!(log[0].2["version"], 1);
        // The bridge's fresh config.sync carries the detected values.
        assert_eq!(syncs.len(), 1);
        let (to, sync) = &syncs[0];
        assert_eq!(to, &device);
        let settings = serde_json::to_value(&sync.printers[0].settings).unwrap();
        assert_eq!(settings["capabilities"]["leveling"], "mesh", "{settings}");

        // Nothing changed: nothing written, nothing logged, no sync.
        assert!(store(&w, &device, &p, &bltouch()).await.is_none());
        assert_eq!(layer(&w, &p).await.1, 1);
        assert_eq!(detected_log(&w).await.len(), 1);

        // Re-detected without the probe offset, and with a feed rate out of
        // range: the offset is unset, the feed rate left out.
        let mut report = bltouch();
        report.probe_offset_mm = None;
        report.max_feedrate_mm_s.as_mut().unwrap().x = 1.0e9;
        store(&w, &device, &p, &report).await.expect("changed");
        let (stored, version) = layer(&w, &p).await;
        assert_eq!(version, 2);
        assert!(stored.get("capabilities.probe_offset_mm").is_none());
        assert!(stored.get("capabilities.max_feedrate_mm_s").is_none());
        assert_eq!(stored["capabilities.leveling"], "mesh");

        // A person (the tray) writing a detected key is refused.
        let (status, res) = call(
            &w.loopback,
            Method::PATCH,
            &format!("/v1/settings/printer/{p}"),
            Some(w.tray()),
            Some(json!({"set": {"capabilities.leveling": "none"}})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
        assert_eq!(res["error"]["code"], "settings_change_refused", "{res}");
        assert_eq!(layer(&w, &p).await.1, 2);
        assert_eq!(
            version_actors(&w, &p).await,
            [("detection".into(), None), ("detection".into(), None)]
        );
    }

    /// `GET /v1/printers/{printer_id}/profile` lists each value with its
    /// source: the person's first, then the printer's, then the catalog's;
    /// the caps never come from the catalog. An agent with `view` reads the
    /// same; a printer outside its allow-list is not found to it.
    #[tokio::test]
    async fn profile_endpoint_lists_value_and_source() {
        let w = World::new().await;
        let (device, p) = printer(&w).await;
        let (_, phone) = w.pair_phone("Pixel").await;
        store(&w, &device, &p, &bltouch()).await.expect("changed");
        // The person picks the catalog profile and confirms a build volume.
        let (status, res) = call(
            &w.lan,
            Method::PATCH,
            &format!("/v1/settings/printer/{p}"),
            Some(&phone),
            Some(json!({"set": {
                "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
                "machine.catalog_profile": {
                    "id": "creality_ender_3", "name": "Creality Ender 3 (stock firmware)",
                    "build_volume_mm": {"x": 235.0, "y": 235.0, "z": 250.0},
                    "nozzle_diameter_mm": 0.4, "max_nozzle_c": 260, "max_bed_c": 110,
                    "heated_bed": false, "leveling": "manual",
                },
                "safety.max_bed_c": 100,
            }})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");

        let path = format!("/v1/printers/{p}/profile");
        let (status, res) = call(&w.lan, Method::GET, &path, Some(&phone), None).await;
        assert_eq!(status, StatusCode::OK, "{res}");
        let profile = &res["profile"];
        assert_eq!(profile["printer_id"], json!(p));
        assert_eq!(
            profile["catalog_profile"],
            json!({"id": "creality_ender_3", "name": "Creality Ender 3 (stock firmware)"})
        );
        let v = &profile["values"];
        assert_eq!(
            v["build_volume_mm"],
            json!({"value": {"x": 220.0, "y": 220.0, "z": 250.0}, "source": "person"})
        );
        // The printer's word beats the catalog's.
        assert_eq!(
            v["leveling"],
            json!({"value": "mesh", "source": "detected"})
        );
        assert_eq!(
            v["heated_bed"],
            json!({"value": true, "source": "detected"})
        );
        assert_eq!(
            v["nozzle_diameter_mm"],
            json!({"value": 0.4, "source": "catalog"})
        );
        assert_eq!(
            v["max_nozzle_c"],
            json!({"value": 260, "source": "catalog"})
        );
        assert_eq!(
            v["max_speed_mm_s"],
            json!({"value": 450, "source": "detected"})
        );
        assert_eq!(
            v["max_accel_mm_s2"],
            json!({"value": 500, "source": "detected"})
        );
        assert_eq!(v["firmware"]["source"], "detected");
        // The machine M115 names (G-01), which the app matches the catalog on.
        assert_eq!(
            v["machine_type"],
            json!({"value": "Ender-3", "source": "detected"})
        );
        assert_eq!(v["mesh_saved"]["source"], "detected");
        assert_eq!(v["extruder"], json!({"value": null, "source": null}));
        // The caps: the person's bed cap; no nozzle cap (the catalog's
        // 260 °C is shown, never enforced).
        assert_eq!(
            profile["temperature_caps"],
            json!({"nozzle_c": null, "bed_c": 100})
        );

        // An agent reads the same profile; a printer list from an older app
        // is ignored, so it still does (ADR-0059: every agent reaches every
        // printer); nobody unpaired gets anything.
        let (_, token) = w.grant(json!(["view"])).await;
        let (status, agent_res) = call(&w.loopback, Method::GET, &path, Some(&token), None).await;
        assert_eq!(status, StatusCode::OK, "{agent_res}");
        assert_eq!(agent_res, res);
        let (agent, token) = w.grant(json!(["view"])).await;
        let (status, res) = call(
            &w.loopback,
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(w.tray()),
            Some(json!({"printers": [crate::ids::printer()]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        let (status, _) = call(&w.loopback, Method::GET, &path, Some(&token), None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(&w.lan, Method::GET, &path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// `GET .../profile` as `who` sees it.
    async fn read_profile(w: &World, who: &str, p: &PrinterId) -> Value {
        let (status, res) = call(
            &w.lan,
            Method::GET,
            &format!("/v1/printers/{p}/profile"),
            Some(who),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        res["profile"].clone()
    }

    /// `PATCH /v1/settings/printer/{p}` as `who`.
    async fn change(w: &World, who: &str, p: &PrinterId, body: Value) -> (StatusCode, Value) {
        // The tray's credential is the PC's own (loopback); a phone's, the LAN's.
        let router = if who == w.tray() { &w.loopback } else { &w.lan };
        call(
            router,
            Method::PATCH,
            &format!("/v1/settings/printer/{p}"),
            Some(who),
            Some(body),
        )
        .await
    }

    /// G-04: `{profile}` carries the printer layer's version, the same
    /// number as its settings document; every change to the layer moves
    /// it, the bridge's detected values included. The agent tool's profile
    /// has no version (no tool writes the profile).
    #[tokio::test]
    async fn profile_has_a_version() {
        let w = World::new().await;
        let (device, p) = printer(&w).await;
        let (_, phone) = w.pair_phone("Pixel").await;

        // Nothing changed yet: version 0.
        assert_eq!(read_profile(&w, &phone, &p).await["version"], 0);

        // Detection moves it.
        store(&w, &device, &p, &bltouch()).await.expect("changed");
        let profile = read_profile(&w, &phone, &p).await;
        assert_eq!(profile["version"], 1);
        assert_eq!(profile["version"], json!(layer(&w, &p).await.1));

        // A person's change moves it, and it matches the settings document.
        let (status, res) = change(
            &w,
            &phone,
            &p,
            json!({"set": {"machine.nozzle_diameter_mm": 0.4}, "base_version": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        let profile = read_profile(&w, &phone, &p).await;
        assert_eq!(profile["version"], 2);
        let (status, doc) = call(
            &w.lan,
            Method::GET,
            &format!("/v1/settings/printer/{p}"),
            Some(&phone),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{doc}");
        assert_eq!(profile["version"], doc["version"]);

        // The agent tool's shape carries none.
        let person = Principal::Person(crate::principal::Person::new(
            crate::principal::PersonVia::Tray,
            w.app.install.person_id.clone(),
        ));
        let agent = printer_profile(&w.app, &person, &p).await.unwrap();
        let tool = serde_json::to_value(&agent).unwrap();
        assert!(tool.get("version").is_none(), "{tool}");
        assert_eq!(tool["values"], profile["values"]);
    }

    /// G-04: a profile change made against a version the layer has moved on
    /// from (here, the window saved first) is `409 version_conflict`, and
    /// nothing changes; read again, the profile shows the values now, and a
    /// change with that version goes through.
    #[tokio::test]
    async fn profile_change_with_a_stale_base_version_is_a_conflict() {
        let w = World::new().await;
        let (device, p) = printer(&w).await;
        let (_, phone) = w.pair_phone("Pixel").await;
        store(&w, &device, &p, &bltouch()).await.expect("changed");

        // The phone and the window both read the profile at version 1.
        let seen = read_profile(&w, &phone, &p).await;
        assert_eq!(seen["version"], 1);

        // The window saves first.
        let (status, res) = change(
            &w,
            w.tray(),
            &p,
            json!({"set": {"machine.max_nozzle_c": 250}, "base_version": seen["version"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");

        // The phone's save, against what it saw, is refused; nothing changes.
        let (status, res) = change(
            &w,
            &phone,
            &p,
            json!({"set": {"machine.max_nozzle_c": 260}, "base_version": seen["version"]}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{res}");
        assert_eq!(res["error"]["code"], "version_conflict", "{res}");
        let (stored, version) = layer(&w, &p).await;
        assert_eq!(version, 2);
        assert_eq!(stored["machine.max_nozzle_c"], 250);

        // The values now, and the next save with their version.
        let now = read_profile(&w, &phone, &p).await;
        assert_eq!(now["version"], 2);
        assert_eq!(
            now["values"]["max_nozzle_c"],
            json!({"value": 250, "source": "person"})
        );
        let (status, res) = change(
            &w,
            &phone,
            &p,
            json!({"set": {"machine.max_nozzle_c": 260}, "base_version": now["version"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        assert_eq!(
            read_profile(&w, &phone, &p).await["values"]["max_nozzle_c"],
            json!({"value": 260, "source": "person"})
        );

        // A detected report also moves the version: a save against the
        // version before it is refused the same way.
        let before = read_profile(&w, &phone, &p).await["version"].clone();
        let mut report = bltouch();
        report.leveling = Some(serde_json::from_value(json!("abl")).unwrap());
        store(&w, &device, &p, &report).await.expect("changed");
        let (status, res) = change(
            &w,
            &phone,
            &p,
            json!({"set": {"machine.nozzle_diameter_mm": 0.6}, "base_version": before}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{res}");
        assert_eq!(res["error"]["code"], "version_conflict", "{res}");
    }

    /// G-04, as the spec says: a profile change without `base_version` is
    /// accepted, as on every settings route (the apps always send one).
    #[tokio::test]
    async fn profile_change_without_base_version_is_accepted() {
        let w = World::new().await;
        let (device, p) = printer(&w).await;
        let (_, phone) = w.pair_phone("Pixel").await;
        store(&w, &device, &p, &bltouch()).await.expect("changed");
        let (status, res) = change(
            &w,
            &phone,
            &p,
            json!({"set": {"machine.nozzle_diameter_mm": 0.4}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        let profile = read_profile(&w, &phone, &p).await;
        assert_eq!(profile["version"], 2);
        assert_eq!(
            profile["values"]["nozzle_diameter_mm"],
            json!({"value": 0.4, "source": "person"})
        );
    }
}
