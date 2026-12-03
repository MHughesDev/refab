// The engine pack's built-in values (ADR-0043; `worker-protocol.md`,
// "Adding, updating and removing it"), checked the same way by `build.rs`
// (which fails the build on a bad value) and by the app. Plain Rust with no
// dependency, so `build.rs` can `include!` it.

/// The largest release file GitHub keeps: under 2 GiB (ADR-0036).
pub const MAX_PACK_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The engine pack's release file for `version`.
pub fn pack_file_name(version: &str) -> String {
    format!("Refab_{version}_engine-pack.zip")
}

/// Check the three values a release build sets (`REFAB_ENGINE_PACK_FILE`,
/// `_SIZE`, `_SHA256`): `Ok(None)` when none is set (or all are empty: a
/// development build, or a dry run without a pack); `Ok(Some((file, size,
/// sha256)))` when all three are good; `Err` with why otherwise.
pub fn check_built_in(
    file: Option<&str>,
    size: Option<&str>,
    sha256: Option<&str>,
    version: &str,
) -> Result<Option<(String, u64, String)>, String> {
    let (file, size, sha256) = match (non_empty(file), non_empty(size), non_empty(sha256)) {
        (None, None, None) => return Ok(None),
        (Some(f), Some(s), Some(h)) => (f, s, h),
        _ => {
            return Err(
                "REFAB_ENGINE_PACK_FILE, _SIZE and _SHA256 are set together or not at all".into(),
            );
        }
    };
    if file != pack_file_name(version) {
        return Err(format!(
            "REFAB_ENGINE_PACK_FILE is {file:?}; this version's pack is {:?}",
            pack_file_name(version)
        ));
    }
    let size: u64 = size
        .parse()
        .map_err(|_| format!("REFAB_ENGINE_PACK_SIZE is not a number: {size:?}"))?;
    if size == 0 || size >= MAX_PACK_BYTES {
        return Err(format!(
            "REFAB_ENGINE_PACK_SIZE is {size}: it must be above 0 and under 2 GiB"
        ));
    }
    let sha256 = sha256.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("REFAB_ENGINE_PACK_SHA256 is not 64 hex digits".into());
    }
    Ok(Some((file.to_owned(), size, sha256)))
}

/// A value that is set and not blank.
fn non_empty(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|v| !v.is_empty())
}
