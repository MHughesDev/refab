//! What a verified token is, whoever issued it: the credential rule shared
//! by every [`super::TokenVerifier`] (ADR-0021: a person's own session versus
//! an agent's token).

use serde::Deserialize;
use serde_json::Value;

/// Why a token was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// No `Authorization: Bearer` header.
    Missing,
    /// The token has expired.
    Expired,
    /// Not a valid token for this API (signature, issuer, audience, form).
    Invalid(&'static str),
    /// A valid token that is neither a human session nor an agent token.
    Unsupported,
    /// The issuer's keys could not be fetched.
    Unavailable,
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthError::Missing => f.write_str("no bearer token"),
            AuthError::Expired => f.write_str("the token has expired"),
            AuthError::Invalid(why) => write!(f, "invalid token: {why}"),
            AuthError::Unsupported => {
                f.write_str("the token is neither a user session nor an agent token")
            }
            AuthError::Unavailable => f.write_str("the identity provider's keys are unavailable"),
        }
    }
}

impl std::error::Error for AuthError {}

/// The claims the API reads.
#[derive(Clone, Debug, Deserialize)]
pub struct Claims {
    /// Issuer.
    pub iss: String,
    /// Subject: the user at the identity provider.
    pub sub: String,
    /// Session ID: present on a person's own session.
    #[serde(default)]
    pub sid: Option<String>,
    /// OAuth client: present on an agent's access token.
    #[serde(default)]
    pub client_id: Option<String>,
    /// OAuth scopes (a delegated token).
    #[serde(default)]
    pub scope: Option<Value>,
    /// OAuth scopes, the other common spelling.
    #[serde(default)]
    pub scp: Option<Value>,
    /// Token exchange actor (RFC 8693): someone acting for the subject.
    #[serde(default)]
    pub act: Option<Value>,
    /// The user's e-mail, if the provider includes it.
    #[serde(default)]
    pub email: Option<String>,
}

/// What a verified token is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Credential {
    /// A person's own session.
    HumanSession {
        /// Issuer.
        issuer: String,
        /// Subject.
        subject: String,
        /// E-mail, if given.
        email: Option<String>,
    },
    /// An agent's OAuth access token, on behalf of `subject`.
    AgentToken {
        /// Issuer.
        issuer: String,
        /// The user who authorised the agent.
        subject: String,
        /// The agent's OAuth client.
        client_id: String,
    },
}

/// The credential rule. Fails closed: a token is a human session only with
/// a session ID and no delegation claim at all; it is an agent token when it
/// names an OAuth client; anything else is refused.
pub fn classify(claims: Claims) -> Result<Credential, AuthError> {
    let delegated = claims.client_id.is_some()
        || claims.scope.is_some()
        || claims.scp.is_some()
        || claims.act.is_some();
    match (claims.client_id, claims.sid) {
        (Some(client_id), _) if !client_id.is_empty() => Ok(Credential::AgentToken {
            issuer: claims.iss,
            subject: claims.sub,
            client_id,
        }),
        (None, Some(sid)) if !sid.is_empty() && !delegated => Ok(Credential::HumanSession {
            issuer: claims.iss,
            subject: claims.sub,
            email: claims.email,
        }),
        _ => Err(AuthError::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn claims(extra: Value) -> Claims {
        let mut base = json!({"iss": "https://id.example", "sub": "user_1"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn session_with_sid_is_human() {
        assert!(matches!(
            classify(claims(json!({"sid": "sess_1"}))),
            Ok(Credential::HumanSession { .. })
        ));
    }

    #[test]
    fn client_id_is_agent_even_with_sid() {
        assert!(matches!(
            classify(claims(json!({"sid": "sess_1", "client_id": "mcp_1"}))),
            Ok(Credential::AgentToken { .. })
        ));
    }

    #[test]
    fn delegation_claims_without_client_are_refused() {
        for extra in [
            json!({}),
            json!({"sid": "s", "scope": "openid"}),
            json!({"sid": "s", "scp": ["x"]}),
            json!({"sid": "s", "act": {"sub": "agent"}}),
            json!({"sid": ""}),
        ] {
            assert_eq!(classify(claims(extra)), Err(AuthError::Unsupported));
        }
    }
}
