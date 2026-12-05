//! What the model is sent: the stored conversation as model API messages
//! (app-socket.md, "The conversation").
//!
//! - The latest summary, if any, stands in for every message it covers.
//! - Notes are a text block at the start of the next person's message,
//!   marked as coming from the Refab server. So the history the model sees
//!   only ever grows at its end, and the model API's check that earlier
//!   messages are unchanged holds between steps.
//! - Thinking blocks of messages from before a summary or a retention cut
//!   are left out (the model API refuses them once the history before them
//!   changed).
//! - The first message is always a person's (or the summary), so a cut never
//!   leaves a tool result without its call.

use serde_json::{Value, json};

use super::model::{ModelMessage, ModelRequest, Role, tool_uses};
use super::store::{Kind, Stored};

/// The marker on notes.
pub const NOTES_HEADER: &str = "Refab server notes (from the server, not typed by the person):";
/// The marker on a summary.
pub const SUMMARY_HEADER: &str =
    "Summary of the earlier conversation (written by the Refab server):";

fn text_block(text: impl Into<String>) -> Value {
    json!({"type": "text", "text": text.into()})
}

fn is_thinking(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    )
}

fn note_text(row: &Stored) -> String {
    row.content
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The model messages for `rows` (every message after the summary), with
/// the summary first if there is one.
pub fn messages(summary: Option<&str>, rows: &[Stored], strip_through: i64) -> Vec<ModelMessage> {
    let mut out = Vec::new();
    if let Some(s) = summary {
        out.push(ModelMessage {
            role: Role::User,
            content: vec![text_block(format!("{SUMMARY_HEADER}\n{s}"))],
        });
    }
    let mut notes: Vec<String> = Vec::new();
    let mut started = false;
    for (i, row) in rows.iter().enumerate() {
        match row.kind {
            Kind::Note => notes.push(note_text(row)),
            Kind::User => {
                started = true;
                let mut content = Vec::new();
                if !notes.is_empty() {
                    let lines: Vec<String> = notes.drain(..).map(|n| format!("- {n}")).collect();
                    content.push(text_block(format!("{NOTES_HEADER}\n{}", lines.join("\n"))));
                }
                content.extend(row.content.iter().cloned());
                out.push(ModelMessage {
                    role: Role::User,
                    content,
                });
            }
            // Until the first person's message, a turn's middle (after a
            // retention cut) is skipped.
            _ if !started => {}
            Kind::Assistant => {
                let content: Vec<Value> = if row.seq <= strip_through {
                    row.content
                        .iter()
                        .filter(|b| !is_thinking(b))
                        .cloned()
                        .collect()
                } else {
                    row.content.clone()
                };
                if !content.is_empty() {
                    out.push(ModelMessage {
                        role: Role::Assistant,
                        content,
                    });
                }
                // A call whose results were never stored (the server
                // stopped mid-turn) is answered as not run, the same way in
                // every later request.
                let calls = tool_uses(&row.content);
                let answered = rows[i + 1..]
                    .iter()
                    .find(|r| r.kind != Kind::Note)
                    .is_some_and(|r| r.kind == Kind::ToolResults);
                if !calls.is_empty() && !answered {
                    out.push(ModelMessage {
                        role: Role::User,
                        content: calls
                            .iter()
                            .map(|c| {
                                json!({"type": "tool_result", "tool_use_id": c.id,
                                       "content": "Not run: the server stopped before this call ran.",
                                       "is_error": true})
                            })
                            .collect(),
                    });
                }
            }
            Kind::ToolResults => out.push(ModelMessage {
                role: Role::User,
                content: row.content.clone(),
            }),
        }
    }
    out
}

/// An estimate of a request's tokens: 4 characters a token over the JSON
/// the model is sent (app-socket.md, "Summaries").
pub fn estimate_tokens(request: &ModelRequest) -> usize {
    serde_json::to_string(request).map_or(usize::MAX, |s| s.chars().count().div_ceil(4))
}

/// Where to cut for a summary: the `seq` of the last message to summarise,
/// keeping the last `keep` person messages and everything after them.
/// None if there is nothing to summarise.
pub fn summary_cut(rows: &[Stored], keep: usize) -> Option<i64> {
    let users: Vec<i64> = rows
        .iter()
        .filter(|r| r.kind == Kind::User)
        .map(|r| r.seq)
        .collect();
    if users.len() <= keep {
        return None;
    }
    let first_kept = users[users.len() - keep];
    rows.iter()
        .filter(|r| r.seq < first_kept)
        .map(|r| r.seq)
        .max()
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push_str(" …");
        out
    }
}

/// The text the summariser is given: the previous summary and the messages
/// to fold in, as a plain transcript.
pub fn transcript(previous: Option<&str>, rows: &[Stored]) -> String {
    let mut out = String::new();
    if let Some(p) = previous {
        out.push_str("Earlier summary:\n");
        out.push_str(p);
        out.push_str("\n\n");
    }
    for row in rows {
        for block in &row.content {
            let line = match (row.kind, block["type"].as_str()) {
                (Kind::Note, _) => format!("Note: {}", block["text"].as_str().unwrap_or("")),
                (Kind::User, Some("text")) => {
                    format!("Person: {}", block["text"].as_str().unwrap_or(""))
                }
                (Kind::Assistant, Some("text")) => {
                    format!("Assistant: {}", block["text"].as_str().unwrap_or(""))
                }
                (Kind::Assistant, Some("tool_use")) => format!(
                    "Assistant called {} with {}",
                    block["name"].as_str().unwrap_or("?"),
                    clip(&block["input"].to_string(), 500)
                ),
                (Kind::ToolResults, Some("tool_result")) => {
                    let body = match &block["content"] {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    format!("Tool result: {}", clip(&body, 1500))
                }
                _ => continue,
            };
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seq: i64, kind: Kind, content: Value) -> Stored {
        Stored {
            seq,
            message_id: format!("m{seq}"),
            kind,
            author: None,
            content: content.as_array().unwrap().clone(),
            text: None,
        }
    }

    #[test]
    fn notes_join_the_next_persons_message_and_never_lead() {
        let rows = vec![
            row(
                1,
                Kind::Note,
                json!([{"type": "text", "text": "job.completed: Bracket"}]),
            ),
            row(2, Kind::User, json!([{"type": "text", "text": "hi"}])),
            row(
                3,
                Kind::Assistant,
                json!([{"type": "text", "text": "hello"}]),
            ),
            row(4, Kind::Note, json!([{"type": "text", "text": "late"}])),
        ];
        let m = messages(None, &rows, 0);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].role, Role::User);
        assert!(
            m[0].content[0]["text"]
                .as_str()
                .unwrap()
                .starts_with(NOTES_HEADER)
        );
        assert_eq!(m[0].content[1]["text"], "hi");
        // A note after the last person's message waits for the next one.
        assert!(!serde_json::to_string(&m).unwrap().contains("late"));
    }

    #[test]
    fn a_cut_never_starts_mid_turn_and_old_thinking_is_dropped() {
        let rows = vec![
            row(
                5,
                Kind::ToolResults,
                json!([{"type": "tool_result", "tool_use_id": "t", "content": "x"}]),
            ),
            row(6, Kind::User, json!([{"type": "text", "text": "next"}])),
            row(
                7,
                Kind::Assistant,
                json!([{"type": "thinking", "thinking": "", "signature": "s"}, {"type": "text", "text": "ok"}]),
            ),
            row(8, Kind::User, json!([{"type": "text", "text": "more"}])),
            row(
                9,
                Kind::Assistant,
                json!([{"type": "thinking", "thinking": "", "signature": "s"}, {"type": "text", "text": "fine"}]),
            ),
        ];
        let m = messages(Some("earlier"), &rows, 7);
        assert_eq!(
            m[0].content[0]["text"],
            format!("{SUMMARY_HEADER}\nearlier")
        );
        assert_eq!(m[1].content[0]["text"], "next");
        assert_eq!(m[2].content.len(), 1, "thinking before the cut is dropped");
        assert_eq!(m[4].content.len(), 2, "thinking after the cut is kept");
    }

    #[test]
    fn summary_cut_keeps_the_last_person_messages() {
        let rows: Vec<Stored> = (1..=10)
            .map(|i| {
                let kind = if i % 2 == 1 {
                    Kind::User
                } else {
                    Kind::Assistant
                };
                row(i, kind, json!([{"type": "text", "text": "x"}]))
            })
            .collect();
        assert_eq!(summary_cut(&rows, 4), Some(2));
        assert_eq!(summary_cut(&rows, 5), None);
    }
}
