//! Shared protocol types for Refab (ADR-0014, ADR-0018).
//!
//! The bridge ↔ hub protocol v0 (`docs/specs/bridge-hub-protocol.md`): the
//! message envelope and every v0 message, command lifetime (ADR-0003,
//! ADR-0016), acks with their retryable/final reasons, and the approval
//! token with its canonical encoding, minting and verification (ADR-0015,
//! ADR-0023). Rust is the source of truth: `just schema` exports JSON Schema
//! from these types and generates the TypeScript and pydantic models.
//!
//! This crate checks message *form*. The safety rules that use it (the
//! cloud policy and the bridge gate) live in `refab-policy` and `refab-gate`.

pub mod ack;
pub mod commands;
pub mod design;
pub mod envelope;
pub mod events;
pub mod ids;
pub mod pairing;
pub mod schema;
pub mod secret;
pub mod time;
pub mod token;
pub mod worker;

#[cfg(test)]
mod arbitrary;
#[cfg(test)]
mod tests;

pub use ack::{Ack, AckStatus, CommandResult, Disposition, Outcome, RejectReason};
pub use envelope::{
    BridgeBody, BridgeMessage, Command, CommandBody, DEFAULT_COMMAND_LIFETIME, EnvelopeError,
    HubMessage, Lifetime, MAX_COMMAND_LIFETIME, PROTOCOL_VERSION, PongMessage, Scope,
    peek_message_id,
};
pub use ids::{
    AccountId, AgentId, DeviceId, DriverName, FormatError, GcodeLine, JobId, KeyId, MessageId,
    PrinterId, Sha256Hex, TokenId, UserId,
};
pub use pairing::{
    AuthErrorBody, AuthErrorCode, Challenge, ChallengeRequest, ChallengeResponse, DeviceAuthError,
    DevicePublicKey, DeviceSignature, PairRequest, PairResponse, PairingCode, SessionRequest,
    SessionResponse, device_auth_message,
};
pub use secret::Secret;
pub use time::Timestamp;
pub use token::{
    Approval, ApprovalClaims, ApprovalToken, AutoApproveLimits, BedClear,
    MAX_STANDING_LIFETIME_SECS, TokenError, TokenKey, TokenKeySet, TokenSigner, TokenVerifier,
};
