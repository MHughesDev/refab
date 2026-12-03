//! The diagnostics file's redaction pass (`desktop-app.md`, "Save
//! diagnostics"; M4-01). Every string in the file goes through [`Redactor`]
//! before it is written, whatever part of the file it came from: the logs,
//! the configuration, the printers, the tray's facts.
//!
//! In this order:
//! 1. **Known values**: the names this install holds (printers, phones,
//!    agent grants, projects, files) and the PC's user and computer names,
//!    wherever they appear, become `<printer>`, `<phone>`, `<agent>`,
//!    `<project>`, `<file>`, `<user>` or `<pc>` (any letter case; values
//!    shorter than 3 characters are left, they would match ordinary text).
//! 2. **Windows paths with a user name**: `C:\Users\<name>\AppData\Local`
//!    becomes `%LOCALAPPDATA%`, `…\AppData\Roaming` `%APPDATA%`, and any
//!    other `C:\Users\<name>` `%USERPROFILE%` (`\`, `\\` or `/`).
//! 3. **Refab's credentials**: `rft.`, `rfa.`, `rfp.` and `refab://pair`
//!    runs.
//! 4. **Secret-shaped text**: what the server's log writer already masks
//!    (`crate::telemetry::redact`: bearer and basic values, JWTs,
//!    `token=`, `access_code=`, `api_key=`, `password=` and the other
//!    secret keys in `k=v`, `k: v` and `"k":"v"` forms, URL passwords),
//!    plus `X-Api-Key:`, `api-key`, `credential`, an `sk-…` key, and any
//!    run of 32 or more letters, digits, `_` and `-` holding both a letter
//!    and a digit (Moonraker and OctoPrint keys, hashes, long tokens).
//! 5. **Email addresses** become `<email>`.
//! 6. **IP addresses** become `<ip>`: every IPv6 address but `::1`, and
//!    every IPv4 address but loopback (127/8) and `0.0.0.0`. A four-part
//!    version number (`Marlin 2.0.8.2`) looks the same as an address, so a
//!    dotted quad is kept when it is directly after a letter (`v1.2.3.4`)
//!    or when its first part is one digit and no part has three, outside
//!    the private, link-local and shared ranges (every address Refab
//!    connects to or listens on is in those).
//! 7. **File names** with an extension Refab stores (`.gcode`, `.stl`,
//!    `.3mf`, photos, `.refab`, …) become `<file>`, and `name.local` host
//!    names `<host>.local`.
//!
//! The pass is plain string work with no regular expressions, and it is
//! idempotent: a second run changes nothing.

use std::net::{Ipv4Addr, Ipv6Addr};

/// Replaces a secret.
pub const SECRET: &str = "<redacted>";

/// What a known value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Printer,
    Phone,
    Agent,
    Project,
    File,
    User,
    Pc,
}

impl Kind {
    fn mark(self) -> &'static str {
        match self {
            Kind::Printer => "<printer>",
            Kind::Phone => "<phone>",
            Kind::Agent => "<agent>",
            Kind::Project => "<project>",
            Kind::File => "<file>",
            Kind::User => "<user>",
            Kind::Pc => "<pc>",
        }
    }
}

/// The shortest known value replaced.
const MIN_KNOWN: usize = 3;

/// Refab's credential prefixes (the tray's, the phones', the agents') and
/// the pairing QR payload.
const REFAB_PREFIXES: &[&str] = &["rft.", "rfa.", "rfp.", "refab://pair"];

/// Header and field names whose value is a secret, beyond the log
/// writer's.
const EXTRA_SECRET_KEYS: &[&str] = &["x-api-key", "api-key", "credential", "access-code"];

/// Extensions of files a person stores in Refab.
const FILE_EXTENSIONS: &[&str] = &[
    "gcode", "gco", "bgcode", "stl", "3mf", "obj", "step", "stp", "jpg", "jpeg", "png", "heic",
    "webp", "refab", "mcpb", "csv", "zip",
];

/// The redaction pass, with this install's known values.
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    /// Known values, longest first.
    known: Vec<(String, Kind)>,
}

impl Redactor {
    /// A pass with no known values.
    pub fn new() -> Self {
        Redactor::default()
    }

    /// Add a known value (ignored when shorter than 3 characters).
    pub fn know(&mut self, value: &str, kind: Kind) {
        let value = value.trim();
        if value.chars().count() < MIN_KNOWN || self.known.iter().any(|(v, _)| v == value) {
            return;
        }
        self.known.push((value.to_owned(), kind));
        self.known
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    }

    /// The PC's user and computer names, from the environment
    /// (`USERNAME`, `USERPROFILE`, `HOME`, `COMPUTERNAME`).
    pub fn know_this_pc(&mut self) {
        for var in ["USERNAME", "USER", "LOGNAME"] {
            if let Ok(v) = std::env::var(var) {
                self.know(&v, Kind::User);
            }
        }
        for var in ["USERPROFILE", "HOME"] {
            if let Ok(v) = std::env::var(var)
                && let Some(last) = v.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next()
            {
                self.know(last, Kind::User);
            }
        }
        if let Ok(v) = std::env::var("COMPUTERNAME") {
            self.know(&v, Kind::Pc);
        }
    }

    /// Redact one piece of text.
    pub fn text(&self, input: &str) -> String {
        let mut s = self.known_values(input);
        s = user_paths(&s);
        s = refab_credentials(&s);
        s = crate::telemetry::redact(&s);
        s = after_keys(&s, EXTRA_SECRET_KEYS);
        s = openai_style_keys(&s);
        s = long_runs(&s);
        s = emails(&s);
        s = ipv4(&s);
        s = ipv6(&s);
        s = file_names(&s);
        local_hosts(&s)
    }

    /// Redact every string in a JSON value, at any depth (object keys are
    /// Refab's own and kept).
    pub fn value(&self, v: &mut serde_json::Value) {
        use serde_json::Value;
        match v {
            Value::String(s) => *s = self.text(s),
            Value::Array(items) => items.iter_mut().for_each(|i| self.value(i)),
            Value::Object(map) => map.values_mut().for_each(|i| self.value(i)),
            _ => {}
        }
    }

    fn known_values(&self, s: &str) -> String {
        let mut out = s.to_owned();
        for (value, kind) in &self.known {
            out = replace_ci(&out, value, kind.mark());
        }
        out
    }
}

/// Replace every occurrence of `needle`, ignoring ASCII letter case.
fn replace_ci(haystack: &str, needle: &str, with: &str) -> String {
    let lower = haystack.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(i) = lower[pos..].find(&needle_lower) {
        let at = pos + i;
        out.push_str(&haystack[pos..at]);
        out.push_str(with);
        pos = at + needle_lower.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

fn is_sep(c: u8) -> bool {
    c == b'\\' || c == b'/'
}

/// Ends a path segment or a token.
fn ends_segment(c: u8) -> bool {
    is_sep(c)
        || c.is_ascii_whitespace()
        || matches!(
            c,
            b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'>' | b'<' | b'|'
        )
}

/// `[X:]\Users\<name>[\AppData\Local|Roaming]` → the environment variable.
fn user_paths(s: &str) -> String {
    let b = s.as_bytes();
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut search = 0;
    while let Some(i) = lower[search..].find("users") {
        let at = search + i;
        search = at + 5;
        // A separator before and after "users".
        if at == 0 || !is_sep(b[at - 1]) || at + 5 >= b.len() || !is_sep(b[at + 5]) {
            continue;
        }
        // Back over the separators, and a drive letter.
        let mut start = at;
        while start > 0 && is_sep(b[start - 1]) {
            start -= 1;
        }
        if start >= 2 && b[start - 1] == b':' && b[start - 2].is_ascii_alphabetic() {
            start -= 2;
            if start > 0 && b[start - 1].is_ascii_alphanumeric() {
                continue;
            }
        }
        if start < pos {
            continue;
        }
        // The user name.
        let mut name = at + 5;
        while name < b.len() && is_sep(b[name]) {
            name += 1;
        }
        let mut end = name;
        while end < b.len() && !ends_segment(b[end]) {
            end += 1;
        }
        if end == name {
            continue;
        }
        // `\AppData\Local` or `\AppData\Roaming` after it.
        let mut replacement = "%USERPROFILE%";
        let mut j = end;
        while j < b.len() && is_sep(b[j]) {
            j += 1;
        }
        if lower[j..].starts_with("appdata") {
            let mut k = j + 7;
            if k < b.len() && is_sep(b[k]) {
                while k < b.len() && is_sep(b[k]) {
                    k += 1;
                }
                for (dir, var) in [
                    ("locallow", ""),
                    ("local", "%LOCALAPPDATA%"),
                    ("roaming", "%APPDATA%"),
                ] {
                    let after = k + dir.len();
                    if lower[k..].starts_with(dir) && (after == b.len() || ends_segment(b[after])) {
                        if !var.is_empty() {
                            replacement = var;
                            end = after;
                        }
                        break;
                    }
                }
            }
        }
        out.push_str(&s[pos..start]);
        out.push_str(replacement);
        pos = end;
        search = end;
    }
    out.push_str(&s[pos..]);
    out
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '-' | '_' | '.' | '~' | '+' | '/' | '=' | '%' | '?' | '&' | ':'
        )
}

/// `rft.…`, `rfa.…`, `rfp.…`, `refab://pair…` → `<redacted>`.
fn refab_credentials(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let next = REFAB_PREFIXES
            .iter()
            .filter_map(|p| rest.find(p).map(|i| (i, p.len())))
            .min_by_key(|(i, _)| *i);
        let Some((start, len)) = next else {
            out.push_str(rest);
            return out;
        };
        let inside_word = rest[..start]
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back())
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let tail = &rest[start + len..];
        let run = tail.find(|c: char| !is_token_char(c)).unwrap_or(tail.len());
        if inside_word || run == 0 {
            out.push_str(&rest[..start + len]);
            rest = tail;
        } else {
            out.push_str(&rest[..start]);
            out.push_str(SECRET);
            rest = &tail[run..];
        }
    }
}

/// `key: value`, `key=value`, `"key":"value"` for each of `keys` (any
/// letter case) → the value masked.
fn after_keys(s: &str, keys: &[&str]) -> String {
    let lower = s.to_ascii_lowercase();
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while i < s.len() {
        let hit = keys.iter().find(|k| {
            lower[i..].starts_with(*k)
                && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
        });
        let Some(k) = hit else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let mut j = i + k.len();
        // The rest of a longer name (`x-api-key-v2`), quotes, spaces.
        while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'_' | b'-')) {
            j += 1;
        }
        while j < b.len() && matches!(b[j], b'"' | b'\'' | b' ') {
            j += 1;
        }
        if j < b.len() && matches!(b[j], b'=' | b':') {
            j += 1;
            while j < b.len() && matches!(b[j], b' ' | b'"' | b'\'') {
                j += 1;
            }
            let end = s[j..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']' | ')' | ';')
                })
                .map_or(s.len(), |e| j + e);
            if end > j && !s[j..end].starts_with(SECRET) && !s[j..end].starts_with('<') {
                out.push_str(&s[pos..j]);
                out.push_str(SECRET);
                pos = end;
                i = end;
                continue;
            }
        }
        i += k.len();
    }
    out.push_str(&s[pos..]);
    out
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// `sk-…` (OpenAI-style and Anthropic keys) at the start of a word.
fn openai_style_keys(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("sk-") {
        let inside_word = rest[..i]
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back())
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let tail = &rest[i + 3..];
        let run = tail.find(|c: char| !is_key_char(c)).unwrap_or(tail.len());
        if inside_word || run < 8 {
            out.push_str(&rest[..i + 3]);
            rest = tail;
        } else {
            out.push_str(&rest[..i]);
            out.push_str(SECRET);
            rest = &tail[run..];
        }
    }
    out.push_str(rest);
    out
}

/// Runs of 32 or more key characters with a letter and a digit.
fn long_runs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run_start: Option<usize> = None;
    let flush = |out: &mut String, run: &str| {
        let long = run.len() >= 32
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic());
        out.push_str(if long { SECRET } else { run });
    };
    for (i, c) in s.char_indices() {
        if is_key_char(c) {
            run_start.get_or_insert(i);
        } else {
            if let Some(st) = run_start.take() {
                flush(&mut out, &s[st..i]);
            }
            out.push(c);
        }
    }
    if let Some(st) = run_start {
        flush(&mut out, &s[st..]);
    }
    out
}

/// `local@domain.tld` → `<email>`.
fn emails(s: &str) -> String {
    let b = s.as_bytes();
    let local_char =
        |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-');
    let domain_char = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut search = 0;
    while let Some(i) = s[search..].find('@') {
        let at = search + i;
        search = at + 1;
        let mut start = at;
        while start > pos && local_char(b[start - 1]) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < b.len() && domain_char(b[end]) {
            end += 1;
        }
        let domain = s[at + 1..end].trim_end_matches(['.', '-']);
        let end = at + 1 + domain.len();
        let tld_ok = domain.rsplit_once('.').is_some_and(|(host, tld)| {
            !host.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
        });
        if start == at || !tld_ok {
            continue;
        }
        out.push_str(&s[pos..start]);
        out.push_str("<email>");
        pos = end;
        search = end;
    }
    out.push_str(&s[pos..]);
    out
}

/// Whether a dotted quad is kept: loopback, unspecified, or shaped like a
/// version number outside the ranges Refab uses.
fn keep_ipv4(ip: Ipv4Addr, text: &str) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    let o = ip.octets();
    let private =
        ip.is_private() || ip.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]));
    let version_like = text.split('.').next().is_some_and(|f| f.len() == 1)
        && text.split('.').all(|p| p.len() <= 2);
    !private && version_like
}

/// Dotted quads → `<ip>` (see the module's rule 6).
fn ipv4(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && (b[i - 1].is_ascii_digit() || b[i - 1] == b'.')) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
            end += 1;
        }
        let text = s[i..end].trim_end_matches('.');
        let stop = i + text.len();
        let after_letter = i > 0 && (b[i - 1].is_ascii_alphabetic() || b[i - 1] == b'_');
        let before_word = stop < b.len() && (b[stop].is_ascii_alphabetic() || b[stop] == b'_');
        if text.split('.').count() == 4
            && !after_letter
            && !before_word
            && let Ok(ip) = text.parse::<Ipv4Addr>()
            && !keep_ipv4(ip, text)
        {
            out.push_str(&s[pos..i]);
            out.push_str("<ip>");
            pos = stop;
        }
        i = end;
    }
    out.push_str(&s[pos..]);
    out
}

/// IPv6 addresses (with an optional `%zone`) → `<ip>`, but `::1`.
fn ipv6(s: &str) -> String {
    let b = s.as_bytes();
    let part = |c: u8| c.is_ascii_hexdigit() || c == b':' || c == b'.';
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while i < b.len() {
        if !part(b[i])
            || (i > 0 && (part(b[i - 1]) || b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
        {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < b.len() && part(b[end]) {
            end += 1;
        }
        let mut text = s[i..end].trim_end_matches('.');
        // A trailing `:` (`fe80::1:` before a port) is not part of it.
        let mut stop = i + text.len();
        let mut zone_end = stop;
        if zone_end < b.len() && b[zone_end] == b'%' {
            zone_end += 1;
            while zone_end < b.len() && (b[zone_end].is_ascii_alphanumeric() || b[zone_end] == b'_')
            {
                zone_end += 1;
            }
        }
        let next_is_word =
            zone_end < b.len() && (b[zone_end].is_ascii_alphanumeric() || b[zone_end] == b'_');
        let mut parsed = text.contains(':') && !next_is_word && text.parse::<Ipv6Addr>().is_ok();
        if !parsed && text.ends_with(':') && !next_is_word {
            text = text.trim_end_matches(':');
            stop = i + text.len();
            zone_end = stop;
            parsed = text.contains(':') && text.parse::<Ipv6Addr>().is_ok();
        }
        if parsed
            && let Ok(ip) = text.parse::<Ipv6Addr>()
            && !ip.is_loopback()
            && !ip.is_unspecified()
        {
            out.push_str(&s[pos..i]);
            out.push_str("<ip>");
            pos = zone_end;
        }
        i = end.max(zone_end);
    }
    out.push_str(&s[pos..]);
    out
}

/// `name.gcode` and the other stored extensions → `<file>`.
fn file_names(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'.' {
            i += 1;
            continue;
        }
        let mut ext_end = i + 1;
        while ext_end < b.len() && b[ext_end].is_ascii_alphanumeric() {
            ext_end += 1;
        }
        let ext = s[i + 1..ext_end].to_ascii_lowercase();
        let mut start = i;
        while start > pos
            && !ends_segment(b[start - 1])
            && b[start - 1] != b'='
            && b[start - 1] != b':'
        {
            start -= 1;
        }
        if start < i && FILE_EXTENSIONS.contains(&ext.as_str()) && !s[start..i].ends_with('>') {
            out.push_str(&s[pos..start]);
            out.push_str("<file>");
            pos = ext_end;
        }
        i = ext_end.max(i + 1);
    }
    out.push_str(&s[pos..]);
    out
}

/// `name.local` → `<host>.local`.
fn local_hosts(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut search = 0;
    while let Some(i) = s[search..].find(".local") {
        let at = search + i;
        search = at + 6;
        let after = at + 6;
        if after < b.len() && (b[after].is_ascii_alphanumeric() || b[after] == b'_') {
            continue;
        }
        let mut start = at;
        while start > pos && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'-') {
            start -= 1;
        }
        if start == at || s[start..at].starts_with('<') {
            continue;
        }
        out.push_str(&s[pos..start]);
        out.push_str("<host>");
        pos = at;
    }
    out.push_str(&s[pos..]);
    out
}
