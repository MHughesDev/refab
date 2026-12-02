//! The one tool layer (ADR-0012, ADR-0021, mcp-tools spec): every agent
//! tool defined once, read by both adapters (the Refab Assistant now, the
//! MCP server in M3), so they can never differ.
//!
//! **Interface first.** The orchestrator fixed these types and signatures so
//! work packages M1-13 (which owns this module and fills it in) and M1-14
//! (the Assistant, which only reads [`registry`] and calls [`call`]) can be
//! built at the same time. Changing or removing anything here needs the
//! orchestrator. Until M1-13 lands, the registry is empty and every call
//! answers `unknown_tool`.
//!
//! [`call`] loads the agent's grant afresh on every call, so a revoked
//! grant or the kill switch takes effect at once, and checks the scope, the
//! printer allow-list and the kill switch before the tool's one service
//! call. No tool can approve, confirm a bed is clear, read or write a
//! secret, or change a safety or permission setting.

use refab_config::GrantScope;
use refab_protocol::AgentId;
use serde::Serialize;
use serde_json::Value;

use crate::state::AppState;

/// One tool, as both adapters present it to a model or an MCP client.
#[derive(Clone, Debug, Serialize)]
pub struct ToolDef {
    /// The tool's name, e.g. `list_printers` (mcp-tools spec, Tools).
    pub name: &'static str,
    /// What it does, for the model.
    pub description: &'static str,
    /// The scope an agent's grant needs.
    pub scope: GrantScope,
    /// JSON Schema of the input object.
    pub input_schema: Value,
    /// JSON Schema of [`ToolOutput::result`].
    pub output_schema: Value,
}

/// A tool's answer: structured, plus a short summary for people (mcp-tools
/// spec, Behavior).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolOutput {
    /// Matches the tool's `output_schema`.
    pub result: Value,
    /// One or two plain sentences.
    pub summary: String,
}

/// Why a call did not run, or did not succeed. Adapters show `code` and
/// `message` to the agent; they never decide anything from them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolError {
    /// Machine-readable: `unknown_tool`, `bad_input`, `grant_revoked`,
    /// `scope_missing`, `printer_not_allowed`, `suspended_by_kill_switch`,
    /// `settings_change_refused`, `not_found`, `unavailable`, `internal`, or
    /// a policy reason code.
    pub code: String,
    /// For the agent and the person reading the log.
    pub message: String,
    /// Extra structured detail (e.g. where the setting lives in the app or
    /// the tray, for `settings_change_refused`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl ToolError {
    /// An error with no detail.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        ToolError {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }
}

/// Every tool served in this version, in a fixed order.
pub fn registry() -> &'static [ToolDef] {
    &[]
}

/// Run tool `name` for `agent`, which acts under its own grant (the
/// Assistant under the install's Assistant grant). Every call, allowed or
/// not, is written to the activity log with the agent as the actor.
pub async fn call(
    app: &AppState,
    agent: &AgentId,
    name: &str,
    input: Value,
) -> Result<ToolOutput, ToolError> {
    let _ = (app, agent, input);
    Err(ToolError::new(
        "unknown_tool",
        format!("no tool named {name} (the tool layer is work package M1-13)"),
    ))
}
