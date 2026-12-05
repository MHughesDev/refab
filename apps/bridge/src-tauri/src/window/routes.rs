//! The server routes the window may reach through the `api` command, and
//! nothing else (`desktop-app.md`, "How the window reaches the server").
//! Every route is one the server already has and a spec names
//! ([`Route::spec`]); a test reads each spec and fails on a route it does not
//! list. A route that acts needs the press behind it
//! ([`Access::Press`]); a read does not.
//!
//! Stop Printer is not here: the window's Stop is the tray's own
//! `stop_printer` command, which reaches the bridge's gate directly and works
//! with the server down (safety-policy.md, "Human-only actions").

/// What a route needs from the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A read: no press needed. May carry a query.
    Read,
    /// It acts (a human-only action, or a person's control): only with the
    /// press of its own control ([`super::activation`]).
    Press,
}

/// One route the window may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    /// `GET`, `POST`, `PATCH`, `PUT`, `DELETE`.
    pub method: &'static str,
    /// The path; `{name}` matches one ID segment.
    pub pattern: &'static str,
    /// What it needs.
    pub access: Access,
    /// The server marks it human-only (an agent gets `403 human_only`).
    pub human_only: bool,
    /// The spec file under `docs/specs/` and the text in it that lists the
    /// route.
    pub spec: (&'static str, &'static str),
}

const fn read(pattern: &'static str, spec: (&'static str, &'static str)) -> Route {
    Route {
        method: "GET",
        pattern,
        access: Access::Read,
        human_only: false,
        spec,
    }
}

const fn act(
    method: &'static str,
    pattern: &'static str,
    human_only: bool,
    spec: (&'static str, &'static str),
) -> Route {
    Route {
        method,
        pattern,
        access: Access::Press,
        human_only,
        spec,
    }
}

const PRINTERS: &str = "printers-api.md";
const JOBS: &str = "jobs-api.md";
const DESKTOP: &str = "desktop-app.md";
const SOCKET: &str = "app-socket.md";
const PROJECTS: &str = "projects.md";
const REMOTE: &str = "remote-link.md";

/// Every route the window reaches.
pub const ROUTES: &[Route] = &[
    // Reads.
    read("/v1/printers", (PRINTERS, "`GET /v1/printers`")),
    read(
        "/v1/printers/{printer_id}",
        (PRINTERS, "`GET /v1/printers/{printer_id}`"),
    ),
    read(
        "/v1/printers/{printer_id}/profile",
        (PRINTERS, "`GET /v1/printers/{printer_id}/profile`"),
    ),
    read("/v1/devices", (PRINTERS, "`GET /v1/devices`")),
    read(
        "/v1/settings/printer/{printer_id}",
        (PRINTERS, "`GET /v1/settings/{scope}/{id}`"),
    ),
    read(
        "/v1/settings/install",
        (PRINTERS, "`GET /v1/settings/install`"),
    ),
    read("/v1/jobs", (JOBS, "`GET /v1/jobs?")),
    read("/v1/jobs/{job_id}", (JOBS, "`GET /v1/jobs/{job_id}`")),
    read(
        "/v1/approvals/{approval_request_id}",
        (JOBS, "`GET /v1/approvals/{approval_request_id}`"),
    ),
    read("/v1/kill-switch", (JOBS, "`GET /v1/kill-switch`")),
    // Reach from anywhere's status line (R-03; tray only on the server). The
    // switch itself is the tray's own `set_remote_link`, never a route here.
    read(
        "/v1/remote-link",
        (REMOTE, "`GET /v1/remote-link` (tray only)"),
    ),
    // Settings › Printers: `Add printers when they are found` (W-09,
    // renamed in W-11; tray only on the server).
    read(
        "/v1/printers/auto-add",
        (DESKTOP, "`GET /v1/printers/auto-add`"),
    ),
    // Settings › Data and Updates (W-11): the daily back-up and
    // `bridge.auto_update` (tray only on the server).
    read("/v1/upkeep", (DESKTOP, "`GET /v1/upkeep`")),
    read("/v1/notifications", (JOBS, "`GET /v1/notifications?")),
    read("/v1/activity", (DESKTOP, "`GET /v1/activity?limit=`")),
    // The Assistant page (W-06): its status and the conversation so far.
    read(
        "/v1/assistant",
        (SOCKET, "`GET /v1/assistant` (a person only)"),
    ),
    // Phones & agents › Agent access (W-10; ADR-0059): a person's own
    // route on the server (an agent gets `403 human_only`); the change is
    // the press of its own option.
    read("/v1/agents/access", (DESKTOP, "`GET /v1/agents/access`")),
    act(
        "PUT",
        "/v1/agents/access",
        true,
        (DESKTOP, "`PUT /v1/agents/access`"),
    ),
    read(
        "/v1/assistant/conversation",
        (SOCKET, "`GET /v1/assistant/conversation?limit=N`"),
    ),
    // A design the Assistant's cards show (W-06).
    read(
        "/v1/designs/{design_id}",
        (JOBS, "`GET /v1/designs/{design_id}`"),
    ),
    read(
        "/v1/design-versions/{version_id}",
        (JOBS, "`GET /v1/design-versions/{version_id}`"),
    ),
    // The project, uploaded file and scan tier cards (W-06, after P1-17).
    read(
        "/v1/projects/{project_id}",
        (PROJECTS, "`GET /v1/projects/{project_id}`"),
    ),
    read("/v1/files/{file_id}", (SOCKET, "`GET /v1/files/{file_id}`")),
    read("/v1/compute", (JOBS, "`GET /v1/compute`")),
    // Settings › Slicer (G-01): what was found. Choosing a program is the
    // tray's `choose_slicer`, never this gateway.
    read("/v1/slicer", (JOBS, "`GET /v1/slicer`")),
    // Printers (human-only).
    act(
        "POST",
        "/v1/printers/scan",
        true,
        (PRINTERS, "`POST /v1/printers/scan`"),
    ),
    act(
        "POST",
        "/v1/printers",
        true,
        (PRINTERS, "`POST /v1/printers`"),
    ),
    // `Enter its address` (M2-04): the bridge identifies it, read-only.
    act(
        "POST",
        "/v1/printers/probe",
        true,
        (PRINTERS, "`POST /v1/printers/probe`"),
    ),
    act(
        "DELETE",
        "/v1/printers/{printer_id}",
        true,
        (PRINTERS, "`DELETE /v1/printers/{printer_id}`"),
    ),
    // Rename (G-01).
    act(
        "PATCH",
        "/v1/printers/{printer_id}",
        true,
        (PRINTERS, "`PATCH /v1/printers/{printer_id}`"),
    ),
    act(
        "PUT",
        "/v1/printers/auto-add",
        true,
        (DESKTOP, "`PUT /v1/printers/auto-add`"),
    ),
    // Settings › Slicer's `Find again` (G-01).
    act(
        "POST",
        "/v1/slicer/find",
        true,
        (JOBS, "`POST /v1/slicer/find`"),
    ),
    act(
        "PATCH",
        "/v1/settings/printer/{printer_id}",
        true,
        (PRINTERS, "`PATCH /v1/settings/{scope}/{id}`"),
    ),
    // Jobs (human-only, and pause: a person's control).
    act(
        "POST",
        "/v1/jobs/{job_id}/approve",
        true,
        (JOBS, "`POST /v1/jobs/{job_id}/approve`"),
    ),
    act(
        "POST",
        "/v1/jobs/{job_id}/deny",
        true,
        (JOBS, "`POST /v1/jobs/{job_id}/deny`"),
    ),
    act(
        "POST",
        "/v1/jobs/{job_id}/bed-clear",
        true,
        (JOBS, "`POST /v1/jobs/{job_id}/bed-clear`"),
    ),
    act(
        "POST",
        "/v1/jobs/{job_id}/cancel",
        true,
        (JOBS, "`POST /v1/jobs/{job_id}/cancel`"),
    ),
    act(
        "POST",
        "/v1/jobs/{job_id}/resume",
        true,
        (JOBS, "`POST /v1/jobs/{job_id}/resume`"),
    ),
    act(
        "POST",
        "/v1/jobs/{job_id}/pause",
        false,
        (JOBS, "`POST /v1/jobs/{job_id}/pause`"),
    ),
    // The printer's manual controls (a person's).
    act(
        "POST",
        "/v1/printers/{printer_id}/temperature",
        false,
        (JOBS, "`POST /v1/printers/{printer_id}/temperature`"),
    ),
    act(
        "POST",
        "/v1/printers/{printer_id}/home",
        false,
        (JOBS, "`POST /v1/printers/{printer_id}/home`"),
    ),
    // Projects (P1-16; projects.md "HTTP API"). Reads take `view`; the
    // changes are the person's own routes (an agent gets `403 human_only`),
    // each with its own press, except adding a note, which an agent may do.
    // Export and a file's bytes do not go through here: they are the
    // `export_project` and `project_file` commands (`super::projects`).
    read(
        "/v1/projects",
        (PROJECTS, "`GET /v1/projects?status=&limit=`"),
    ),
    read(
        "/v1/projects/{project_id}",
        (PROJECTS, "`GET /v1/projects/{project_id}`"),
    ),
    read(
        "/v1/projects/{project_id}/files",
        (PROJECTS, "`GET /v1/projects/{project_id}/files?role=`"),
    ),
    // Approving a design version for printing (human-only; W-06's card).
    act(
        "POST",
        "/v1/design-versions/{version_id}/approve",
        true,
        (JOBS, "`POST /v1/design-versions/{version_id}/approve`"),
    ),
    // The project cards (a person's routes: an agent gets `403 human_only`).
    act(
        "PATCH",
        "/v1/projects/{project_id}",
        true,
        (PROJECTS, "`PATCH /v1/projects/{project_id}`"),
    ),
    act(
        "DELETE",
        "/v1/projects/{project_id}",
        true,
        (PROJECTS, "`DELETE /v1/projects/{project_id}`"),
    ),
    act(
        "POST",
        "/v1/projects/{project_id}/notes",
        false,
        (PROJECTS, "`POST /v1/projects/{project_id}/notes`"),
    ),
    act(
        "PATCH",
        "/v1/projects/{project_id}/notes/{note_id}",
        true,
        (
            PROJECTS,
            "`PATCH /v1/projects/{project_id}/notes/{note_id}`",
        ),
    ),
    act(
        "DELETE",
        "/v1/projects/{project_id}/notes/{note_id}",
        true,
        (
            PROJECTS,
            "`DELETE /v1/projects/{project_id}/notes/{note_id}`",
        ),
    ),
    act(
        "POST",
        "/v1/projects/import",
        true,
        (PROJECTS, "`POST /v1/projects/import`"),
    ),
    // The scan tier card's pin and Detect again (a person's routes).
    act(
        "PUT",
        "/v1/compute/pin",
        true,
        (JOBS, "`PUT /v1/compute/pin`"),
    ),
    act(
        "POST",
        "/v1/compute/detect",
        true,
        (JOBS, "`POST /v1/compute/detect`"),
    ),
    // Settings › Assistant (W-04; ADR-0038): the models an address offers,
    // Save and Check connection (a person's, each a press). Which keys are
    // set comes from `GET /v1/assistant`; the keys themselves never come
    // through here: they go through `set_model_api_key`,
    // `set_openai_compatible_api_key` and `remove_model_api_key`.
    read(
        "/v1/assistant/models",
        (SOCKET, "`GET /v1/assistant/models`"),
    ),
    act(
        "PATCH",
        "/v1/assistant/settings",
        true,
        (SOCKET, "`PATCH /v1/assistant/settings`"),
    ),
    act(
        "POST",
        "/v1/assistant/check",
        true,
        (SOCKET, "`POST /v1/assistant/check`"),
    ),
    // A settings proposal the Assistant made (M1-26, M1-32): the window's
    // SettingsCard reads it by its ID and the person's `Not now` dismisses it.
    read(
        "/v1/settings/proposals/{proposal_id}",
        (PRINTERS, "`GET /v1/settings/proposals/{proposal_id}`"),
    ),
    act(
        "POST",
        "/v1/settings/proposals/{proposal_id}/dismiss",
        true,
        (
            PRINTERS,
            "`POST /v1/settings/proposals/{proposal_id}/dismiss`",
        ),
    ),
    // The kill switch (human-only).
    act(
        "POST",
        "/v1/kill-switch",
        true,
        (JOBS, "`POST /v1/kill-switch`"),
    ),
    act(
        "POST",
        "/v1/kill-switch/release",
        true,
        (JOBS, "`POST /v1/kill-switch/release`"),
    ),
];

/// One ID in a path: letters, digits, `_` and `-`, 1–80 characters.
fn id_segment(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn matches(pattern: &str, path: &str) -> bool {
    let mut want = pattern.split('/');
    let mut got = path.split('/');
    loop {
        match (want.next(), got.next()) {
            (None, None) => return true,
            (Some(w), Some(g)) if w.starts_with('{') && w.ends_with('}') => {
                if !id_segment(g) {
                    return false;
                }
            }
            (Some(w), Some(g)) if w == g => {}
            _ => return false,
        }
    }
}

/// A query the window may send with a read: `name=value` pairs of plain
/// characters (IDs, numbers, `true`), at most 200 characters.
fn plain_query(q: &str) -> bool {
    q.len() <= 200
        && q.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'=' | b'&' | b'.'))
}

/// The route for `method` and `path_and_query`, if the window may call it.
pub fn find(method: &str, path_and_query: &str) -> Option<&'static Route> {
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_and_query, None),
    };
    if !path.starts_with("/v1/") {
        return None;
    }
    let route = ROUTES
        .iter()
        .find(|r| r.method == method && matches(r.pattern, path))?;
    match query {
        None => Some(route),
        Some(q) if route.access == Access::Read && plain_query(q) => Some(route),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_routes_match_with_their_ids() {
        let r = find("GET", "/v1/printers/prn_01JD7X8K3M5N6P7Q8R9S0T1V2W/profile").unwrap();
        assert_eq!(r.access, Access::Read);
        let r = find("POST", "/v1/jobs/job_01JD7X8K3M5N6P7Q8R9S0T1V2W/approve").unwrap();
        assert_eq!(r.access, Access::Press);
        assert!(r.human_only);
        assert!(find("GET", "/v1/jobs?printer_id=prn_1&active_only=true&limit=50").is_some());
        assert!(find("GET", "/v1/notifications?after=evt_01JD").is_some());
    }

    #[test]
    fn anything_else_is_not_found() {
        for (m, p) in [
            ("GET", "/v1/secrets"),
            ("PUT", "/v1/secrets/model-api-key"),
            ("POST", "/v1/grants"),
            ("POST", "/v1/printers/prn_1/stop"),
            ("GET", "/devices/pair"),
            ("GET", "/healthz"),
            ("GET", "/v1/printers/../secrets"),
            ("GET", "/v1/printers/a%2Fb"),
            ("GET", "/v1/printers/"),
            ("GET", "/v1/printers//profile"),
            ("PATCH", "/v1/settings/install"),
            ("PATCH", "/v1/settings/bridge/dev_1"),
            ("POST", "/v1/jobs"),
            ("POST", "/v1/jobs/job_1/request-print"),
            ("GET", "/v1/jobs?x=<script>"),
            ("POST", "/v1/kill-switch?force=1"),
            // Projects: export and rebuild are not the gateway's; a file's
            // bytes are the `project_file` command. (Import by `{file_id}`,
            // W-06's card, is a pressed route; the page's file import is the
            // `import_project` command.)
            ("GET", "/v1/projects/prj_1/export"),
            ("POST", "/v1/projects/rebuild"),
            ("GET", "/v1/files/fil_1/content"),
            ("PATCH", "/v1/projects/prj_1?name=x"),
            ("POST", "/v1/designs/dsn_1/photos"),
            // The web view never names a program: choosing one is the
            // tray's `choose_slicer` (G-01).
            ("PUT", "/v1/slicer"),
            ("get", "/v1/printers"),
            ("GET", "http://example.com/v1/printers"),
        ] {
            assert!(find(m, p).is_none(), "{m} {p}");
        }
    }

    #[test]
    fn every_write_needs_a_press_and_every_read_is_a_get() {
        for r in ROUTES {
            assert_eq!(r.method == "GET", r.access == Access::Read, "{}", r.pattern);
            assert!(!r.human_only || r.access == Access::Press, "{}", r.pattern);
        }
    }
}
