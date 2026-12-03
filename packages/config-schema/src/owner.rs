//! Layers, owners and actors (configuration spec, ADR-0010, ADR-0023).

use refab_protocol::{AgentId, UserId};
use serde::Serialize;

/// A settings layer, in resolver order: later layers win.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The install: settings for the whole install (ADR-0028).
    Install,
    /// A location (optional).
    Location,
    /// A bridge (control device).
    Bridge,
    /// A printer.
    Printer,
    /// A print job.
    Job,
}

impl Scope {
    /// Every scope, in resolver order.
    pub const ALL: [Scope; 5] = [
        Scope::Install,
        Scope::Location,
        Scope::Bridge,
        Scope::Printer,
        Scope::Job,
    ];
}

/// The resolved view a field belongs to. A view is one typed object
/// (`views.rs`); a field's key is the view's prefix plus its path in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// [`crate::ResolvedInstall`].
    Install,
    /// [`crate::ResolvedLocation`].
    Location,
    /// [`crate::ResolvedBridge`]: the `bridge` object of `config.sync`.
    Bridge,
    /// [`crate::ResolvedPrinter`]: a printer's `settings` in `config.sync`.
    Printer,
    /// [`crate::ResolvedJob`].
    Job,
    /// [`crate::LocalPrinterSettings`]: on the bridge only, never synced.
    Local,
}

impl View {
    /// The prefix of every key in this view.
    pub fn prefix(self) -> &'static str {
        match self {
            View::Location => "location.",
            View::Bridge => "bridge.",
            View::Job => "job.",
            View::Install | View::Printer | View::Local => "",
        }
    }
}

/// Bounds within which an agent may write an `agent_bounded` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentBounds {
    /// Any value the field's type and range accept (job fields: the policy
    /// checks the job against the printer).
    AnyValid,
    /// Every number the agent changes lies within the user-owned range
    /// stored in the field `range_key` (an [`crate::MmRange`]).
    UserRange {
        /// Key of the range field.
        range_key: &'static str,
    },
}

/// Who may change a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "owner", rename_all = "snake_case")]
pub enum Owner {
    /// Only the user, through human-only UI (every safety and permission field).
    User,
    /// The user, or an agent within bounds.
    AgentBounded {
        /// The agent's bounds.
        bounds: AgentBounds,
    },
    /// Reported by the printer or the bridge; read-only to people and agents.
    Detected,
    /// Managed by Refab itself (the server or the bridge).
    System,
    /// Set only in the tray on the PC and stored by the bridge core; never
    /// in a server layer.
    Local,
    /// A printer's set-up fact (ADR-0037): the user, or an agent through
    /// `update_printer_setup` only. Only a [`Class::Setup`] field has it.
    Assistant,
}

impl Owner {
    /// The owner's name as the spec writes it.
    pub fn name(self) -> &'static str {
        match self {
            Owner::User => "user",
            Owner::AgentBounded { .. } => "agent_bounded",
            Owner::Detected => "detected",
            Owner::System => "system",
            Owner::Local => "local",
            Owner::Assistant => "assistant",
        }
    }

    /// May an agent ever write a field with this owner (within its class)?
    pub fn agent_may_write(self) -> bool {
        matches!(self, Owner::AgentBounded { .. } | Owner::Assistant)
    }
}

/// A field's class (ADR-0037; configuration spec, "Classes: set-up and
/// safety"): the ceiling on who may ever write it. Only a `setup` field may
/// be agent-writable (`assistant` or `agent_bounded`); a `safety` field is
/// written only by a person, the bridge, detection or Refab itself. A key
/// that is not a field is treated as `safety` ([`crate::class_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// What the printer is and what is on it, and preferences that decide
    /// nothing about safety.
    Setup,
    /// Safety, permission, anything that picks a program, a path or an
    /// address, and every limit on agents.
    Safety,
}

impl Class {
    /// The class's name as the spec writes it.
    pub fn name(self) -> &'static str {
        match self {
            Class::Setup => "setup",
            Class::Safety => "safety",
        }
    }
}

/// Who is making a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    /// A person, through human-only UI: the tray on the PC or the app on a
    /// paired phone. The ID is the person's `usr_…` (the tray's fixed ID, or
    /// the phone's own).
    User(UserId),
    /// An agent, the Refab Assistant included.
    Agent(AgentId),
    /// A report from the bridge or the printer.
    Detection,
    /// Refab itself (the server or the bridge).
    System,
    /// The bridge tray UI on the PC (bridge-local fields only).
    LocalTray,
}

impl Actor {
    /// May this actor write a field with this owner (before bounds)?
    pub fn may_write(&self, owner: Owner) -> bool {
        matches!(
            (owner, self),
            (Owner::User, Actor::User(_))
                | (Owner::AgentBounded { .. }, Actor::User(_) | Actor::Agent(_))
                | (Owner::Assistant, Actor::User(_) | Actor::Agent(_))
                | (Owner::Detected, Actor::Detection)
                | (Owner::System, Actor::System)
                | (Owner::Local, Actor::LocalTray)
        )
    }

    /// A short name for refusals and logs.
    pub fn kind(&self) -> &'static str {
        match self {
            Actor::User(_) => "user",
            Actor::Agent(_) => "agent",
            Actor::Detection => "detection",
            Actor::System => "system",
            Actor::LocalTray => "local_tray",
        }
    }
}
