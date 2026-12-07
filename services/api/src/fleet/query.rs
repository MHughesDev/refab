//! Printer queries (`POST /v1/printers/{id}/query`, the `query_printer`
//! tool; jobs-api spec, "Printer controls"; mcp-tools spec,
//! `query_printer`): one named read-only question to a printer, answered by
//! its bridge. Never G-code text: the bridge picks the one request its
//! driver sends for the name (bridge-hub protocol, "Printer queries").

use std::time::Duration;

use refab_policy::Action;
use refab_protocol::commands::{PrinterQuery, QueryName};
use refab_protocol::events::QueryAnswer;
use refab_protocol::{AckStatus, BridgeBody, CommandBody, PrinterId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::network;
use crate::activity::{self, ActorRef, Entry, Outcome as Logged};
use crate::error::{DetailStatus, ServiceError};
use crate::hub::{Delivery, DispatchError, LiveEvent};
use crate::jobs;
use crate::principal::Principal;
use crate::state::AppState;

/// How long the server waits for the bridge's answer. The bridge gives
/// the printer 10 s.
pub const QUERY_WAIT: Duration = Duration::from_secs(15);

/// `POST /v1/printers/{id}/query` and `query_printer`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryRequest {
    /// The question.
    pub query: QueryName,
}

/// The printer's answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QueryAnswerView {
    /// The question.
    pub query: QueryName,
    /// The answer read into fields; a field the printer did not report is
    /// left out.
    pub data: Map<String, Value>,
    /// What the printer said, line by line.
    pub lines: Vec<String>,
    /// More was said than fits, and was left out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// How the command ended.
enum End {
    Ok,
    /// The bridge's gate refused it, with its reason.
    Refused(String, Option<String>),
    /// It ran and failed, with the bridge's code.
    Failed(String, String),
    /// Expired, a duplicate, or not acked in time.
    NotDelivered,
    TimedOut,
}

fn offline() -> ServiceError {
    ServiceError::Conflict {
        code: "bridge_offline",
        message: "the bridge is not connected; nothing was sent".into(),
    }
}

fn failed(reason: &str, message: String) -> ServiceError {
    ServiceError::Detailed {
        status: DetailStatus::Conflict,
        code: "query_failed",
        message,
        detail: Some(json!({ "reason": reason })),
    }
}

/// The wire name of a gate refusal (`printer_not_idle`, `not_allowed`…).
fn reason_name(reason: &impl Serialize) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "rejected".into())
}

/// Ask `printer` the question in `req` (Observe class, `view` scope). The
/// policy decides first: the printer on this install, not held for an
/// identity check, idle or paused (a printer that is not enabled can still
/// be asked). Allowed, `printer.query` goes to its bridge once, with the
/// printer's command lifetime, and the answer is awaited up to
/// [`QUERY_WAIT`]. Logged as `printer.query`.
pub async fn query_printer(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    req: QueryRequest,
) -> Result<QueryAnswerView, ServiceError> {
    query_within(app, who, printer, req, QUERY_WAIT).await
}

pub(crate) async fn query_within(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    req: QueryRequest,
    wait: Duration,
) -> Result<QueryAnswerView, ServiceError> {
    let actor = jobs::facts::actor(app, who).await?;
    // A network printer held for an identity check is not asked: it may
    // not be the printer the person added (printers-api spec, "A changed
    // address").
    let mut tx = app.db.read().await?;
    let held = network::identity_check(&mut tx, printer).await?;
    tx.rollback().await?;
    if held {
        let err = network::identity_refusal();
        let mut detail = err.detail();
        detail["query"] = json!(req.query);
        log(app, who, printer, Logged::Refused, detail).await?;
        return Err(err);
    }
    let ctx = jobs::ctx_of(app, printer).await?;
    let decision = jobs::decide(app, &actor, Some(printer), ctx.as_ref(), &Action::Query).await?;
    if !decision.is_allow() {
        return Err(jobs::refusal(&decision));
    }
    let ctx = ctx.ok_or(ServiceError::NotFound("printer"))?;

    let result = ask(app, &ctx, printer, req.query, wait).await;
    let (outcome, detail) = match &result {
        Ok(a) => (
            Logged::Ok,
            json!({ "query": req.query, "lines": a.lines.len() }),
        ),
        Err(e) => {
            let mut detail = json!({ "query": req.query, "code": e.code() });
            if let ServiceError::Detailed {
                detail: Some(d), ..
            } = e
                && let Some(reason) = d.get("reason")
            {
                detail["reason"] = reason.clone();
            }
            let outcome = if e.code() == "query_refused" {
                Logged::Refused
            } else {
                Logged::Error
            };
            (outcome, detail)
        }
    };
    log(app, who, printer, outcome, detail).await?;
    result
}

async fn log(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    outcome: Logged,
    detail: Value,
) -> Result<(), ServiceError> {
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(who), "printer.query", outcome)
            .printer(printer)
            .detail(detail),
    )
    .await?;
    Ok(())
}

/// Send `printer.query` and wait for its answer and result.
async fn ask(
    app: &AppState,
    ctx: &jobs::facts::PrinterCtx,
    printer: &PrinterId,
    query: QueryName,
    wait: Duration,
) -> Result<QueryAnswerView, ServiceError> {
    let Some(rt) = jobs::runtime(app) else {
        return Err(offline());
    };
    let hub = rt.hub().clone();
    // Subscribed before sending: the answer comes before the result.
    let mut live = hub.subscribe();
    let body = CommandBody::PrinterQuery(PrinterQuery { query });
    let mut sent = match hub
        .dispatch(
            &ctx.device_id,
            Some(printer),
            body,
            Some(ctx.settings.command_lifetime()),
        )
        .await
    {
        Ok(sent) => sent,
        Err(DispatchError::NotConnected) => return Err(offline()),
        Err(e) => return Err(ServiceError::Unavailable(e.to_string())),
    };
    let ours = |a: &QueryAnswer| a.command_id == sent.command_id;
    let deadline = Instant::now() + wait;
    let mut answer: Option<QueryAnswer> = None;
    let mut live_open = true;
    let end = loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => break End::TimedOut,
            event = live.recv(), if live_open => match event {
                Ok(LiveEvent::Bridge { body: BridgeBody::PrinterQueryAnswer(a), .. }) if ours(&a) => {
                    answer = Some(a);
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => live_open = false,
            },
            delivery = sent.deliveries.recv() => match delivery {
                None | Some(Delivery::NotDelivered) => break End::NotDelivered,
                Some(Delivery::Ack { status: AckStatus::Accepted, .. }) => {}
                Some(Delivery::Ack { status: AckStatus::Rejected { reason }, detail, .. }) => {
                    break End::Refused(reason_name(&reason), detail);
                }
                Some(Delivery::Ack { .. }) => break End::NotDelivered,
                Some(Delivery::Result(refab_protocol::Outcome::Ok)) => break End::Ok,
                Some(Delivery::Result(refab_protocol::Outcome::Error { code, message })) => {
                    break End::Failed(code, message);
                }
            },
        }
    };
    // An answer fanned out before the result is buffered by now.
    while answer.is_none() {
        match live.try_recv() {
            Ok(LiveEvent::Bridge {
                body: BridgeBody::PrinterQueryAnswer(a),
                ..
            }) if ours(&a) => answer = Some(a),
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    match end {
        End::Ok => match answer {
            Some(a) => Ok(QueryAnswerView {
                query: a.query,
                data: a.data.0,
                lines: a.lines,
                truncated: a.truncated,
            }),
            None => Err(ServiceError::internal(
                "the bridge reported the query done but its answer was lost",
            )),
        },
        End::Refused(reason, detail) => Err(ServiceError::Detailed {
            status: DetailStatus::Conflict,
            code: "query_refused",
            message: format!("the bridge refused the {query} query ({reason})"),
            detail: Some(json!({ "reason": reason, "detail": detail })),
        }),
        End::Failed(code, message) => Err(failed(
            &code,
            format!("the printer did not answer the {query} query: {message}"),
        )),
        End::NotDelivered => Err(failed(
            "not_delivered",
            format!("the {query} query did not reach the printer's bridge in time"),
        )),
        End::TimedOut => Err(failed(
            "timeout",
            format!("the printer did not answer the {query} query in time"),
        )),
    }
}
