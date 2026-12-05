//! The dispatcher: stamp, send once, never queue, ack tracking, expiry.

use std::time::Duration;

use refab_protocol::commands::{Empty, Home, JobRef};
use refab_protocol::{
    Ack, AckStatus, BridgeBody, CommandBody, CommandResult, JobId, MessageId, Outcome, RejectReason,
};

use super::{H, t0};
use crate::fleet::relay::{CommandRelay, RelayError};
use crate::hub::dispatch::lifetime_secs;
use crate::hub::{Delivery, DispatchError};

fn home() -> CommandBody {
    CommandBody::PrinterHome(Home {
        axes: vec![refab_protocol::commands::Axis::X],
    })
}

fn pause() -> CommandBody {
    CommandBody::JobPause(JobRef {
        job_id: JobId::parse(&crate::ids::new_id("job")).unwrap(),
    })
}

async fn count_commands(h: &H) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM hub_commands")
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    n
}

#[tokio::test]
async fn dispatcher_stamps_ulid_and_expiry_at_most_10_min() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;

    let mut seen = std::collections::HashSet::new();
    for (asked, expected) in [
        (None, 60),
        (Some(Duration::from_secs(30)), 30),
        (Some(Duration::from_secs(600)), 600),
        (Some(Duration::from_secs(3600)), 600),
        (Some(Duration::from_millis(10)), 1),
    ] {
        let sent = h
            .hub
            .dispatch(&a.device_id, Some(&p), home(), asked)
            .await
            .unwrap();
        let cmd = client.command().await;
        assert_eq!(cmd.id(), &sent.command_id);
        let id = cmd.id().as_str();
        assert!(id.starts_with("cmd_"), "{id}");
        assert!(crate::ids::is_id(id, "cmd"), "{id}");
        assert!(MessageId::parse(id).is_ok());
        assert!(seen.insert(id.to_owned()), "IDs are unique");
        assert_eq!(cmd.ts(), t0());
        assert_eq!(cmd.ts(), sent.ts);
        assert_eq!(cmd.expires_at(), sent.expires_at);
        assert_eq!(cmd.lifetime_secs(), expected, "asked {asked:?}");
        assert!(cmd.lifetime_secs() <= 600);
        assert!(matches!(cmd.lifetime(), refab_protocol::Lifetime::Valid(_)));
        assert_eq!(cmd.printer_id(), Some(&p));
        client.ack(&cmd, AckStatus::Accepted).await;
    }
    assert_eq!(lifetime_secs(None), 60);
    assert_eq!(lifetime_secs(Some(Duration::from_secs(u64::MAX))), 600);
    assert_eq!(lifetime_secs(Some(Duration::ZERO)), 1);

    // The record holds no body.
    let columns: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM pragma_table_info('hub_commands')")
            .fetch_all(h.db.pool())
            .await
            .unwrap();
    let columns: Vec<String> = columns.into_iter().map(|(c,)| c).collect();
    assert!(
        !columns
            .iter()
            .any(|c| c.contains("body") || c.contains("payload")),
        "{columns:?}"
    );

    // A scope error is refused before anything is sent.
    let err = h
        .hub
        .dispatch(&a.device_id, None, home(), None)
        .await
        .unwrap_err();
    assert!(matches!(err, DispatchError::Invalid(_)), "{err:?}");
}

#[tokio::test]
async fn sent_once_never_resent_after_reconnect() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;

    let mut sent = h
        .hub
        .dispatch(
            &a.device_id,
            Some(&p),
            pause(),
            Some(Duration::from_secs(120)),
        )
        .await
        .unwrap();
    let cmd = client.command().await;
    assert_eq!(cmd.id(), &sent.command_id);

    // The bridge drops before acking, and reconnects.
    drop(client);
    h.until(async || !h.hub.is_online(&a.device_id)).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    // Nothing but the fresh config.sync (already read by `online`) arrives.
    assert!(client.quiet_for(300).await, "a command was sent again");
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM hub_commands WHERE command_id = ?")
        .bind(sent.command_id.as_str())
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        h.command_status(&sent.command_id).await.as_deref(),
        Some("sent")
    );

    // The bridge's buffered ack, flushed on the new session, still counts.
    client.ack(&cmd, AckStatus::Duplicate).await;
    let delivery = sent.deliveries.recv().await.unwrap();
    assert_eq!(
        delivery,
        Delivery::Ack {
            status: AckStatus::Duplicate,
            detail: None,
            late: false
        }
    );
    assert!(delivery.not_run(), "a duplicate ack means not run");
    // ... and is never followed by a re-send.
    assert!(client.quiet_for(300).await);
}

#[tokio::test]
async fn no_live_session_not_queued() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;

    let err = h
        .hub
        .dispatch(&a.device_id, Some(&p), home(), None)
        .await
        .unwrap_err();
    assert_eq!(err, DispatchError::NotConnected);
    // Through the relay the rest of the server uses, too.
    let err = CommandRelay::send(
        h.hub.as_ref(),
        &a.device_id,
        Some(&p),
        CommandBody::PrinterEmergencyStop(Empty {}),
    )
    .await
    .unwrap_err();
    assert_eq!(err, RelayError::NotConnected);
    assert_eq!(count_commands(&h).await, 0, "nothing kept for later");

    // When the bridge connects, only its config.sync arrives.
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    assert!(
        client.quiet_for(300).await,
        "a refused command was delivered later"
    );
    assert_eq!(count_commands(&h).await, 1);
}

#[tokio::test]
async fn no_ack_by_expiry_marks_not_delivered() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;

    let mut sent = h
        .hub
        .dispatch(
            &a.device_id,
            Some(&p),
            home(),
            Some(Duration::from_secs(30)),
        )
        .await
        .unwrap();
    let cmd = client.command().await;

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(29)).await;
    tokio::task::yield_now().await;
    assert!(sent.deliveries.try_recv().is_err(), "nothing before expiry");
    tokio::time::advance(Duration::from_secs(1)).await;
    let delivery = sent.deliveries.recv().await.unwrap();
    tokio::time::resume();
    assert_eq!(delivery, Delivery::NotDelivered);
    assert!(delivery.not_run());
    let id = sent.command_id.clone();
    h.until(async || h.command_status(&id).await.as_deref() == Some("not_delivered"))
        .await;
    // Nothing is sent again.
    assert!(client.quiet_for(200).await);

    // A late ack is still recorded and reported.
    client.ack(&cmd, AckStatus::Accepted).await;
    let late = sent.deliveries.recv().await.unwrap();
    assert_eq!(
        late,
        Delivery::Ack {
            status: AckStatus::Accepted,
            detail: None,
            late: true
        }
    );
    h.until(async || h.command_status(&id).await.as_deref() == Some("accepted"))
        .await;
    let (not_delivered_at,): (Option<i64>,) =
        sqlx::query_as("SELECT not_delivered_at FROM hub_commands WHERE command_id = ?")
            .bind(id.as_str())
            .fetch_one(h.db.pool())
            .await
            .unwrap();
    assert!(not_delivered_at.is_some());
}

#[tokio::test]
async fn ack_statuses_reach_jobs() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;

    let cases = [
        (AckStatus::Accepted, "accepted", false),
        (AckStatus::Expired, "expired", true),
        (AckStatus::Duplicate, "duplicate", true),
        (
            AckStatus::Rejected {
                reason: RejectReason::ClockSkew,
            },
            "rejected",
            true,
        ),
        (
            AckStatus::Rejected {
                reason: RejectReason::TokenInvalid,
            },
            "rejected",
            true,
        ),
    ];
    for (status, stored, not_run) in cases {
        let mut sent = h
            .hub
            .dispatch(&a.device_id, Some(&p), pause(), None)
            .await
            .unwrap();
        let cmd = client.command().await;
        client
            .send(
                Some(p.clone()),
                BridgeBody::Ack(Ack {
                    command_id: cmd.id().clone(),
                    status,
                    detail: Some("from the gate".into()),
                }),
            )
            .await;
        let delivery = sent.deliveries.recv().await.unwrap();
        assert_eq!(
            delivery,
            Delivery::Ack {
                status,
                detail: Some("from the gate".into()),
                late: false
            }
        );
        assert_eq!(delivery.not_run(), not_run, "{status:?}");
        let (row_status, reason): (String, Option<String>) =
            sqlx::query_as("SELECT status, reason FROM hub_commands WHERE command_id = ?")
                .bind(cmd.id().as_str())
                .fetch_one(h.db.pool())
                .await
                .unwrap();
        assert_eq!(row_status, stored);
        if let AckStatus::Rejected { reason: r } = status {
            assert_eq!(reason.as_deref(), serde_json::to_value(r).unwrap().as_str());
        } else {
            assert_eq!(reason, None);
        }

        if status == AckStatus::Accepted {
            // A second ack is ignored; the result follows.
            client.ack(&cmd, AckStatus::Duplicate).await;
            client
                .send(
                    Some(p.clone()),
                    BridgeBody::Result(CommandResult {
                        command_id: cmd.id().clone(),
                        outcome: Outcome::Error {
                            code: "homing_failed".into(),
                            message: "endstop".into(),
                        },
                    }),
                )
                .await;
            assert_eq!(
                sent.deliveries.recv().await.unwrap(),
                Delivery::Result(Outcome::Error {
                    code: "homing_failed".into(),
                    message: "endstop".into(),
                })
            );
            let (row_status, result, code): (String, Option<String>, Option<String>) =
                sqlx::query_as(
                    "SELECT status, result, result_code FROM hub_commands WHERE command_id = ?",
                )
                .bind(cmd.id().as_str())
                .fetch_one(h.db.pool())
                .await
                .unwrap();
            assert_eq!(row_status, "accepted");
            assert_eq!(result.as_deref(), Some("error"));
            assert_eq!(code.as_deref(), Some("homing_failed"));
        }
    }
    // An ack for a command the hub never sent changes nothing.
    client
        .send(
            None,
            BridgeBody::Ack(Ack {
                command_id: MessageId::parse(&crate::ids::new_id("cmd")).unwrap(),
                status: AckStatus::Accepted,
                detail: None,
            }),
        )
        .await;
    assert!(client.quiet_for(100).await);
}

/// A server restart: no session survives, and a command a previous run left
/// waiting becomes `not_delivered` at its expiry; nothing is sent again.
#[tokio::test]
async fn restart_closes_open_commands() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let expired = h
        .hub
        .dispatch(&a.device_id, Some(&p), home(), Some(Duration::from_secs(5)))
        .await
        .unwrap();
    let open = h
        .hub
        .dispatch(
            &a.device_id,
            Some(&p),
            home(),
            Some(Duration::from_secs(600)),
        )
        .await
        .unwrap();
    let _ = client.command().await;
    let _ = client.command().await;

    // A second hub over the same data, 10 s later, as after a restart.
    h.clock.advance(10);
    let restarted = crate::hub::Hub::with_timing(
        h.install.clone(),
        h.db.clone(),
        std::sync::Arc::new(h.clock.clone()),
        h.secrets.as_ref(),
        crate::hub::Timing::default(),
    )
    .await
    .unwrap();
    assert!(!h.db_online(&a.device_id).await);
    assert!(!restarted.is_online(&a.device_id));
    let id = expired.command_id.clone();
    h.until(async || h.command_status(&id).await.as_deref() == Some("not_delivered"))
        .await;
    assert_eq!(
        h.command_status(&open.command_id).await.as_deref(),
        Some("sent"),
        "not before its expiry"
    );
    // The same signing key: every pinned key set still verifies.
    assert_eq!(
        crate::hub::TokenKeySource::token_keys(restarted.as_ref()),
        crate::hub::TokenKeySource::token_keys(h.hub.as_ref())
    );
}
