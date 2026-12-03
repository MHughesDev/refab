//! `GET /v1/app/socket` (app-socket.md): the app's WebSocket for the
//! Assistant chat, its cards and the in-app events.
//!
//! Only a person opens it: a paired phone on the local-network listener, the
//! tray on loopback (the [`Person`] extractor; an agent gets `403
//! human_only`). Each socket forwards every frame the Assistant sends and
//! every published `AppEvent`. Inbound frames are checked
//! ([`super::frames::parse`]) before anything happens; a refused frame gets
//! an `error` frame and changes nothing. Frames are never logged.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use super::frames::{self, AppFrame, MAX_IN_BYTES, MAX_OUT_BYTES, Refused, ServerFrame};
use super::{Assistant, for_app};
use crate::notifications::{AppEvent, DesignProgressFrame};
use crate::principal::Person;
use crate::state::AppState;

/// The socket's path.
pub const APP_SOCKET_PATH: &str = "/v1/app/socket";

fn header_has(headers: &HeaderMap, name: header::HeaderName, word: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|w| w.trim().eq_ignore_ascii_case(word))
}

/// The upgrade. The [`Person`] extractor has already refused anyone else.
pub async fn upgrade(State(app): State<AppState>, person: Person, mut req: Request) -> Response {
    let headers = req.headers();
    let key = headers
        .get(header::SEC_WEBSOCKET_KEY)
        .map(|k| k.as_bytes().to_vec());
    let is_upgrade = header_has(headers, header::CONNECTION, "upgrade")
        && header_has(headers, header::UPGRADE, "websocket")
        && headers
            .get(header::SEC_WEBSOCKET_VERSION)
            .is_some_and(|v| v.as_bytes() == b"13");
    let (Some(key), true) = (key, is_upgrade) else {
        return (StatusCode::BAD_REQUEST, "a WebSocket upgrade is required").into_response();
    };
    let Some(on_upgrade) = req.extensions_mut().remove::<hyper::upgrade::OnUpgrade>() else {
        return (
            StatusCode::BAD_REQUEST,
            "this connection cannot be upgraded",
        )
            .into_response();
    };
    let assistant = for_app(&app);
    let author = person.via().actor_id();
    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let config = WebSocketConfig::default()
                    .max_message_size(Some(READ_CAP))
                    .max_frame_size(Some(READ_CAP));
                let ws = WebSocketStream::from_raw_socket(
                    TokioIo::new(upgraded),
                    Role::Server,
                    Some(config),
                )
                .await;
                run(app, assistant, author, ws).await;
            }
            Err(e) => {
                tracing::warn!(target: "refab_api::assistant", error = %e, "the app socket upgrade failed");
            }
        }
    });
    let mut res = StatusCode::SWITCHING_PROTOCOLS.into_response();
    let h = res.headers_mut();
    h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(
        header::SEC_WEBSOCKET_ACCEPT,
        HeaderValue::from_str(&derive_accept_key(&key)).expect("base64 is a valid header"),
    );
    res
}

fn encode(frame: &ServerFrame) -> Option<Message> {
    let text = serde_json::to_string(frame).ok()?;
    if text.len() > MAX_OUT_BYTES {
        tracing::warn!(target: "refab_api::assistant", "a frame over the size limit was not sent");
        return None;
    }
    Some(Message::text(text))
}

/// A `design.progress` frame as a socket message (its own `type`, so not a
/// [`ServerFrame`] variant), under the same size limit.
fn encode_progress(frame: &DesignProgressFrame) -> Option<Message> {
    let text = serde_json::to_string(frame).ok()?;
    (text.len() <= MAX_OUT_BYTES).then(|| Message::text(text))
}

/// What one inbound frame leads to.
enum Inbound {
    /// Answer with this error frame.
    Refuse(Refused),
    /// Work for the Assistant, run off the socket's loop.
    Work(AppFrame),
}

fn inbound(assistant: &Assistant, msg: &Message) -> Option<Inbound> {
    match msg {
        Message::Text(text) => Some(match frames::parse(text.as_str()) {
            Err(refused) => Inbound::Refuse(refused),
            Ok(AppFrame::Action {
                ref name,
                ref surface_id,
                ..
            }) if !assistant.takes_action(surface_id, name) => Inbound::Refuse(Refused {
                code: "not_allowed",
                message: "The Assistant did not place a card with this action.".into(),
                message_id: None,
            }),
            Ok(frame) => Inbound::Work(frame),
        }),
        Message::Binary(_) => Some(Inbound::Refuse(Refused {
            code: "bad_frame",
            message: "Only text frames are taken.".into(),
            message_id: None,
        })),
        _ => None,
    }
}

async fn work(assistant: Arc<Assistant>, author: String, frame: AppFrame) -> Option<Refused> {
    match frame {
        AppFrame::UserText { message_id, text } => {
            assistant.handle_text(&author, &message_id, &text).await;
            None
        }
        AppFrame::UserFile { file_id, name } => assistant
            .handle_file(&author, &file_id, &name)
            .await
            .err()
            .map(|why| Refused {
                code: "bad_frame",
                message: why.into(),
                message_id: None,
            }),
        AppFrame::Action { name, context, .. } => {
            assistant.handle_action(&author, &name, &context).await;
            None
        }
        AppFrame::RendererError { error } => {
            assistant.handle_renderer_error(&error).await;
            None
        }
    }
}

/// One socket, until either side closes it.
pub async fn run<S>(
    app: AppState,
    assistant: Arc<Assistant>,
    author: String,
    ws: WebSocketStream<S>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    let mut frames_rx = assistant.subscribe();
    let mut events_rx = app.notifier.subscribe();
    let mut progress_rx = app.notifier.subscribe_design_progress();
    let (errors_tx, mut errors_rx) = tokio::sync::mpsc::channel::<Refused>(16);

    let first = ServerFrame::AssistantStatus(assistant.refresh_status().await);
    if let Some(m) = encode(&first)
        && sink.send(m).await.is_err()
    {
        return;
    }
    loop {
        let out: Option<ServerFrame> = tokio::select! {
            msg = stream.next() => match msg {
                // Over the limit but read in full: refuse it and close, with
                // nothing left unread (see `close_after_too_large`).
                Some(Ok(msg)) if msg.len() > MAX_IN_BYTES => {
                    if let Some(m) = encode(&ServerFrame::Error(Refused::too_large())) {
                        let _ = sink.send(m).await;
                    }
                    close_after_too_large(&mut sink, &mut stream).await;
                    return;
                }
                Some(Ok(msg)) => match inbound(&assistant, &msg) {
                    Some(Inbound::Refuse(r)) => Some(ServerFrame::Error(r)),
                    Some(Inbound::Work(frame)) => {
                        let (assistant, author, errors) =
                            (assistant.clone(), author.clone(), errors_tx.clone());
                        tokio::spawn(async move {
                            if let Some(r) = work(assistant, author, frame).await {
                                let _ = errors.send(r).await;
                            }
                        });
                        None
                    }
                    None if matches!(msg, Message::Close(_)) => break,
                    None => None,
                },
                Some(Err(tokio_tungstenite::tungstenite::Error::Capacity(_))) => {
                    if let Some(m) = encode(&ServerFrame::Error(Refused::too_large())) {
                        let _ = sink.send(m).await;
                    }
                    close_after_too_large(&mut sink, &mut stream).await;
                    return;
                }
                Some(Err(_)) | None => break,
            },
            frame = frames_rx.recv() => match frame {
                Ok(f) => Some(f),
                Err(RecvError::Lagged(_)) => Some(ServerFrame::AssistantStatus(assistant.status().await)),
                Err(RecvError::Closed) => break,
            },
            event = events_rx.recv() => match event {
                Ok(event) => Some(event_frame(event)),
                Err(RecvError::Lagged(_)) => None,
                Err(RecvError::Closed) => break,
            },
            refused = errors_rx.recv() => refused.map(ServerFrame::Error),
            progress = progress_rx.recv() => match progress {
                // Already paced by the design service; a lagging socket
                // skips frames (the cards read the design again anyway).
                Ok(p) => {
                    if let Some(m) = encode_progress(&p)
                        && sink.send(m).await.is_err()
                    {
                        break;
                    }
                    None
                }
                Err(RecvError::Lagged(_)) => None,
                Err(RecvError::Closed) => break,
            },
        };
        if let Some(frame) = out
            && let Some(m) = encode(&frame)
            && sink.send(m).await.is_err()
        {
            break;
        }
    }
    let _ = sink.close().await;
}

/// End the socket after a frame over the limit. The rest of that frame is
/// still unread, and dropping a TCP socket with unread input resets the
/// connection, which on Windows discards the `too_large` error the app has
/// not read yet. So send a Close (1009, too big), then read and throw away
/// what the app still sends, for at most [`DRAIN_FOR`] and [`DRAIN_MAX`]
/// reads, before dropping the socket.
async fn close_after_too_large<K, R>(sink: &mut K, stream: &mut R)
where
    K: futures_util::Sink<Message> + Unpin,
    R: futures_util::Stream + Unpin,
{
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let close = Message::Close(Some(CloseFrame {
        code: CloseCode::Size,
        reason: "too large".into(),
    }));
    let _ = sink.send(close).await;
    let _ = tokio::time::timeout(DRAIN_FOR, async {
        for _ in 0..DRAIN_MAX {
            if stream.next().await.is_none() {
                break;
            }
        }
    })
    .await;
}

/// The most the socket reads of one message. Larger than [`MAX_IN_BYTES`]
/// so that a frame a little over the limit is read in full and refused
/// cleanly: a frame cut off at the limit leaves input unread, and closing
/// with unread input resets the connection, which on Windows can discard
/// the `too_large` error before the app reads it. Only a frame over this
/// cap takes that path.
const READ_CAP: usize = 4 * MAX_IN_BYTES;

/// How long [`close_after_too_large`] waits for the app to finish closing.
const DRAIN_FOR: std::time::Duration = std::time::Duration::from_secs(1);
/// How many reads it throws away at most.
const DRAIN_MAX: usize = 256;

fn event_frame(event: AppEvent) -> ServerFrame {
    ServerFrame::Event { event }
}
