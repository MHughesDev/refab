//! Layer-1 server policy checks for Refab (ADR-0005, ADR-0018, ADR-0028).
//!
//! Pure: this crate does no I/O and reads no clock. Every check is a function
//! of its inputs, and the caller passes the current time in as `now`.
//!
//! [`decide`] runs the checks of `docs/specs/safety-policy.md`, "Server policy
//! (layer 1)", in order, for every tool call and every human action, and
//! returns `allow`, `needs_human` or `refuse` with a reason naming the limit:
//! 1. authenticated actor: a person (the tray, or a paired phone that has
//!    not been removed) or an agent grant that is not revoked; there are no
//!    accounts (ADR-0028);
//! 2. scopes: the effective scopes of the install's one access level,
//!    `agents.access` (ADR-0059; the kill switch leaves `view`); human-only
//!    actions, raw G-code among them, are refused to every agent, and
//!    tray-only ones to a paired phone; a person holds every scope;
//! 3. printer: the printer exists on this install (every agent reaches
//!    every printer, ADR-0059);
//! 4. schedule: the printer is enabled and in a state for the action, and
//!    the schedule and quiet hours allow a start now;
//! 5. fit: the action is allowed on the printer, within its caps, and a job
//!    fits it;
//! 6. approval mode: a start needs a person under `always_ask` or outside
//!    any auto-approve limit; a resume after a fault always needs a person.
//!
//! The Refab Assistant and outside MCP agents are the same [`Actor::Agent`]:
//! nothing here knows which one is asking (ADR-0021). Settings and grant
//! changes go through [`decide_settings_change`] and [`decide_grant_change`],
//! which use `refab-config`'s ownership rules; [`plan_kill_switch`] works out
//! what the kill switch changes.

pub mod action;
pub mod decision;
pub mod engine;
pub mod facts;
pub mod kill_switch;
pub mod reason;
pub mod settings;

#[cfg(test)]
mod tests;

pub use action::{Action, ActionClass, HumanApproval, HumanOnlyAction, JobFacts, StartRequest};
pub use decision::{ActorRef, Check, Decision, DecisionRecord, Grounds, Outcome};
pub use engine::{
    NOZZLE_TOLERANCE_MM, confirm_setup_values, decide, decide_with_setup_marks, effective_scopes,
    nozzles_match, printer_build_volume, printer_nozzle_mm,
};
pub use facts::{Actor, InstallFacts, PrinterFacts, PrinterRef, Request, Via};
pub use kill_switch::{KillSwitchPlan, KillSwitchRequest, auto_approve_off, plan_kill_switch};
pub use reason::{Reason, UnknownFact};
pub use settings::{
    ChangeDecision, SettingsLink, SettingsRequest, agent_class_refusal, decide_grant_change,
    decide_settings_change,
};
