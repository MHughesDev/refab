//! Who is calling (ADR-0008, ADR-0021).
//!
//! Every request carries a bearer token, checked by a [`TokenVerifier`]. The
//! one built here is [`oidc::OidcVerifier`]: OIDC access tokens from the
//! issuer in `OIDC_ISSUER_URL` (in the cloud, the managed identity provider;
//! in development, the compose `auth` service). Another verifier, such as a
//! server's own issuer signing with a key it holds, plugs in behind the same
//! trait. Whatever the issuer, a token is one of two credentials
//! ([`credential::classify`]):
//! - a **human session**: the person's own sign-in in the app or on
//!   refab.ai. It carries a session ID (`sid`) and none of the OAuth
//!   delegation claims (`client_id`, `scope`/`scp`, `act`);
//! - an **agent token**: an OAuth access token issued to an agent's client
//!   (an MCP connector, or the Refab Assistant's client), recognised by its
//!   `client_id`. It acts under that client's agent grant on the user's
//!   account.
//!
//! Anything else is refused. Human-only actions take a [`HumanUser`], which
//! only a human session produces, so no agent credential can reach them.

pub mod credential;
pub mod oidc;

use async_trait::async_trait;
use refab_config::{Actor, GrantScope};

pub use credential::{AuthError, Credential};

/// Checks a bearer token and says what credential it is. Implementations:
/// [`oidc::OidcVerifier`] (an OIDC issuer's JWKS, or a fixed key set).
#[async_trait]
pub trait TokenVerifier: Send + Sync + 'static {
    /// Verify `token` (signature, issuer, audience, expiry) and classify it.
    async fn verify(&self, token: &str) -> Result<Credential, AuthError>;
}
use refab_protocol::{AccountId, AgentId, PrinterId, UserId};

/// The OAuth client ID of the Refab Assistant's grant. The Assistant runs in
/// process (ADR-0021); a token naming this client is still an agent token.
pub const ASSISTANT_CLIENT_ID: &str = "refab-assistant";

/// A person, signed in through their own session. Only the HTTP layer's
/// authentication makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanUser {
    account: AccountId,
    user: UserId,
}

impl HumanUser {
    pub(crate) fn new(account: AccountId, user: UserId) -> Self {
        HumanUser { account, user }
    }

    /// The account.
    pub fn account_id(&self) -> &AccountId {
        &self.account
    }

    /// The user.
    pub fn user_id(&self) -> &UserId {
        &self.user
    }

    /// The settings actor for this person.
    pub fn actor(&self) -> Actor {
        Actor::User(self.user.clone())
    }
}

/// Which kind of agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentKind {
    /// The in-app Refab Assistant.
    Assistant,
    /// An outside MCP client.
    Mcp,
}

/// An agent acting under its grant.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPrincipal {
    account: AccountId,
    agent: AgentId,
    kind: AgentKind,
    scopes: Vec<GrantScope>,
    printers: Option<Vec<PrinterId>>,
}

impl AgentPrincipal {
    /// An agent acting under grant `agent` with these effective scopes.
    pub fn new(
        account: AccountId,
        agent: AgentId,
        kind: AgentKind,
        scopes: Vec<GrantScope>,
        printers: Option<Vec<PrinterId>>,
    ) -> Self {
        AgentPrincipal {
            account,
            agent,
            kind,
            scopes,
            printers,
        }
    }

    /// The account.
    pub fn account_id(&self) -> &AccountId {
        &self.account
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
    /// A person's own session.
    Human(HumanUser),
    /// An agent under its grant.
    Agent(AgentPrincipal),
}

impl Principal {
    /// The account.
    pub fn account_id(&self) -> &AccountId {
        match self {
            Principal::Human(h) => h.account_id(),
            Principal::Agent(a) => a.account_id(),
        }
    }

    /// The settings actor.
    pub fn actor(&self) -> Actor {
        match self {
            Principal::Human(h) => h.actor(),
            Principal::Agent(a) => a.actor(),
        }
    }

    /// May this principal act with `scope`? A person always may on their own
    /// account; an agent needs the scope in its grant.
    pub fn may(&self, scope: GrantScope) -> bool {
        match self {
            Principal::Human(_) => true,
            Principal::Agent(a) => a.has_scope(scope),
        }
    }
}
