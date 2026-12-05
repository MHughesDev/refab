//! Settings schema and resolver for Refab (ADR-0010, ADR-0018).
//!
//! The configuration model of `docs/specs/configuration.md` as typed fields:
//! - [`FIELDS`]: every field's key, owner (`user`, `agent_bounded`,
//!   `detected`, `system`, `local`), the layers that may set it and what it
//!   inherits; types and defaults are the typed views' ([`views`]);
//! - [`LayerStack::resolve`]: install → location → bridge → printer → job,
//!   the latest layer wins and an unset field inherits;
//! - [`apply_change`]: the ownership rule (no agent changes a user field:
//!   `settings_change_refused`), agent bounds, the auto-approve
//!   acknowledgment (ADR-0023) and the cross-field limits;
//! - [`profile`]: the detected settings a capabilities report writes, and
//!   the effective printer profile (person, then printer, then catalog);
//! - [`sync`]: the serde form of resolved views inside `config.sync`;
//! - [`schema`]: the JSON Schema export for the app (`just schema`).
//!
//! Pure: no I/O, no clock (the caller passes `now`), no async. The server
//! policy (`refab-policy`) and the bridge gate (`refab-gate`) both use it.

pub mod change;
pub mod error;
pub mod fields;
pub mod grant;
pub mod layer;
pub mod owner;
pub mod profile;
pub mod schema;
pub mod sync;
pub mod values;
pub mod views;

#[cfg(test)]
mod tests;

pub use change::{APPROVAL_MODE_KEY, Applied, BED_CLEAR_ACK_KEY, Write, apply_change};
pub use error::{Refusal, RefusalReason};
pub use fields::{
    FIELDS, FieldSpec, POLICY_RELIED_SETUP_KEYS, agent_may_write, class_of, field, local_fields,
};
pub use grant::{
    ACCESS_KEY, AgentAccess, AgentGrant, GRANT_FIELDS, GrantScope, IGNORED_GRANT_FIELDS,
    effective_scopes,
};
pub use layer::{Layer, LayerStack, Resolved, StackError};
pub use owner::{Actor, AgentBounds, Class, Owner, Scope, View};
pub use profile::{EffectiveProfile, Source, Sourced, capability_writes};
pub use values::*;
pub use views::{
    ACK_LIFETIME_S, AutoApprove, DEFAULT_MAX_JOBS_PER_DAY, LocalPrinterSettings, MACRO_NAME_MAX,
    MAX_ALLOWED_MACROS, MAX_JOBS_PER_DAY, ResolvedBridge, ResolvedInstall, ResolvedJob,
    ResolvedLocation, ResolvedPrinter, SettingsView, ack_current, valid_macro_name,
};
