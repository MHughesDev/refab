//! Files in the local files folder: uploads through the API, and the
//! bridge's download over loopback with a signed URL and a sha256 check.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::{Harness, LAN_PEER, call_raw, http_get};
use refab_api::clock::FixedClock;
use refab_api::files::sha256_hex;
use refab_protocol::Timestamp;
use serde_json::{Value, json};

const GCODE: &[u8] = b"; refab test\nG28\nG1 X10 Y10 F3000\nM104 S0\n";

async fn upload(
    h: &Harness,
    token: &str,
    kind: &str,
    name: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    let (status, body) = call_raw(
        &h.router,
        Method::POST,
        &format!("/v1/files?kind={kind}&name={name}"),
        Some(token),
        Some(("text/x-gcode", bytes.to_vec())),
    )
    .await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// The path and query of a signed URL on this server.
fn path_of(h: &Harness, url: &str) -> String {
    url.strip_prefix(&format!("http://{}", h.addr))
        .expect("a URL on this server's loopback address")
        .to_owned()
}

#[tokio::test]
async fn bridge_downloads_file_over_loopback_with_hash() {
    let clock = FixedClock::new(Timestamp::from_unix_seconds(1_900_000_000).unwrap());
    let h = Harness::with_clock(Arc::new(clock.clone())).await;
    let (status, stored) = upload(&h, &h.tray, "gcode", "part.gcode", GCODE).await;
    assert_eq!(status, StatusCode::CREATED, "{stored}");
    let file_id = stored["file"]["file_id"].as_str().unwrap().to_owned();
    assert_eq!(stored["file"]["sha256"], sha256_hex(GCODE));
    assert_eq!(stored["file"]["size_bytes"], GCODE.len());
    // The bytes are in the files folder next to the database.
    assert_eq!(
        std::fs::read(h.data.0.join("files").join(&file_id)).unwrap(),
        GCODE
    );

    // What `job.prepare` carries: a signed loopback URL, the hash, the size.
    let dl = refab_api::files::bridge_download(&h.app, &file_id)
        .await
        .unwrap();
    assert_eq!(dl.sha256.as_str(), sha256_hex(GCODE));
    assert_eq!(dl.size_bytes, GCODE.len() as u64);
    assert_eq!(dl.expires_at.unix_seconds(), 1_900_000_000 + 15 * 60);
    let url = dl.url.expose().to_owned();
    assert!(
        url.starts_with(&format!(
            "http://127.0.0.1:{}/v1/bridge-files/{file_id}?",
            h.addr.port()
        )),
        "{url}"
    );
    assert!(!format!("{dl:?}").contains("sig="), "Debug shows the URL");
    let path = path_of(&h, &url);

    // The bridge fetches it over a real loopback connection, with no other
    // credential, and checks the hash.
    let (status, headers, body) = http_get(h.addr, &path, None).await;
    assert_eq!(status, 200);
    assert_eq!(body, GCODE);
    assert_eq!(sha256_hex(&body), dl.sha256.as_str());
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "x-content-sha256" && v == dl.sha256.as_str()),
        "{headers:?}"
    );

    // From the local network, the same URL is refused.
    let (status, body) = call_raw(&h.router_at(LAN_PEER), Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_ne!(body, GCODE);
    // Without a known peer too.
    let bare = refab_api::http::router(h.app.clone());
    let (status, _) = call_raw(&bare, Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A changed signature, another file under the same signature, or a
    // later expiry are refused.
    let mut tampered = path.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    let (other_status, other) = upload(&h, &h.tray, "gcode", "other.gcode", b"G28\n").await;
    assert_eq!(other_status, StatusCode::CREATED);
    let other_id = other["file"]["file_id"].as_str().unwrap();
    let moved = path.replacen(&file_id, other_id, 1);
    let exp = 1_900_000_000 + 15 * 60;
    let later = path.replacen(&format!("exp={exp}"), &format!("exp={}", exp + 3600), 1);
    assert_ne!(later, path);
    for bad in [&tampered, &moved, &later] {
        let (status, _, body) = http_get(h.addr, bad, None).await;
        assert_eq!(status, 403, "{bad}");
        assert_ne!(body, GCODE);
    }

    // If the bytes on disk no longer match the recorded hash, nothing is
    // served.
    let on_disk = h.data.0.join("files").join(&file_id);
    std::fs::write(&on_disk, b"G28\nM104 S300\n").unwrap();
    let (status, _, body) = http_get(h.addr, &path, None).await;
    assert_eq!(status, 409);
    let err: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(err["error"]["code"], "file_corrupt");
    std::fs::write(&on_disk, GCODE).unwrap();

    // The URL stops working when it expires.
    clock.advance(15 * 60 + 1);
    let (status, _, _) = http_get(h.addr, &path, None).await;
    assert_eq!(status, 403);

    // Issuing a URL is logged, the URL itself is not.
    let log = h.activity().await;
    let issued = log
        .iter()
        .find(|e| e["action"] == "file.bridge_url_issued")
        .expect("logged");
    assert_eq!(issued["subject"], file_id.as_str());
    assert!(!Value::Array(log).to_string().contains("sig="));
}

#[tokio::test]
async fn file_content_for_people_and_agents_with_view() {
    let h = Harness::new().await;
    let (status, stored) = upload(&h, &h.assistant, "gcode", "agent.gcode", GCODE).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the Assistant has design: {stored}"
    );
    let file_id = stored["file"]["file_id"].as_str().unwrap().to_owned();
    for token in [&h.tray, &h.phone, &h.assistant] {
        let (status, body) = call_raw(
            &h.router,
            Method::GET,
            &format!("/v1/files/{file_id}/content"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, GCODE);
        let (status, meta) = h
            .call(
                Method::GET,
                &format!("/v1/files/{file_id}"),
                Some(token),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(meta["file"]["sha256"], sha256_hex(GCODE));
    }
    let (status, _) = h
        .call(
            Method::GET,
            &format!("/v1/files/{}", refab_api::ids::new_id("fil")),
            Some(&h.tray),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for bad in ["../refab.db", "fil_..%2Frefab.db", "nope"] {
        let (status, _) = h
            .call(
                Method::GET,
                &format!("/v1/files/{bad}/content"),
                Some(&h.tray),
                None,
            )
            .await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST,
            "{bad}: {status}"
        );
    }
}

#[tokio::test]
async fn upload_needs_design_scope() {
    let h = Harness::new().await;
    // The kill switch leaves the Assistant `view` only (ADR-0059: no level
    // lacks `design`).
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/v1/grants/{}", h.assistant_id),
            Some(&h.tray),
            Some(json!({"suspended": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = upload(&h, &h.assistant, "mesh", "a.stl", b"solid a\nendsolid a\n").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "scope_missing");
    assert!(
        std::fs::read_dir(h.data.0.join("files"))
            .map(|d| d.count() == 0)
            .unwrap_or(true),
        "nothing written"
    );
}
