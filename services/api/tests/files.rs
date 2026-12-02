//! Files: presigned upload and download through the local object store
//! (the S3 backend's signing is unit-tested in `files`).

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::Harness;
use http_body_util::BodyExt;
use refab_api::clock::FixedClock;
use refab_protocol::Timestamp;
use serde_json::json;
use tower::ServiceExt;

const PUBLIC_URL: &str = "http://api.refab.test";

/// Send raw bytes to a presigned URL served by the router.
async fn fetch(router: &Router, method: Method, url: &str, body: &[u8]) -> (StatusCode, Vec<u8>) {
    let path = url.strip_prefix(PUBLIC_URL).expect("a URL on the API");
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::from(body.to_vec()))
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes)
}

/// Change one character of the `sig` parameter.
fn tamper(url: &str) -> String {
    let mut s = url.to_owned();
    let last = s.pop().unwrap();
    s.push(if last == '0' { '1' } else { '0' });
    s
}

#[tokio::test]
async fn presigned_upload_and_download() {
    let Some(mut h) = Harness::new().await else {
        return;
    };
    let clock = FixedClock::new(Timestamp::from_unix_seconds(1_900_000_000).unwrap());
    h.app.clock = Arc::new(clock.clone());
    h.router = refab_api::http::router(h.app.clone());
    let (token, account, _) = h.sign_up("files").await;
    let (other, _, _) = h.sign_up("files_other").await;

    let (status, upload) = h
        .call(
            Method::POST,
            "/v1/files",
            Some(&token),
            Some(json!({"kind": "mesh", "name": "bracket.stl", "content_type": "model/stl"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{upload}");
    let file_id = upload["file_id"].as_str().unwrap().to_owned();
    let put_url = upload["url"].as_str().unwrap().to_owned();
    assert_eq!(upload["method"], "PUT");
    assert_eq!(upload["expires_at"], 1_900_000_000 + 15 * 60);
    assert!(
        put_url.contains(account.as_str()),
        "keys are per account: {put_url}"
    );

    // Nothing to download or complete yet.
    let (status, _) = h
        .call(
            Method::GET,
            &format!("/v1/files/{file_id}/download"),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let complete = format!("/v1/files/{file_id}/complete");
    let (status, _) = h.call(Method::POST, &complete, Some(&token), None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The signature binds method, key and expiry.
    let data = b"solid bracket\nendsolid bracket\n";
    let (status, _) = h_fetch(&h, Method::PUT, &tamper(&put_url), data).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h_fetch(&h, Method::GET, &put_url, b"").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a PUT URL does not download");
    let moved = put_url.replacen(&file_id, &refab_api::ids::new_id("fil"), 1);
    let (status, _) = h_fetch(&h, Method::PUT, &moved, data).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the signature is for one key"
    );

    let (status, _) = h_fetch(&h, Method::PUT, &put_url, data).await;
    assert_eq!(status, StatusCode::OK);
    let (status, done) = h.call(Method::POST, &complete, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["file"]["status"], "uploaded");
    assert_eq!(done["file"]["size_bytes"], data.len());

    let (status, download) = h
        .call(
            Method::GET,
            &format!("/v1/files/{file_id}/download"),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{download}");
    assert_eq!(download["method"], "GET");
    let get_url = download["url"].as_str().unwrap().to_owned();
    let (status, bytes) = h_fetch(&h, Method::GET, &get_url, b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, data);
    let (status, _) = h_fetch(&h, Method::PUT, &get_url, b"overwrite").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a GET URL does not upload");

    // Another account sees no such file.
    for path in [
        format!("/v1/files/{file_id}"),
        format!("/v1/files/{file_id}/download"),
    ] {
        let (status, _) = h.call(Method::GET, &path, Some(&other), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    // URLs stop working when they expire.
    clock.advance(15 * 60 + 1);
    let (status, _) = h_fetch(&h, Method::GET, &get_url, b"").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h_fetch(&h, Method::PUT, &put_url, data).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

async fn h_fetch(h: &Harness, method: Method, url: &str, body: &[u8]) -> (StatusCode, Vec<u8>) {
    fetch(&h.router, method, url, body).await
}

#[tokio::test]
async fn upload_needs_design_scope() {
    let Some(h) = Harness::new().await else {
        return;
    };
    let user = common::subject("files_scope");
    let human = h.keys.human(&user);
    let (status, _) = h.call(Method::GET, "/v1/me", Some(&human), None).await;
    assert_eq!(status, StatusCode::OK);
    // The person narrows the Assistant to `view`.
    let (_, grants) = h.call(Method::GET, "/v1/grants", Some(&human), None).await;
    let agent = grants["grants"][0]["agent_id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(&human),
            Some(json!({"scopes": ["view"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let assistant = h.keys.agent(&user, refab_api::auth::ASSISTANT_CLIENT_ID);
    let (status, body) = h
        .call(
            Method::POST,
            "/v1/files",
            Some(&assistant),
            Some(json!({"kind": "mesh", "name": "a.stl"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "scope_missing");
}
