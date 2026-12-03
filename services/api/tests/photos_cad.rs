//! The Photos → CAD wiring (P1-18): the scale card's PDF route and the
//! engine pack's `engine.json` as the pack writes it and the server and
//! the worker read it.

mod common;

use axum::http::{Method, StatusCode};
use common::{Harness, call_raw};

#[tokio::test]
async fn scale_card_pdf_served_for_a4_and_letter() {
    let h = Harness::new().await;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../workers/src/refab_workers/photogrammetry/scale_card");
    for (query, file) in [
        ("?paper=a4", "scale-card-v1-a4.pdf"),
        ("?paper=letter", "scale-card-v1-letter.pdf"),
        ("", "scale-card-v1-a4.pdf"),
    ] {
        let committed = std::fs::read(dir.join(file)).unwrap();
        for token in [&h.phone, &h.tray, &h.assistant] {
            let (status, body) = call_raw(
                &h.router,
                Method::GET,
                &format!("/v1/scale-card.pdf{query}"),
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert!(body.starts_with(b"%PDF-"), "{query}");
            assert_eq!(body, committed, "{query} serves {file}");
        }
    }
    let (status, _) = call_raw(
        &h.router,
        Method::GET,
        "/v1/scale-card.pdf?paper=a3",
        Some(&h.phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call_raw(&h.router, Method::GET, "/v1/scale-card.pdf", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
