//! The hub's writes to the shadow copy of printer state that `fleet` does
//! not offer (ADR-0004): which printers a bridge owns, clearing printers a
//! snapshot no longer lists, telemetry and the bridge-local settings report.

use refab_protocol::events::{LocalSettings, Telemetry};
use refab_protocol::{DeviceId, PrinterId};

use crate::db::Tx;
use crate::error::ServiceError;

fn json_text<T: serde::Serialize>(v: &T) -> Result<String, ServiceError> {
    serde_json::to_string(v).map_err(ServiceError::internal)
}

/// Is `printer` one of `device`'s printers (and not removed)?
pub(super) async fn owns(
    tx: &mut Tx,
    device: &DeviceId,
    printer: &PrinterId,
) -> Result<bool, ServiceError> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM printers WHERE printer_id = ? AND device_id = ? AND removed_at IS NULL",
    )
    .bind(printer.as_str())
    .bind(device.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.is_some())
}

/// A snapshot replaces the shadow: a printer of `device` it does not list
/// has no state until the bridge reports one.
pub(super) async fn clear_missing(
    tx: &mut Tx,
    device: &DeviceId,
    kept: &[&PrinterId],
) -> Result<(), ServiceError> {
    let kept: Vec<&str> = kept.iter().map(|p| p.as_str()).collect();
    sqlx::query(
        "DELETE FROM printer_shadow
         WHERE printer_id IN (SELECT printer_id FROM printers WHERE device_id = ?)
           AND printer_id NOT IN (SELECT value FROM json_each(?))",
    )
    .bind(device.as_str())
    .bind(json_text(&kept)?)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The latest telemetry (kept only once the printer has a state).
pub(super) async fn set_telemetry(
    tx: &mut Tx,
    printer: &PrinterId,
    telemetry: &Telemetry,
) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE printer_shadow SET telemetry = ?, updated_at = unixepoch(), seen_at = unixepoch()
         WHERE printer_id = ?",
    )
    .bind(json_text(telemetry)?)
    .bind(printer.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The bridge's read-only report of its `local` settings (kept only once
/// the printer has a state).
pub(super) async fn set_local_settings(
    tx: &mut Tx,
    printer: &PrinterId,
    local: &LocalSettings,
) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE printer_shadow SET local_settings = ?, updated_at = unixepoch() WHERE printer_id = ?",
    )
    .bind(json_text(local)?)
    .bind(printer.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
