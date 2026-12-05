//! Recorded Chat Completions answers, written from each server's published
//! format (no network in tests): Ollama's OpenAI-compatible endpoint, LM
//! Studio, vLLM and an OpenAI-style cloud. Each has a tool call answer and
//! a text answer.

use serde_json::{Value, json};

/// The servers.
pub const VENDORS: [&str; 4] = ["ollama", "lm_studio", "vllm", "openai_cloud"];

/// `vendor`'s answer calling `list_printers` with `{"printer_id": "prn_1"}`.
pub fn tool_call(vendor: &str) -> Value {
    match vendor {
        // Ollama: content "" next to the calls, a short call ID, and (as its
        // native API does) the arguments as an object.
        "ollama" => json!({
            "id": "chatcmpl-417",
            "object": "chat.completion",
            "created": 1_764_700_000,
            "model": "llama3.1:8b",
            "system_fingerprint": "fp_ollama",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_lz3m8m0q",
                        "index": 0,
                        "type": "function",
                        "function": {"name": "list_printers", "arguments": {"printer_id": "prn_1"}}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 512, "completion_tokens": 18, "total_tokens": 530}
        }),
        // LM Studio: content null, a numeric-looking call ID, extra `stats`.
        "lm_studio" => json!({
            "id": "chatcmpl-9fz1qk",
            "object": "chat.completion",
            "created": 1_764_700_001,
            "model": "qwen2.5-7b-instruct",
            "choices": [{
                "index": 0,
                "logprobs": null,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "365174485",
                        "type": "function",
                        "function": {"name": "list_printers", "arguments": "{\"printer_id\":\"prn_1\"}"}
                    }]
                }
            }],
            "usage": {"prompt_tokens": 300, "completion_tokens": 20, "total_tokens": 320},
            "stats": {},
            "system_fingerprint": "qwen2.5-7b-instruct"
        }),
        // vLLM: `reasoning_content`, `stop_reason`, prompt_tokens_details null.
        "vllm" => json!({
            "id": "chatcmpl-8c1d",
            "object": "chat.completion",
            "created": 1_764_700_002,
            "model": "Qwen/Qwen2.5-7B-Instruct",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "reasoning_content": "The person wants the printers; call the tool.",
                    "content": null,
                    "tool_calls": [{
                        "id": "chatcmpl-tool-1a2b3c",
                        "type": "function",
                        "function": {"name": "list_printers", "arguments": "{\"printer_id\": \"prn_1\"}"}
                    }]
                },
                "logprobs": null,
                "finish_reason": "tool_calls",
                "stop_reason": null
            }],
            "usage": {"prompt_tokens": 400, "total_tokens": 420, "completion_tokens": 20, "prompt_tokens_details": null},
            "prompt_logprobs": null
        }),
        // An OpenAI-style cloud: `refusal`, `annotations`, detailed usage.
        _ => json!({
            "id": "chatcmpl-B9MHDbslfkBeAs8l4bebGdFOJ6PeG",
            "object": "chat.completion",
            "created": 1_764_700_003,
            "model": "gpt-4.1-2025-04-14",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_abc123",
                        "type": "function",
                        "function": {"name": "list_printers", "arguments": "{\"printer_id\":\"prn_1\"}"}
                    }],
                    "refusal": null,
                    "annotations": []
                },
                "logprobs": null,
                "finish_reason": "tool_calls"
            }],
            "usage": {
                "prompt_tokens": 82,
                "completion_tokens": 17,
                "total_tokens": 99,
                "prompt_tokens_details": {"cached_tokens": 64, "audio_tokens": 0},
                "completion_tokens_details": {"reasoning_tokens": 0, "audio_tokens": 0}
            },
            "service_tier": "default",
            "system_fingerprint": null
        }),
    }
}

/// The call ID in [`tool_call`].
pub fn call_id(vendor: &str) -> &'static str {
    match vendor {
        "ollama" => "call_lz3m8m0q",
        "lm_studio" => "365174485",
        "vllm" => "chatcmpl-tool-1a2b3c",
        _ => "call_abc123",
    }
}

/// The reported (input, output) tokens of [`tool_call`].
pub fn tool_call_usage(vendor: &str) -> (u64, u64) {
    match vendor {
        "ollama" => (512, 18),
        "lm_studio" => (300, 20),
        "vllm" => (400, 20),
        _ => (82, 17),
    }
}

/// `vendor`'s plain text answer.
pub fn text(vendor: &str, text: &str) -> Value {
    let (model, extra) = match vendor {
        "ollama" => ("llama3.1:8b", json!({"system_fingerprint": "fp_ollama"})),
        "lm_studio" => ("qwen2.5-7b-instruct", json!({"stats": {}})),
        "vllm" => ("Qwen/Qwen2.5-7B-Instruct", json!({"prompt_logprobs": null})),
        _ => ("gpt-4.1-2025-04-14", json!({"service_tier": "default"})),
    };
    let mut body = json!({
        "id": "chatcmpl-text",
        "object": "chat.completion",
        "created": 1_764_700_010,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 600, "completion_tokens": 9, "total_tokens": 609}
    });
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        b.extend(e.clone());
    }
    body
}

/// A text answer with no `usage` block (some local servers).
pub fn text_without_usage(text: &str) -> Value {
    json!({
        "id": "chatcmpl-nousage",
        "object": "chat.completion",
        "created": 1_764_700_020,
        "model": "llama3.1:8b",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}]
    })
}

/// An answer calling `name` with `arguments` (a JSON string, as sent).
pub fn call(id: &str, name: &str, arguments: &str) -> Value {
    json!({
        "id": "chatcmpl-call",
        "object": "chat.completion",
        "created": 1_764_700_030,
        "model": "llama3.1:8b",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{"id": id, "type": "function", "function": {"name": name, "arguments": arguments}}]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110}
    })
}
