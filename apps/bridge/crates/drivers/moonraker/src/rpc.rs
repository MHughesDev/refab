//! Moonraker's WebSocket JSON-RPC 2.0, as far as the driver uses it.

use serde_json::{Value, json};

/// A request `{"jsonrpc":"2.0","method":…,"params":…,"id":…}`.
pub fn request(id: u64, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "method": method, "params": params, "id": id}).to_string()
}

/// `printer.objects.subscribe` for every attribute of `objects`.
pub fn subscribe(id: u64, objects: &[String]) -> String {
    let objs: serde_json::Map<String, Value> =
        objects.iter().map(|o| (o.clone(), Value::Null)).collect();
    request(id, "printer.objects.subscribe", json!({ "objects": objs }))
}

/// A message from Moonraker.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// The answer to one of our requests: its `result`, or the error's
    /// message.
    Response {
        id: u64,
        result: Result<Value, String>,
    },
    /// A notification (`notify_…`) and its params.
    Notification { method: String, params: Value },
    /// Anything else (not JSON, a request to us).
    Other,
}

pub fn parse(text: &str) -> Incoming {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Incoming::Other;
    };
    if let Some(method) = v.get("method").and_then(Value::as_str) {
        if v.get("id").is_some_and(|id| !id.is_null()) {
            return Incoming::Other;
        }
        return Incoming::Notification {
            method: method.to_owned(),
            params: v.get("params").cloned().unwrap_or(Value::Null),
        };
    }
    let Some(id) = v.get("id").and_then(Value::as_u64) else {
        return Incoming::Other;
    };
    let result = match (v.get("result"), v.get("error")) {
        (_, Some(err)) => Err(err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_owned()),
        (Some(r), None) => Ok(r.clone()),
        (None, None) => Ok(Value::Null),
    };
    Incoming::Response { id, result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn builds_and_parses() {
        let s = subscribe(7, &["webhooks".into(), "extruder".into()]);
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["method"], "printer.objects.subscribe");
        assert_eq!(v["id"], 7);
        assert!(v["params"]["objects"]["webhooks"].is_null());

        match parse(fixtures::SUBSCRIBE_VORON) {
            Incoming::Response {
                id: 1,
                result: Ok(r),
            } => {
                assert_eq!(r["status"]["webhooks"]["state"], "ready");
            }
            other => panic!("{other:?}"),
        }
        match parse(fixtures::NOTIFY_STATUS_PRINTING) {
            Incoming::Notification { method, params } => {
                assert_eq!(method, "notify_status_update");
                assert_eq!(params[0]["print_stats"]["state"], "printing");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            parse(
                r#"{"jsonrpc":"2.0","error":{"code":-32601,"message":"Method not found"},"id":3}"#
            ),
            Incoming::Response {
                id: 3,
                result: Err("Method not found".into())
            }
        );
        assert_eq!(parse("not json"), Incoming::Other);
    }
}
