//! Command responses: `ack` and `result` (delivery rules, ADR-0003).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::MessageId;

#[cfg(test)]
use proptest_derive::Arbitrary;

/// Why the bridge rejected a command (`ack {status: "rejected", reason}`).
///
/// The spec's "Ack reasons" table maps each reason to a gate rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    /// The printer is not in the state the command needs (gate rule 8).
    PrinterNotIdle,
    /// Clock offset unknown or over 30 s (gate rule 3, ADR-0016).
    ClockSkew,
    /// No `config.sync` received yet (gate rule 4).
    SettingsNotSynced,
    /// `expires_at − ts` is over 600 s (gate rule 1, ADR-0016).
    LifetimeTooLong,
    /// Not in the printer's allowed remote actions, raw G-code off, or unknown printer (gate rule 5).
    NotAllowed,
    /// Approval token missing, invalid, mismatched, expired, reused, or of the wrong kind (gate rules 6-8).
    TokenInvalid,
    /// A `standing` token without the local opt-in, or with the cloud mode off (gate rule 7, ADR-0023).
    AutoApproveNotAllowedLocally,
    /// A temperature over a cap (gate rule 9).
    OverCap,
    /// The job file failed the G-code scan or its hash check (gate rule 10).
    GcodeScan,
    /// The command did not parse.
    Malformed,
}

/// Whether a rejected job may be tried again (safety policy, job lifecycle).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Disposition {
    /// The job returns to `queued`; a retry is a new command with a new ID,
    /// expiry and token, after the policy is checked again.
    Retryable,
    /// The job fails; the agent and the user are told why.
    Final,
}

impl RejectReason {
    /// Every reason, in spec order.
    pub const ALL: [RejectReason; 10] = [
        RejectReason::PrinterNotIdle,
        RejectReason::ClockSkew,
        RejectReason::SettingsNotSynced,
        RejectReason::LifetimeTooLong,
        RejectReason::NotAllowed,
        RejectReason::TokenInvalid,
        RejectReason::AutoApproveNotAllowedLocally,
        RejectReason::OverCap,
        RejectReason::GcodeScan,
        RejectReason::Malformed,
    ];

    /// Retryable or final.
    pub fn disposition(self) -> Disposition {
        match self {
            RejectReason::PrinterNotIdle
            | RejectReason::ClockSkew
            | RejectReason::SettingsNotSynced => Disposition::Retryable,
            RejectReason::LifetimeTooLong
            | RejectReason::NotAllowed
            | RejectReason::TokenInvalid
            | RejectReason::AutoApproveNotAllowedLocally
            | RejectReason::OverCap
            | RejectReason::GcodeScan
            | RejectReason::Malformed => Disposition::Final,
        }
    }

    /// `true` for a retryable reason.
    pub fn is_retryable(self) -> bool {
        self.disposition() == Disposition::Retryable
    }
}

/// The outcome in an `ack`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AckStatus {
    /// Passed every check; the bridge is executing it. A `result` follows.
    Accepted,
    /// `now ≥ expires_at`, or the command was born expired.
    Expired,
    /// The ID was seen before.
    Duplicate,
    /// Refused, with the reason.
    Rejected {
        /// Why.
        reason: RejectReason,
    },
}

/// `ack`: the bridge's answer to a command, before it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Ack {
    /// The command this answers.
    pub command_id: MessageId,
    /// The outcome.
    #[serde(flatten)]
    pub status: AckStatus,
    /// Human-readable detail. Never holds a secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The outcome in a `result`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    /// Done.
    Ok,
    /// Failed while running.
    Error {
        /// Machine-readable code.
        code: String,
        /// Human-readable message.
        message: String,
    },
}

/// `result`: how an accepted command ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct CommandResult {
    /// The command this answers.
    pub command_id: MessageId,
    /// The outcome.
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CMD: &str = "cmd_01JD7X8K3M5N6P7Q8R9S0T1V2W";

    #[test]
    fn ack_statuses_complete() {
        let cases = [
            (
                json!({"command_id": CMD, "status": "accepted"}),
                AckStatus::Accepted,
            ),
            (
                json!({"command_id": CMD, "status": "expired"}),
                AckStatus::Expired,
            ),
            (
                json!({"command_id": CMD, "status": "duplicate"}),
                AckStatus::Duplicate,
            ),
            (
                json!({"command_id": CMD, "status": "rejected", "reason": "lifetime_too_long"}),
                AckStatus::Rejected {
                    reason: RejectReason::LifetimeTooLong,
                },
            ),
            (
                json!({"command_id": CMD, "status": "rejected", "reason": "clock_skew"}),
                AckStatus::Rejected {
                    reason: RejectReason::ClockSkew,
                },
            ),
        ];
        for (value, status) in cases {
            let ack: Ack = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(ack.status, status);
            assert_eq!(serde_json::to_value(&ack).unwrap(), value);
        }
        // Every reason has a wire name and parses back.
        let names: Vec<String> = RejectReason::ALL
            .iter()
            .map(|r| {
                serde_json::to_value(r)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            names,
            [
                "printer_not_idle",
                "clock_skew",
                "settings_not_synced",
                "lifetime_too_long",
                "not_allowed",
                "token_invalid",
                "auto_approve_not_allowed_locally",
                "over_cap",
                "gcode_scan",
                "malformed",
            ]
        );
        // `rejected` needs a reason; an unknown status or reason fails.
        for bad in [
            json!({"command_id": CMD, "status": "rejected"}),
            json!({"command_id": CMD, "status": "rejected", "reason": "because"}),
            json!({"command_id": CMD, "status": "maybe"}),
            json!({"command_id": CMD}),
        ] {
            assert!(serde_json::from_value::<Ack>(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn reject_reason_disposition() {
        use Disposition::*;
        let expected = [
            (RejectReason::PrinterNotIdle, Retryable),
            (RejectReason::ClockSkew, Retryable),
            (RejectReason::SettingsNotSynced, Retryable),
            (RejectReason::LifetimeTooLong, Final),
            (RejectReason::NotAllowed, Final),
            (RejectReason::TokenInvalid, Final),
            (RejectReason::AutoApproveNotAllowedLocally, Final),
            (RejectReason::OverCap, Final),
            (RejectReason::GcodeScan, Final),
            (RejectReason::Malformed, Final),
        ];
        assert_eq!(expected.len(), RejectReason::ALL.len());
        for (reason, disposition) in expected {
            assert_eq!(reason.disposition(), disposition, "{reason:?}");
            assert_eq!(reason.is_retryable(), disposition == Retryable);
        }
    }
}
