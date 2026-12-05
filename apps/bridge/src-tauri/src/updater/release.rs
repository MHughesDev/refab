//! What `latest.json` announces (`releases.md`, "The release workflow",
//! step 6), where it is read from, and version order.

use serde::Serialize;

/// The repository whose latest release this build updates from, unless
/// the build sets `REFAB_UPDATE_REPOSITORY` (`owner/repo`), so a fork can
/// serve its own updates (`releases.md`, "Updates").
pub const DEFAULT_REPOSITORY: &str = "MHughesDev/refab";

/// `owner/repo` for this build.
pub fn repository() -> &'static str {
    match option_env!("REFAB_UPDATE_REPOSITORY") {
        Some(r) if valid_repository(r) => r,
        _ => DEFAULT_REPOSITORY,
    }
}

fn valid_repository(r: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    matches!(r.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

/// The one endpoint the updater reads, built in at compile time.
pub fn endpoint() -> String {
    format!(
        "https://github.com/{}/releases/latest/download/latest.json",
        repository()
    )
}

/// The platform key in `latest.json`.
pub const PLATFORM: &str = "windows-x86_64";

/// A release `latest.json` announces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Release {
    /// `X.Y.Z`.
    pub version: String,
    /// The first lines of the release notes.
    pub notes: String,
    /// When it was published (RFC 3339), if given.
    pub pub_date: Option<String>,
    /// The installer's URL.
    #[serde(skip)]
    pub url: String,
    /// The `.sig` text (base64 of the minisign signature).
    #[serde(skip)]
    pub signature: String,
}

/// `X.Y.Z`, compared as numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// `X.Y.Z` (a leading `v` is allowed); anything else is `None`.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches('v');
        let mut parts = s.split('.');
        let mut next = || -> Option<u32> {
            let p = parts.next()?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Whether `candidate` is newer than `current`. No downgrade through the
/// updater: an older or equal version, or one that does not parse, is not.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Some(c), Some(now)) => c > now,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"), "no downgrade");
        assert!(!is_newer("0.2.0-beta", "0.1.0"));
        assert!(!is_newer("0.2", "0.1.0"));
        assert_eq!(Version::parse("v1.2.3"), Some(Version(1, 2, 3)));
    }

    #[test]
    fn the_endpoint_is_the_latest_release_of_the_repository() {
        assert_eq!(
            endpoint(),
            format!(
                "https://github.com/{}/releases/latest/download/latest.json",
                repository()
            )
        );
        assert!(valid_repository("MHughesDev/refab"));
        assert!(!valid_repository("evil.example/x/y"));
        assert!(!valid_repository("no-slash"));
    }
}
