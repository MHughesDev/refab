//! The parts of OctoPrint's REST API and push socket the driver reads,
//! written from OctoPrint's public API documentation (nothing copied from
//! OctoPrint's code). Every field is optional: OctoPrint versions differ, and
//! a missing field means "unknown", never a failure.
//!
//! Secrets: the login answer and the push socket's `connected` message can
//! carry API keys. Those fields are never read into these types, and no
//! type here is ever logged whole.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

/// `GET /api/version`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Version {
    pub api: Option<String>,
    pub server: Option<String>,
    pub text: Option<String>,
}

/// `GET /api/connection`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Connection {
    #[serde(default)]
    pub current: ConnectionCurrent,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ConnectionCurrent {
    pub state: Option<String>,
    pub port: Option<String>,
    pub baudrate: Option<u32>,
    #[serde(rename = "printerProfile")]
    pub printer_profile: Option<String>,
}

/// `GET /api/printerprofiles`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
}

impl Profiles {
    /// The profile `id`, else the one marked current, else the default.
    pub fn pick(&self, id: Option<&str>) -> Option<&Profile> {
        id.and_then(|id| self.profiles.get(id))
            .or_else(|| self.profiles.values().find(|p| p.current == Some(true)))
            .or_else(|| self.profiles.values().find(|p| p.default == Some(true)))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Profile {
    pub id: Option<String>,
    pub name: Option<String>,
    pub model: Option<String>,
    pub current: Option<bool>,
    pub default: Option<bool>,
    #[serde(rename = "heatedBed")]
    pub heated_bed: Option<bool>,
    #[serde(rename = "heatedChamber")]
    pub heated_chamber: Option<bool>,
    pub volume: Option<Volume>,
    pub extruder: Option<Extruder>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Volume {
    #[serde(rename = "formFactor")]
    pub form_factor: Option<String>,
    pub width: Option<f64>,
    pub depth: Option<f64>,
    pub height: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Extruder {
    pub count: Option<u32>,
    #[serde(rename = "sharedNozzle")]
    pub shared_nozzle: Option<bool>,
}

/// OctoPrint's printer state: its text and its flags.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct StateInfo {
    pub text: Option<String>,
    #[serde(default)]
    pub flags: Flags,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Flags {
    pub operational: bool,
    pub printing: bool,
    pub cancelling: bool,
    pub pausing: bool,
    pub resuming: bool,
    pub finishing: bool,
    pub paused: bool,
    pub ready: bool,
    pub error: bool,
    #[serde(rename = "closedOrError")]
    pub closed_or_error: bool,
}

/// One heater reading in `GET /api/printer` or a push `temps` entry.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Reading {
    pub actual: Option<f64>,
    pub target: Option<f64>,
}

/// `GET /api/printer`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Printer {
    #[serde(default)]
    pub state: StateInfo,
    /// `tool0`, `bed`, `chamber`, … → reading (other keys are ignored).
    #[serde(default)]
    pub temperature: BTreeMap<String, Value>,
}

/// `GET /api/job` and the job part of a push `current` message.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub job: JobInfo,
    #[serde(default)]
    pub progress: Progress,
    /// `/api/job` only: the state text.
    pub state: Option<String>,
    /// `/api/job` only (newer OctoPrint): the error text.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct JobInfo {
    #[serde(default)]
    pub file: JobFile,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct JobFile {
    pub name: Option<String>,
    pub path: Option<String>,
    pub origin: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Progress {
    pub completion: Option<f64>,
    #[serde(rename = "printTime")]
    pub print_time: Option<f64>,
    #[serde(rename = "printTimeLeft")]
    pub print_time_left: Option<f64>,
}

/// `POST /api/login` with `{"passive": true}`: only the user name and the
/// session are read (the answer can also carry API keys, which are not).
#[derive(Clone, Deserialize)]
pub struct Login {
    pub name: Option<String>,
    pub session: Option<String>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("name", &self.name)
            .field("session", &self.session.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// `POST /api/files/local` (`201 Created`).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Upload {
    #[serde(default)]
    pub files: UploadFiles,
    pub done: Option<bool>,
    #[serde(rename = "effectiveSelect")]
    pub effective_select: Option<bool>,
    #[serde(rename = "effectivePrint")]
    pub effective_print: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UploadFiles {
    pub local: Option<UploadedFile>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UploadedFile {
    pub name: Option<String>,
    pub path: Option<String>,
    pub origin: Option<String>,
}

/// A push `current` (or `history`) message's payload.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Current {
    #[serde(default)]
    pub state: StateInfo,
    #[serde(default)]
    pub job: JobInfo,
    #[serde(default)]
    pub progress: Progress,
    /// Readings, oldest first: `{"time":…, "tool0":{…}, "bed":{…}}`.
    #[serde(default)]
    pub temps: Vec<BTreeMap<String, Value>>,
    /// The terminal log: `Send: …` and `Recv: …` lines.
    #[serde(default)]
    pub logs: Vec<String>,
}

/// A push `event` message's payload.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Event {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub payload: Value,
}

/// One push socket message: a JSON object with one key that names its kind.
#[derive(Clone, Debug)]
pub enum Push {
    Connected,
    Current(Box<Current>),
    Event(Event),
    /// OctoPrint wants the socket re-authenticated.
    ReauthRequired,
    Other,
}

impl Push {
    pub fn parse(text: &str) -> Option<Push> {
        let v: Value = serde_json::from_str(text).ok()?;
        let obj = v.as_object()?;
        if obj.contains_key("connected") {
            return Some(Push::Connected);
        }
        if let Some(c) = obj.get("current").or_else(|| obj.get("history")) {
            return serde_json::from_value(c.clone())
                .ok()
                .map(|c| Push::Current(Box::new(c)));
        }
        if let Some(e) = obj.get("event") {
            return serde_json::from_value(e.clone()).ok().map(Push::Event);
        }
        if obj.contains_key("reauthRequired") {
            return Some(Push::ReauthRequired);
        }
        Some(Push::Other)
    }
}

/// A heater reading from a JSON value `{"actual":…, "target":…}`.
pub fn reading(v: &Value) -> Option<Reading> {
    serde_json::from_value(v.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::fixtures;

    #[test]
    fn every_fixture_parses() {
        let v: Version = serde_json::from_str(fixtures::VERSION).unwrap();
        assert_eq!(v.server.as_deref(), Some("1.10.2"));
        let c: Connection = serde_json::from_str(fixtures::CONNECTION_OPERATIONAL).unwrap();
        assert_eq!(c.current.state.as_deref(), Some("Operational"));
        assert_eq!(c.current.printer_profile.as_deref(), Some("ender3"));
        let c: Connection = serde_json::from_str(fixtures::CONNECTION_CLOSED).unwrap();
        assert_eq!(c.current.state.as_deref(), Some("Closed"));
        let p: Profiles = serde_json::from_str(fixtures::PRINTER_PROFILES).unwrap();
        let ender = p.pick(Some("ender3")).unwrap();
        assert_eq!(ender.volume.as_ref().unwrap().width, Some(220.0));
        assert_eq!(p.pick(None).unwrap().id.as_deref(), Some("ender3"));
        let pr: Printer = serde_json::from_str(fixtures::PRINTER_OPERATIONAL).unwrap();
        assert!(pr.state.flags.operational && pr.state.flags.ready);
        assert!(reading(&pr.temperature["tool0"]).unwrap().actual.is_some());
        let j: Job = serde_json::from_str(fixtures::JOB_IDLE).unwrap();
        assert_eq!(j.progress.completion, None);
        let j: Job = serde_json::from_str(fixtures::JOB_PRINTING).unwrap();
        assert_eq!(j.progress.completion, Some(22.5));
        let l: Login = serde_json::from_str(fixtures::LOGIN).unwrap();
        assert!(l.session.is_some());
        assert!(!format!("{l:?}").contains(l.session.as_deref().unwrap()));
        let u: Upload = serde_json::from_str(fixtures::UPLOAD).unwrap();
        assert_eq!(u.effective_print, Some(false));
        assert!(matches!(
            Push::parse(fixtures::PUSH_CONNECTED),
            Some(Push::Connected)
        ));
        let Some(Push::Current(cur)) = Push::parse(fixtures::PUSH_CURRENT_PRINTING) else {
            panic!("current");
        };
        assert_eq!(cur.state.text.as_deref(), Some("Printing"));
        assert_eq!(cur.temps.len(), 1);
        let Some(Push::Event(e)) = Push::parse(fixtures::PUSH_EVENT_PRINT_DONE) else {
            panic!("event");
        };
        assert_eq!(e.kind.as_deref(), Some("PrintDone"));
        let Some(Push::Event(e)) = Push::parse(fixtures::PUSH_EVENT_FIRMWARE_DATA) else {
            panic!("event");
        };
        assert_eq!(e.kind.as_deref(), Some("FirmwareData"));
    }
}
