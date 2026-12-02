//! The phone-pairing QR code as an SVG image (safety policy, "Pairing a
//! phone"). The payload holds a one-time code: it is rendered here and only
//! the picture goes to the window; the payload is never logged.

use qrcode::QrCode;
use qrcode::render::svg;
use refab_bridge_core::protocol::Secret;

/// The payload as an SVG image.
pub fn svg(payload: &Secret) -> Option<String> {
    let code = QrCode::new(payload.expose().as_bytes()).ok()?;
    Some(
        code.render::<svg::Color<'_>>()
            .min_dimensions(240, 240)
            .quiet_zone(true)
            .build(),
    )
}

/// The address the phone will connect to, from the payload's `a=` (not a
/// secret), for the window to show.
pub fn address(payload: &Secret) -> Option<String> {
    let query = payload.expose().strip_prefix("refab://pair?")?;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("a="))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_an_svg_and_reads_the_address() {
        let payload = Secret::new(format!(
            "refab://pair?v=1&a=192.168.1.20:47101&c={}&f={}",
            "0f".repeat(16),
            "ab".repeat(32)
        ));
        let image = svg(&payload).unwrap();
        assert!(image.contains("<svg"), "{image}");
        assert!(!image.contains(&"0f".repeat(16)));
        assert_eq!(address(&payload).as_deref(), Some("192.168.1.20:47101"));
        assert_eq!(address(&Secret::new("other")), None);
    }
}
