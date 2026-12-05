//! Who is making a request (ADR-0028): a person or an agent.
//!
//! There are no accounts and no users. A **person** is someone at the PC
//! using the tray app, or someone holding a paired phone. An **agent** acts
//! under an agent grant created in the tray (scopes, printer allow-list,
//! revocation). Human-only actions accept only a person (ADR-0022).
//!
//! How a credential becomes an [`Identity`] is behind [`CredentialVerifier`]
//! (phone pairing, tray and agent tokens are package M1-16's `auth`). This
//! module only defines the boundary; [`NoVerifier`] refuses everything until
//! a real verifier is installed.

use std::net::SocketAddr;

use async_trait::async_trait;
use refab_config::{Actor, GrantScope};
use refab_protocol::{AgentId, PrinterId, UserId};

/// How a person reached the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonVia {
    /// The tray app on the PC.
    Tray,
    /// A paired phone, by its pairing ID.
    Phone(String),
}

impl PersonVia {
    /// The actor ID recorded in the activity log and settings versions:
    /// `tray` or `phone:<id>`.
    pub fn actor_id(&self) -> String {
        match self {
            PersonVia::Tray => "tray".into(),
            PersonVia::Phone(id) => format!("phone:{id}"),
        }
    }
}

/// A person: at the PC, or with a paired phone.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    via: PersonVia,
    person_id: UserId,
}

impl Person {
    /// A person reaching the server `via` the tray or a phone. `person_id`
    /// is the install's person ID (`install::Install::person_id`).
    pub fn new(via: PersonVia, person_id: UserId) -> Self {
        Person { via, person_id }
    }

    /// Tray or phone.
    pub fn via(&self) -> &PersonVia {
        &self.via
    }

    /// The ID refab-config's settings rules name this person by.
    pub fn person_id(&self) -> &UserId {
        &self.person_id
    }

    /// The settings actor.
    pub fn actor(&self) -> Actor {
        Actor::User(self.person_id.clone())
    }
}

/// Which kind of agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentKind {
    /// The in-app Refab Assistant.
    Assistant,
    /// An outside MCP client on the PC.
    Mcp,
}

/// An agent acting under its grant.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPrincipal {
    agent: AgentId,
    kind: AgentKind,
    scopes: Vec<GrantScope>,
    printers: Option<Vec<PrinterId>>,
}

impl AgentPrincipal {
    /// An agent acting under grant `agent` with these effective scopes.
    pub fn new(
        agent: AgentId,
        kind: AgentKind,
        scopes: Vec<GrantScope>,
        printers: Option<Vec<PrinterId>>,
    ) -> Self {
        AgentPrincipal {
            agent,
            kind,
            scopes,
            printers,
        }
    }

    /// The grant.
    pub fn agent_id(&self) -> &AgentId {
        &self.agent
    }

    /// Assistant or MCP client.
    pub fn kind(&self) -> AgentKind {
        self.kind
    }

    /// Does the grant hold this scope (after revocation and suspension)?
    pub fn has_scope(&self, scope: GrantScope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Does the grant reach this printer?
    pub fn allows_printer(&self, printer: &PrinterId) -> bool {
        self.printers.as_ref().is_none_or(|p| p.contains(printer))
    }

    /// The settings actor for this agent.
    pub fn actor(&self) -> Actor {
        Actor::Agent(self.agent.clone())
    }
}

/// A person or an agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Principal {
    /// A person (tray or paired phone).
    Person(Person),
    /// An agent under its grant.
    Agent(AgentPrincipal),
}

impl Principal {
    /// The settings actor.
    pub fn actor(&self) -> Actor {
        match self {
            Principal::Person(p) => p.actor(),
            Principal::Agent(a) => a.actor(),
        }
    }

    /// May this principal act with `scope`? A person always may; an agent
    /// needs the scope in its grant.
    pub fn may(&self, scope: GrantScope) -> bool {
        match self {
            Principal::Person(_) => true,
            Principal::Agent(a) => a.has_scope(scope),
        }
    }

    /// May this principal reach `printer`?
    pub fn reaches(&self, printer: &PrinterId) -> bool {
        match self {
            Principal::Person(_) => true,
            Principal::Agent(a) => a.allows_printer(printer),
        }
    }
}

/// What a verified credential says about its holder. The server turns an
/// agent identity into an [`AgentPrincipal`] by loading the grant (so a
/// revoked grant stops working at once).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Identity {
    /// The tray app on the PC.
    Tray,
    /// A paired phone.
    Phone {
        /// Its pairing ID.
        phone_id: String,
    },
    /// An agent's grant token.
    Agent {
        /// The grant.
        agent_id: AgentId,
    },
}

/// A credential as presented with a request.
#[derive(Clone, Copy, Debug)]
pub struct Presented<'a> {
    /// The bearer token (`Authorization: Bearer …`). Never log it.
    pub bearer: &'a str,
    /// The peer address, when the listener knows it (loopback or the LAN).
    pub peer: Option<SocketAddr>,
}

/// Why a credential was not accepted. Messages never hold the credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// No credential was presented.
    Missing,
    /// The credential has expired.
    Expired,
    /// The credential is not valid (unknown, revoked, malformed, or not
    /// accepted from this peer).
    Invalid(&'static str),
    /// The verifier could not check it right now.
    Unavailable,
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthError::Missing => f.write_str("no credential"),
            AuthError::Expired => f.write_str("the credential has expired"),
            AuthError::Invalid(why) => write!(f, "invalid credential: {why}"),
            AuthError::Unavailable => f.write_str("the credential could not be checked"),
        }
    }
}

impl std::error::Error for AuthError {}

/// Turns a presented credential into an [`Identity`] (package M1-16
/// implements it for the tray, paired phones and agent tokens).
#[async_trait]
pub trait CredentialVerifier: Send + Sync + 'static {
    /// Verify `credential`.
    async fn verify(&self, credential: Presented<'_>) -> Result<Identity, AuthError>;
}

/// Accepts nothing: the default until a verifier is installed, so an
/// unpaired client gets nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoVerifier;

#[async_trait]
impl CredentialVerifier for NoVerifier {
    async fn verify(&self, _credential: Presented<'_>) -> Result<Identity, AuthError> {
        Err(AuthError::Invalid("no credential verifier is installed"))
    }
}
