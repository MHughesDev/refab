//! What an install needs from this PC (`releases.md`, "Updates"):
//! whether anything is active, and stopping the server and the bridge.
//!
//! **Active** is: a printer printing, paused, preparing or finishing, with
//! a job on it, or with a heater target above 0 (the bridge core's own
//! state, [`crate::window::lifecycle::is_active`]), or a job the server has
//! waiting or under way (W-11: [`BUSY_JOB_STATES`], so never while an
//! approval or a bed-clear confirmation is pending). While the server is
//! down nothing can be delivered, so the bridge's state alone decides; when
//! the server is up but its jobs cannot be read, the answer is "cannot
//! tell", and nothing is installed. `bridge.auto_update` is read from the
//! server's `GET /v1/upkeep`; unread, nothing is installed.

use std::time::Duration;

use refab_bridge_core::protocol::events::StateSnapshot;
use reqwest::Method;
use serde_json::Value;

use super::{BoxFut, Machine};
use crate::host::Host;
use crate::window::lifecycle;

/// The job states that hold an install back besides an active printer
/// (W-11: waiting or under way).
pub const BUSY_JOB_STATES: &[&str] = &[
    "slicing",
    "awaiting_approval",
    "queued",
    "delivering",
    "awaiting_bed_clear",
    "starting",
    "printing",
    "paused",
];

fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Why an install must wait now, in one line naming the printer; `None`
/// when nothing is active. `names` maps a printer ID to its name; `jobs` is
/// the server's `GET /v1/jobs?active_only=true` list, when it is up.
pub fn busy_reason(
    snapshot: &StateSnapshot,
    names: &dyn Fn(&str) -> Option<String>,
    jobs: Option<&[Value]>,
) -> Option<String> {
    let active = lifecycle::active_names(snapshot, names);
    match active.as_slice() {
        [] => {}
        [one] => return Some(format!("{one} is in use.")),
        many => return Some(format!("{} are in use.", join(many))),
    }
    let busy: Vec<&Value> = jobs?
        .iter()
        .filter(|j| {
            j["state"]
                .as_str()
                .is_some_and(|s| BUSY_JOB_STATES.contains(&s))
        })
        .collect();
    let state = |j: &Value| j["state"].as_str().unwrap_or("").to_owned();
    let printer = |j: &Value| {
        j["printer_name"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| j["printer_id"].as_str().and_then(names))
            .unwrap_or_else(|| "A printer".to_owned())
    };
    // Under way first, then a person's OK, then a print waiting to start.
    if let Some(j) = busy
        .iter()
        .find(|j| matches!(state(j).as_str(), "printing" | "paused"))
    {
        return Some(format!("{} is in use.", printer(j)));
    }
    if let Some(j) = busy
        .iter()
        .find(|j| matches!(state(j).as_str(), "delivering" | "starting"))
    {
        return Some(format!("{} is getting a print ready.", printer(j)));
    }
    if busy.iter().any(|j| {
        matches!(
            state(j).as_str(),
            "awaiting_approval" | "awaiting_bed_clear"
        )
    }) {
        return Some("A print is waiting for your OK.".to_owned());
    }
    busy.first()
        .map(|_| "A print is waiting to start.".to_owned())
}

/// The install's view of the running app.
#[derive(Clone, Debug)]
pub struct HostMachine {
    host: Host,
}

impl HostMachine {
    /// Over the host.
    pub fn new(host: Host) -> Self {
        HostMachine { host }
    }

    async fn busy_now(&self) -> Result<Option<String>, String> {
        let snapshot = self.host.core().snapshot_now();
        let client = self.host.client();
        let (names, jobs) = match &client {
            None => (Vec::new(), None),
            Some(c) => {
                let names = tokio::time::timeout(Duration::from_secs(2), c.printers())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                let read = tokio::time::timeout(
                    Duration::from_secs(5),
                    c.raw(Method::GET, "/v1/jobs?active_only=true&limit=200", None),
                )
                .await;
                let jobs = match read {
                    Ok(Ok((200, body))) => serde_json::from_slice::<Value>(&body)
                        .ok()
                        .and_then(|v| v["jobs"].as_array().cloned())
                        .ok_or_else(|| "Refab could not read the jobs to check.".to_owned())?,
                    _ => return Err("Refab could not read the jobs to check.".to_owned()),
                };
                (names, Some(jobs))
            }
        };
        let name = |id: &str| {
            names
                .iter()
                .find(|n| n.printer_id == id)
                .map(|n| n.name.clone())
        };
        Ok(busy_reason(&snapshot, &name, jobs.as_deref()))
    }

    /// `GET /v1/upkeep`'s `auto_update` (W-11); unread, an error.
    async fn auto_update_now(&self) -> Result<bool, String> {
        let unread = || "Refab could not read whether updates are on.".to_owned();
        let client = self.host.client().ok_or_else(unread)?;
        let read = tokio::time::timeout(
            Duration::from_secs(5),
            client.raw(Method::GET, "/v1/upkeep", None),
        )
        .await;
        match read {
            Ok(Ok((200, body))) => serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v["auto_update"].as_bool())
                .ok_or_else(unread),
            _ => Err(unread()),
        }
    }
}

impl Machine for HostMachine {
    fn busy(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(self.busy_now())
    }

    fn auto_update(&self) -> BoxFut<'_, Result<bool, String>> {
        Box::pin(self.auto_update_now())
    }

    fn shut_down(&self) -> BoxFut<'_, ()> {
        // The link first, then `shutdown` over the supervision channel (the
        // server finishes the requests in flight and its writes, then
        // exits), then the bridge core, which disconnects the printers
        // without sending them anything.
        Box::pin(self.host.shutdown())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_the_printer() {
        let empty = StateSnapshot { printers: vec![] };
        let none = |_: &str| None;
        assert_eq!(busy_reason(&empty, &none, None), None);
        let jobs = vec![
            serde_json::json!({"state": "queued", "printer_name": "MK4"}),
            serde_json::json!({"state": "delivering", "printer_name": "Ender 3"}),
        ];
        assert_eq!(
            busy_reason(&empty, &none, Some(&jobs)).as_deref(),
            Some("Ender 3 is getting a print ready.")
        );
        let ready = vec![serde_json::json!({"state": "ready", "printer_name": "MK4"})];
        assert_eq!(busy_reason(&empty, &none, Some(&ready)), None);
    }
}
