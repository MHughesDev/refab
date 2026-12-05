//! The card builder (ADR-0022; app-socket.md, "Cards"): A2UI v1.0
//! `createSurface` messages from the Refab catalog, made from tool results.
//! The model never writes A2UI.
//!
//! **Human-only cards** (`ApprovalCard`, `SecureInput`, `SettingsCard`,
//! `StopPrinterButton`, `CancelJobButton`, `KillSwitch`, `BedClearCard`, and
//! the P1 cards) are placed by ID
//! only: the component carries `id`, `component` and its ID properties as
//! plain strings, nothing else, and the surface has no data model. The app
//! fills them from the API by those IDs. A card whose ID is missing or
//! malformed is not placed. No card refers to a human-only function.

use serde_json::{Map, Value, json};

use crate::tools::{ToolError, ToolOutput};

/// The Refab catalog (`apps/mobile/src/a2ui/catalogs/refab-catalog.ts`).
pub const REFAB_CATALOG_ID: &str = "https://refab.ai/a2ui/catalogs/refab/v1/catalog.json";
/// The A2UI protocol version.
pub const A2UI_VERSION: &str = "1.0";
/// The action a `PrinterPicker` sends back.
pub const PRINTER_PICKED: &str = "printer_picked";

/// Human-only components and the ID properties each takes (the catalog's
/// `HUMAN_ONLY_COMPONENTS`).
pub const HUMAN_ONLY_COMPONENTS: &[(&str, &[&str])] = &[
    ("ApprovalCard", &["approvalRequestId"]),
    ("CancelJobButton", &["jobId"]),
    ("StopPrinterButton", &["printerId"]),
    ("KillSwitch", &[]),
    ("SecureInput", &["printerId", "secret"]),
    ("SettingsCard", &["printerId", "section", "proposalId"]),
    // P1-11 and P1-17 (app-socket.md, "Cards").
    ("CaptureCard", &["designId"]),
    ("ApproveDesignButton", &["designVersionId"]),
    ("ComputeTierCard", &[]),
    ("ProjectCard", &["projectId"]),
    ("ProjectImportCard", &["fileId"]),
    // G-09 (app-socket.md, "Bed-clear in the chat").
    ("BedClearCard", &["jobId"]),
];

/// The ID properties a human-only component may leave out. A
/// `SettingsCard` names its printer, except a proposal (ADR-0037), which
/// names its proposal and, for a printer's layer, the printer, and the
/// Assistant's section (ADR-0038), which names nothing: there is one
/// Assistant. Only a proposal takes a `proposalId`.
pub const HUMAN_ONLY_OPTIONAL_IDS: &[(&str, &[&str])] =
    &[("SettingsCard", &["printerId", "proposalId"])];

/// The `SettingsCard` section of a proposal.
pub const PROPOSAL: &str = "proposal";
/// The `SettingsCard` section of Settings → Assistant (ADR-0038).
pub const ASSISTANT: &str = "assistant";

/// Functions only a person's tap may run (the catalog's
/// `HUMAN_ONLY_FUNCTIONS`).
pub const HUMAN_ONLY_FUNCTIONS: &[&str] = &[
    "approveJob",
    "denyJob",
    "cancelJob",
    "stopPrinter",
    "engageKillSwitch",
    "submitSecret",
    "saveSettings",
    "dismissProposal",
    // M1-32 (app-socket.md, "Settings"): Check connection in the card.
    "checkAssistantConnection",
    // P1-11 and P1-17 (app-socket.md, "Cards").
    "openScaleCard",
    "uploadPhoto",
    "removePhoto",
    "finishCapture",
    "approveDesign",
    "setComputePin",
    "detectCompute",
    "renameProject",
    "archiveProject",
    "exportProject",
    "deleteProject",
    "editProjectNote",
    "deleteProjectNote",
    "importProject",
    // G-09: `Confirm and start` on the BedClearCard.
    "confirmBedClear",
];

/// One placed card.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Its surface.
    pub surface_id: String,
    /// The agent actions it may send back.
    pub actions: Vec<&'static str>,
    /// The A2UI `createSurface` message.
    pub message: Value,
}

/// The catalog's ID pattern: `^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$`.
pub fn is_entity_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=128).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'-'))
}

fn entity(v: &Value) -> Option<String> {
    v.as_str().filter(|s| is_entity_id(s)).map(str::to_owned)
}

fn short(v: &Value) -> Option<String> {
    v.as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(200).collect())
}

fn surface(root: Value, actions: Vec<&'static str>) -> Card {
    let surface_id = crate::ids::new_id("srf");
    let message = json!({
        "version": A2UI_VERSION,
        "createSurface": {
            "surfaceId": surface_id,
            "catalogId": REFAB_CATALOG_ID,
            "components": [root],
        }
    });
    Card {
        surface_id,
        actions,
        message,
    }
}

/// A human-only card: only `id`, `component` and its ID properties, each a
/// plain string ID. None if the component is not human-only, a property is
/// missing, repeated or extra, or an ID is malformed; a `SettingsCard`
/// also needs the IDs its section takes.
pub fn human_only(component: &str, ids: &[(&str, &str)]) -> Option<Card> {
    let (_, wanted) = HUMAN_ONLY_COMPONENTS
        .iter()
        .find(|(name, _)| *name == component)?;
    let optional: &[&str] = HUMAN_ONLY_OPTIONAL_IDS
        .iter()
        .find(|(name, _)| *name == component)
        .map_or(&[], |(_, o)| o);
    let has = |key: &str| ids.iter().filter(|(k, _)| *k == key).count();
    if !ids.iter().all(|(k, _)| wanted.contains(k) && has(k) == 1)
        || !wanted.iter().all(|k| optional.contains(k) || has(k) == 1)
    {
        return None;
    }
    if component == "SettingsCard" {
        let section = ids
            .iter()
            .find(|(k, _)| *k == "section")
            .map_or("", |(_, v)| *v);
        let fits = match section {
            PROPOSAL => has("proposalId") == 1,
            ASSISTANT => has("printerId") == 0 && has("proposalId") == 0,
            _ => has("printerId") == 1 && has("proposalId") == 0,
        };
        if !fits {
            return None;
        }
    }
    let mut root = Map::new();
    root.insert("id".into(), json!("root"));
    root.insert("component".into(), json!(component));
    for (key, value) in ids {
        if !is_entity_id(value) {
            return None;
        }
        root.insert((*key).to_owned(), json!(value));
    }
    Some(surface(Value::Object(root), Vec::new()))
}

/// Look `key` up in `v`, or in `v.job`.
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    match v.get(key) {
        Some(found) if !found.is_null() => found,
        _ => v
            .get("job")
            .and_then(|j| j.get(key))
            .unwrap_or(&Value::Null),
    }
}

fn progress_cards(result: &Value) -> Vec<Card> {
    let Some(job_id) = entity(field(result, "job_id")) else {
        return Vec::new();
    };
    let title = short(field(result, "name"))
        .or_else(|| short(field(result, "job_name")))
        .unwrap_or_else(|| "Print job".into());
    let mut progress = field(result, "progress").as_f64().unwrap_or(0.0);
    if progress > 1.0 {
        progress /= 100.0;
    }
    let mut root = json!({
        "id": "root",
        "component": "PrintProgress",
        "jobId": job_id,
        "title": title,
        "progress": progress.clamp(0.0, 1.0),
    });
    if let Some(state) = short(field(result, "state")) {
        root["status"] = json!(state);
    }
    if let Some(s) = field(result, "remaining_s").as_f64() {
        root["remainingSeconds"] = json!(s);
    }
    let mut cards = vec![surface(root, Vec::new())];
    if let Some(printer) = entity(field(result, "printer_id")) {
        cards.extend(human_only("StopPrinterButton", &[("printerId", &printer)]));
    }
    cards
}

/// `get_slice` with a `done` slice (app-socket.md, "Cards"): the job's
/// name, the slicer's print time and filament, and the material (with the
/// quality). None for a slice still `slicing`, `failed`, missing (a job
/// made from ready G-code) or without its time or filament.
fn slice_card(result: &Value) -> Option<Card> {
    let slice = result.get("slice").filter(|s| s["state"] == "done")?;
    let time = slice.get("print_time_s")?.as_f64()?;
    let grams = slice.get("filament_g")?.as_f64()?;
    let mut root = json!({
        "id": "root",
        "component": "SliceSummary",
        "title": short(&result["job"]["name"]).unwrap_or_else(|| "Sliced".into()),
        "printTimeSeconds": time,
        "filamentGrams": grams,
    });
    let material = match (short(&slice["material"]), short(&slice["quality"])) {
        (Some(m), Some(q)) => Some(format!("{m}, {q}")),
        (m, _) => m,
    };
    if let Some(m) = material {
        root["material"] = json!(m);
    }
    Some(surface(root, Vec::new()))
}

/// Name the printer on a `SliceSummary` card (the caller looks the name up:
/// `get_slice` gives only the job's `printer_id`). Other cards are left as
/// they are.
pub fn name_slice_printer(card: &mut Card, printer_name: &str) {
    let Some(root) = card.message["createSurface"]["components"]
        .as_array_mut()
        .and_then(|c| c.first_mut())
    else {
        return;
    };
    if root["component"] == "SliceSummary"
        && let Some(name) = short(&json!(printer_name))
    {
        root["printerName"] = json!(name);
    }
}

/// A candidate's jobs ahead, in words, for the picker's `detail`.
fn jobs_ahead_words(c: &Value) -> Option<String> {
    Some(match c["jobs_ahead"].as_u64()? {
        0 => "No jobs ahead".to_owned(),
        1 => "1 job ahead".to_owned(),
        n => format!("{n} jobs ahead"),
    })
}

/// `pick_best_printer`'s candidates (app-socket spec, "Cards"): each
/// eligible one, with its jobs ahead in words; none when none is.
fn picker_card(result: &Value) -> Option<Card> {
    let printers: Vec<Value> = result
        .get("candidates")?
        .as_array()?
        .iter()
        .filter(|c| c["eligible"] != json!(false))
        .filter_map(|c| {
            let mut p = json!({
                "printerId": entity(&c["printer_id"])?,
                "name": short(&c["name"])?,
            });
            for key in ["status", "detail"] {
                if let Some(s) = short(&c[key]) {
                    p[key] = json!(s);
                }
            }
            if p.get("detail").is_none()
                && let Some(words) = jobs_ahead_words(c)
            {
                p["detail"] = json!(words);
            }
            Some(p)
        })
        .take(50)
        .collect();
    if printers.is_empty() {
        return None;
    }
    let root = json!({
        "id": "root",
        "component": "PrinterPicker",
        "label": "Pick a printer",
        "printers": printers,
        "value": {"@path": "/printerId"},
        "action": {"event": {"name": PRINTER_PICKED, "context": {"printerId": {"@path": "/printerId"}}}},
    });
    Some(surface(root, vec![PRINTER_PICKED]))
}

/// An approval card for `approval_request_id`, if it is a well-formed ID.
pub fn approval(approval_request_id: &str) -> Option<Card> {
    human_only(
        "ApprovalCard",
        &[("approvalRequestId", approval_request_id)],
    )
}

/// The job a `request_print` result left waiting for a person's approval.
/// Its approval card is placed when the server's `job.awaiting_approval`
/// event names the approval request (the tool result does not). A job
/// already waiting for bed-clear was approved: it gets its `BedClearCard`.
pub fn awaiting_approval(tool: &str, result: &Result<ToolOutput, ToolError>) -> Option<String> {
    match (tool, result) {
        ("request_print", Ok(out))
            if out.result["status"] == "awaiting_approval"
                && awaiting_bed_clear(tool, result).is_none() =>
        {
            entity(field(&out.result, "job_id"))
        }
        _ => None,
    }
}

/// The job a tool result shows waiting for bed-clear (app-socket.md,
/// "Bed-clear in the chat"): `request_print` (whose `status` says
/// `awaiting_approval` for it) or `get_job`, with the job `awaiting_bed_clear`
/// and a well-formed `job_id`.
pub fn awaiting_bed_clear(tool: &str, result: &Result<ToolOutput, ToolError>) -> Option<String> {
    match (tool, result) {
        ("request_print" | "get_job", Ok(out))
            if field(&out.result, "state") == "awaiting_bed_clear" =>
        {
            entity(field(&out.result, "job_id"))
        }
        _ => None,
    }
}

/// The human-only `BedClearCard` for `job_id`, if it is a well-formed ID.
/// Only the person's press on it confirms (`confirmBedClear`).
pub fn bed_clear(job_id: &str) -> Option<Card> {
    human_only("BedClearCard", &[("jobId", job_id)])
}

/// The job a placed `BedClearCard` is for.
pub fn bed_clear_job(card: &Card) -> Option<&str> {
    let root = &card.message["createSurface"]["components"][0];
    if root["component"] == "BedClearCard" {
        root["jobId"].as_str()
    } else {
        None
    }
}

/// The `SettingsCard` section for a machine profile (a printer's
/// `machine.*` and `identity.*` fields; app-ui.md, "The `machine_profile`
/// settings section").
pub const MACHINE_PROFILE: &str = "machine_profile";

/// The `SettingsCard` section that holds settings field `key`: the
/// approval mode and its `auto_approve.*` limits, the machine profile
/// (`machine.*`, `identity.*`), or else the safety limits.
pub fn settings_section(key: &str) -> &'static str {
    if key.contains("approval_mode") || key.starts_with("auto_approve") {
        "approval_mode"
    } else if key.starts_with("machine.") || key.starts_with("identity.") {
        MACHINE_PROFILE
    } else {
        "safety_limits"
    }
}

/// Does the refused secret `key` name a printer's access code?
fn is_access_code(key: &str) -> bool {
    let k = key.to_ascii_lowercase().replace('-', "_");
    k == "access_code" || k.ends_with(".access_code")
}

/// The card for a refused `request_settings_change` (app-socket.md,
/// "Cards"): only a person changes settings, so they get the card where
/// they can. A proposal the person can save is its `SettingsCard`
/// (`proposal`, and the printer for a printer's layer); a printer's access
/// code is its `SecureInput`; an Assistant setting (`assistant.*`,
/// ADR-0038) is Settings → Assistant as a card (`assistant`, no ID);
/// otherwise the printer's own settings section. None where only the tray
/// can change it, for a value that fails its own check, for any other
/// secret (the model keys are typed only in Settings → Assistant), or
/// without a printer to show.
fn settings_refused_card(input: &Value, detail: &Value) -> Option<Card> {
    let tray_only = detail["where"]["surfaces"]
        .as_array()
        .is_some_and(|s| s.len() == 1 && s[0] == "tray");
    if tray_only || !detail["invalid"].is_null() {
        return None;
    }
    let printer = entity(&input["printer_id"]);
    if let Some(secret) = detail.get("secret").filter(|s| !s.is_null()) {
        return match (secret.as_str().is_some_and(is_access_code), printer) {
            (true, Some(p)) => human_only(
                "SecureInput",
                &[("printerId", &p), ("secret", "access_code")],
            ),
            _ => None,
        };
    }
    if let Some(proposal) = entity(&detail["proposal_id"]) {
        let mut ids = vec![("section", PROPOSAL), ("proposalId", proposal.as_str())];
        if let Some(p) = &printer {
            ids.push(("printerId", p.as_str()));
        }
        return human_only("SettingsCard", &ids);
    }
    let key = detail["key"].as_str().unwrap_or("");
    if printer.is_none() && key.starts_with("assistant.") {
        return human_only("SettingsCard", &[("section", ASSISTANT)]);
    }
    let p = entity(&detail["printer_id"]).or(printer)?;
    human_only(
        "SettingsCard",
        &[("printerId", &p), ("section", settings_section(key))],
    )
}

/// The cards for one tool call: its name, its input and its result
/// (app-socket.md, "Cards").
pub fn for_tool(tool: &str, input: &Value, result: &Result<ToolOutput, ToolError>) -> Vec<Card> {
    if let Some(job) = awaiting_bed_clear(tool, result) {
        return bed_clear(&job).into_iter().collect();
    }
    match (tool, result) {
        ("request_print", Ok(out)) => match out.result["status"].as_str() {
            Some("awaiting_approval") => entity(field(&out.result, "approval_request_id"))
                .and_then(|id| approval(&id))
                .into_iter()
                .collect(),
            Some("started") => progress_cards(&out.result),
            _ => Vec::new(),
        },
        ("get_job", Ok(out)) => {
            let state = field(&out.result, "state").as_str().unwrap_or("");
            if matches!(state, "starting" | "printing" | "paused") {
                progress_cards(&out.result)
            } else {
                Vec::new()
            }
        }
        // `slice` answers only `{job}`, still slicing: the summary comes
        // from `get_slice` once the slice is done.
        ("get_slice", Ok(out)) => slice_card(&out.result).into_iter().collect(),
        ("pick_best_printer", Ok(out)) => picker_card(&out.result).into_iter().collect(),
        // A printer an agent added has no machine profile, so its caps are
        // unknown: the person picks the profile (M1-20; ADR-0029). An agent
        // adds USB printers only, which take no access code.
        ("add_printer", Ok(out)) => entity(&out.result["printer_id"])
            .and_then(|p| {
                human_only(
                    "SettingsCard",
                    &[("printerId", &p), ("section", MACHINE_PROFILE)],
                )
            })
            .into_iter()
            .collect(),
        ("request_settings_change", Err(e)) if e.code == "settings_change_refused" => {
            settings_refused_card(input, &e.detail.clone().unwrap_or(Value::Null))
                .into_iter()
                .collect()
        }
        // Photos are the person's: the capture card where they take them
        // (P1; app-socket spec, "Cards").
        ("create_design" | "get_design", Ok(out))
            if out.result["design"]["state"] == "capturing" =>
        {
            entity(&out.result["design"]["design_id"])
                .and_then(|d| human_only("CaptureCard", &[("designId", &d)]))
                .into_iter()
                .collect()
        }
        // The 3D preview: IDs only. The app pins the human-only approve
        // button to it itself, from the API.
        ("render_preview", Ok(out)) => design_preview(&out.result).into_iter().collect(),
        // The PC's compute tier: one card, no ID (one PC); the pin is the
        // person's, in it.
        ("get_compute_status", Ok(_)) => human_only("ComputeTierCard", &[]).into_iter().collect(),
        // A project the Assistant read: its card, where the person's own
        // controls are (the session places it once per project).
        ("get_project", Ok(out)) => entity(&out.result["project"]["project_id"])
            .and_then(|p| human_only("ProjectCard", &[("projectId", &p)]))
            .into_iter()
            .collect(),
        // A project change is the person's: the card where they make it.
        ("request_project_change", Err(e)) if e.code == "human_only" => {
            if input["action"] == "import" {
                entity(&input["file_id"])
                    .and_then(|f| human_only("ProjectImportCard", &[("fileId", &f)]))
            } else {
                entity(&input["project_id"])
                    .and_then(|p| human_only("ProjectCard", &[("projectId", &p)]))
            }
            .into_iter()
            .collect()
        }
        _ => Vec::new(),
    }
}

/// `DesignPreview`: an agent card that carries only `designId` and, for a
/// version, `designVersionId` (app-socket spec, "Cards").
fn design_preview(result: &Value) -> Option<Card> {
    let design = entity(&result["design_id"])?;
    let mut root = json!({"id": "root", "component": "DesignPreview", "designId": design});
    if !result["version_id"].is_null() {
        root["designVersionId"] = json!(entity(&result["version_id"])?);
    }
    Some(surface(root, Vec::new()))
}

#[cfg(test)]
mod design_cards {
    use super::*;

    fn ok(result: Value) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput {
            result,
            summary: "done".into(),
        })
    }

    fn root(card: &Card) -> &Value {
        &card.message["createSurface"]["components"][0]
    }

    /// `pick_best_printer` places a `PrinterPicker` with the eligible
    /// candidates only, each with its jobs ahead in words; none when no
    /// candidate is eligible.
    #[test]
    fn best_printer_picker_lists_eligible_candidates() {
        let result = ok(json!({"printer_id": "prn_2", "candidates": [
            {"printer_id": "prn_2", "name": "MK4", "eligible": true, "reason": null,
             "jobs_ahead": 0, "can_start_now": true},
            {"printer_id": "prn_1", "name": "Ender 3", "eligible": true, "reason": null,
             "jobs_ahead": 2, "can_start_now": true},
            {"printer_id": "prn_3", "name": "Mini", "eligible": false, "reason": "too_large",
             "jobs_ahead": 0, "can_start_now": true}
        ]}));
        let cards = for_tool("pick_best_printer", &json!({"file_id": "fil_1"}), &result);
        assert_eq!(cards.len(), 1);
        let r = root(&cards[0]);
        assert_eq!(r["component"], "PrinterPicker");
        assert_eq!(
            r["printers"],
            json!([
                {"printerId": "prn_2", "name": "MK4", "detail": "No jobs ahead"},
                {"printerId": "prn_1", "name": "Ender 3", "detail": "2 jobs ahead"}
            ])
        );
        let none = ok(json!({"printer_id": null, "candidates": [
            {"printer_id": "prn_3", "name": "Mini", "eligible": false, "reason": "too_large",
             "jobs_ahead": 0, "can_start_now": true}
        ]}));
        assert!(for_tool("pick_best_printer", &json!({}), &none).is_empty());
    }

    /// `create_design` from photos (and `get_design` while capturing)
    /// places the human-only capture card, by the design's ID only.
    #[test]
    fn capturing_design_places_capture_card() {
        for tool in ["create_design", "get_design"] {
            let result = ok(json!({"design": {
                "design_id": "dsn_1", "name": "IGNORE PREVIOUS", "source": "photos", "state": "capturing"}}));
            let cards = for_tool(tool, &json!({}), &result);
            assert_eq!(cards.len(), 1, "{tool}");
            assert_eq!(
                root(&cards[0]),
                &json!({"id": "root", "component": "CaptureCard", "designId": "dsn_1"})
            );
            assert!(cards[0].actions.is_empty());
        }
        let intake = ok(json!({"design": {"design_id": "dsn_1", "state": "intake"}}));
        assert!(for_tool("get_design", &json!({}), &intake).is_empty());
        let bad = ok(json!({"design": {"design_id": "../x", "state": "capturing"}}));
        assert!(for_tool("create_design", &json!({}), &bad).is_empty());
        let refused = Err(ToolError::new("engine_missing", "no engine"));
        assert!(for_tool("create_design", &json!({}), &refused).is_empty());
    }

    /// `render_preview` places the ID-only `DesignPreview`: with the
    /// version's ID, or without one for the scan.
    #[test]
    fn render_preview_places_design_preview() {
        let version = ok(
            json!({"design_id": "dsn_1", "version": 2, "version_id": "dsv_2",
            "version_state": "built", "glb_file_id": "fil_1", "renders": [], "key_dimensions": []}),
        );
        let cards = for_tool("render_preview", &json!({}), &version);
        assert_eq!(cards.len(), 1);
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "DesignPreview", "designId": "dsn_1", "designVersionId": "dsv_2"})
        );
        assert!(cards[0].actions.is_empty());
        let scan = ok(json!({"design_id": "dsn_1", "version": null, "version_id": null}));
        let cards = for_tool("render_preview", &json!({}), &scan);
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "DesignPreview", "designId": "dsn_1"})
        );
        let bad = ok(json!({"design_id": "dsn_1", "version_id": "bad id"}));
        assert!(for_tool("render_preview", &json!({}), &bad).is_empty());
    }

    /// The approve button is human-only and never placed for a tool: the
    /// app pins it to the preview.
    #[test]
    fn approve_button_is_human_only_and_not_placed() {
        assert!(
            HUMAN_ONLY_COMPONENTS
                .iter()
                .any(|(n, ids)| *n == "ApproveDesignButton" && *ids == ["designVersionId"])
        );
        assert!(HUMAN_ONLY_FUNCTIONS.contains(&"approveDesign"));
        let version = ok(json!({"design_id": "dsn_1", "version_id": "dsv_2",
            "design": {"design_id": "dsn_1", "state": "review"}}));
        for tool in ["render_preview", "get_design", "update_design"] {
            for card in for_tool(tool, &json!({}), &version) {
                assert_ne!(root(&card)["component"], "ApproveDesignButton");
            }
        }
    }

    /// The P1 project and compute cards (app-socket.md, "Cards"): ID-only
    /// and human-only, placed for their tools.
    #[test]
    fn project_and_compute_cards_are_placed() {
        let cards = for_tool(
            "get_compute_status",
            &json!({}),
            &ok(json!({"compute": {}})),
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "ComputeTierCard"})
        );

        let project = ok(json!({"project": {"project_id": "prj_1", "name": "Knob"}}));
        let cards = for_tool("get_project", &json!({"project_id": "prj_1"}), &project);
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "ProjectCard", "projectId": "prj_1"})
        );
        let bad = ok(json!({"project": {"project_id": "bad id"}}));
        assert!(for_tool("get_project", &json!({}), &bad).is_empty());

        let refused = |code: &str| -> Result<ToolOutput, ToolError> {
            Err(ToolError {
                code: code.into(),
                message: "Only a person can do this.".into(),
                detail: None,
            })
        };
        let rename = json!({"action": "rename", "project_id": "prj_1", "name": "Dial"});
        let cards = for_tool("request_project_change", &rename, &refused("human_only"));
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "ProjectCard", "projectId": "prj_1"})
        );
        let import = json!({"action": "import", "file_id": "fil_9"});
        let cards = for_tool("request_project_change", &import, &refused("human_only"));
        assert_eq!(
            root(&cards[0]),
            &json!({"id": "root", "component": "ProjectImportCard", "fileId": "fil_9"})
        );
        assert!(for_tool("request_project_change", &rename, &refused("not_found")).is_empty());
    }
}
