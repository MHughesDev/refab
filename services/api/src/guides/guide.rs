//! One guide: its front matter and its sections (`setup-guides.md`, "What
//! a guide is"), parsed from the embedded Markdown.
//!
//! The front matter is the small subset of YAML the spec's fields need:
//! `key: value` lines, a flow list (`[a, b]`) for `applies_to`, and a block
//! list of `title`/`url` pairs for `sources`. Values are plain scalars
//! without `: `, ` #` or a leading YAML indicator, so the block is also
//! valid YAML for any other reader. Anything else is an error, which the
//! library test turns into a failure before a guide can ship.

use serde::{Deserialize, Serialize};

/// The topics a guide can be filed under (`GuideTopic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    /// First set-up of a printer.
    FirstSetup,
    /// Bed levelling.
    Levelling,
    /// Nozzles and hotends.
    NozzleAndHotend,
    /// Extruder steps and flow.
    ExtruderAndFlow,
    /// Heater PID tuning.
    PidTuning,
    /// Z offset and the first layer.
    FirstLayer,
    /// Bed surfaces.
    BedSurfaces,
    /// Filaments.
    Materials,
    /// Faults, step by step.
    Faults,
    /// Firmware.
    Firmware,
    /// Routine maintenance.
    Maintenance,
}

impl Topic {
    /// Every topic, in the spec's order.
    pub const ALL: [Topic; 11] = [
        Topic::FirstSetup,
        Topic::Levelling,
        Topic::NozzleAndHotend,
        Topic::ExtruderAndFlow,
        Topic::PidTuning,
        Topic::FirstLayer,
        Topic::BedSurfaces,
        Topic::Materials,
        Topic::Faults,
        Topic::Firmware,
        Topic::Maintenance,
    ];

    /// The topic's name, as in front matter and the tools' schemas.
    pub fn name(self) -> &'static str {
        match self {
            Topic::FirstSetup => "first_setup",
            Topic::Levelling => "levelling",
            Topic::NozzleAndHotend => "nozzle_and_hotend",
            Topic::ExtruderAndFlow => "extruder_and_flow",
            Topic::PidTuning => "pid_tuning",
            Topic::FirstLayer => "first_layer",
            Topic::BedSurfaces => "bed_surfaces",
            Topic::Materials => "materials",
            Topic::Faults => "faults",
            Topic::Firmware => "firmware",
            Topic::Maintenance => "maintenance",
        }
    }

    fn parse(s: &str) -> Option<Topic> {
        Topic::ALL.into_iter().find(|t| t.name() == s)
    }
}

/// A page a guide was checked against, by link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
    /// Its title.
    pub title: String,
    /// Its `https://` address.
    pub url: String,
}

/// One `##` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// The heading, without `## `.
    pub heading: String,
    /// The section's Markdown, heading line included.
    pub text: String,
}

/// A parsed guide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guide {
    /// The file name without `.md`.
    pub guide_id: String,
    /// `title`.
    pub title: String,
    /// `applies_to`.
    pub applies_to: Vec<String>,
    /// `topic`.
    pub topic: Topic,
    /// `summary`.
    pub summary: String,
    /// `updated`, `YYYY-MM-DD`.
    pub updated: String,
    /// `sources`.
    pub sources: Vec<Source>,
    /// The Markdown after the front matter.
    pub body: String,
    /// Its `##` sections, in order.
    pub sections: Vec<Section>,
}

/// Longest guide, in words of the body (`setup-guides.md`: "at most about
/// 1 500 words").
pub const MAX_WORDS: usize = 1500;

const FIELDS: [&str; 7] = [
    "title",
    "applies_to",
    "topic",
    "summary",
    "updated",
    "sources",
    "licence",
];

/// Is `s` a valid guide ID or `applies_to` entry: 1–80 of `[a-z0-9-]`?
pub fn is_slug(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// A plain YAML scalar we accept: non-empty, no `: ` or ` #`, no leading
/// indicator or space, no trailing space or colon.
fn plain(value: &str, field: &str) -> Result<String, String> {
    let bad_start = value.starts_with([
        '[', ']', '{', '}', ',', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '-', '?',
        ':', ' ',
    ]);
    if value.is_empty()
        || bad_start
        || value.contains(": ")
        || value.contains(" #")
        || value.ends_with([' ', ':'])
    {
        return Err(format!("{field}: not a plain one-line value"));
    }
    Ok(value.to_owned())
}

fn length(value: String, field: &str, max: usize) -> Result<String, String> {
    let n = value.chars().count();
    if n == 0 || n > max {
        return Err(format!("{field}: {n} characters, must be 1 to {max}"));
    }
    Ok(value)
}

fn date(value: &str) -> Result<String, String> {
    let b = value.as_bytes();
    let shape = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape || value.parse::<jiff::civil::Date>().is_err() {
        return Err("updated: must be a date YYYY-MM-DD".into());
    }
    Ok(value.to_owned())
}

fn flow_list(value: &str) -> Result<Vec<String>, String> {
    let inner = value
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or("applies_to: must be a list like [marlin, creality-ender-3]")?;
    let items: Vec<String> = inner.split(',').map(|s| s.trim().to_owned()).collect();
    if items.is_empty() || items.iter().any(|s| !is_slug(s)) {
        return Err("applies_to: each entry is 1 to 80 of a-z 0-9 -".into());
    }
    let mut seen = items.clone();
    seen.sort();
    seen.dedup();
    if seen.len() != items.len() {
        return Err("applies_to: an entry is repeated".into());
    }
    Ok(items)
}

/// Parse one guide file. `guide_id` is its file name without `.md`.
pub fn parse(guide_id: &str, text: &str) -> Result<Guide, String> {
    if !is_slug(guide_id) {
        return Err(format!(
            "guide_id {guide_id:?}: must be 1 to 80 of a-z 0-9 -"
        ));
    }
    // Windows checkouts may turn line endings into CRLF.
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or("the file must start with a --- front-matter line")?;
    let (front, body) = rest
        .split_once("\n---\n")
        .ok_or("the front matter must end with a --- line")?;

    let mut title = None;
    let mut applies_to = None;
    let mut topic = None;
    let mut summary = None;
    let mut updated = None;
    let mut sources: Option<Vec<Source>> = None;
    let mut licence = None;
    let mut seen: Vec<&str> = Vec::new();
    let mut lines = front.lines().peekable();
    while let Some(line) = lines.next() {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("front matter line {line:?}: expected key: value"))?;
        if !FIELDS.contains(&key) {
            return Err(format!("front matter: unknown field {key:?}"));
        }
        if seen.contains(&key) {
            return Err(format!("front matter: {key} given twice"));
        }
        seen.push(key);
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "title" => title = Some(length(plain(value, key)?, key, 80)?),
            "summary" => summary = Some(length(plain(value, key)?, key, 300)?),
            "applies_to" => applies_to = Some(flow_list(value)?),
            "topic" => {
                topic = Some(Topic::parse(value).ok_or(format!("topic: unknown {value:?}"))?);
            }
            "updated" => updated = Some(date(value)?),
            "licence" => {
                if value != "MIT" {
                    return Err("licence: must be MIT".into());
                }
                licence = Some(());
            }
            "sources" => {
                if !value.is_empty() {
                    return Err("sources: must be a list of title and url".into());
                }
                let mut list = Vec::new();
                while let Some(item) = lines.next_if(|l| l.starts_with("  ")) {
                    let t = item
                        .strip_prefix("  - title: ")
                        .ok_or("sources: each item starts with \"  - title: \"")?;
                    let u = lines
                        .next()
                        .and_then(|l| l.strip_prefix("    url: "))
                        .ok_or("sources: each title is followed by \"    url: \"")?;
                    let url = plain(u, "sources.url")?;
                    if !url.starts_with("https://") || url.contains(char::is_whitespace) {
                        return Err(format!("sources.url {url:?}: must be an https:// link"));
                    }
                    list.push(Source {
                        title: length(plain(t, "sources.title")?, "sources.title", 200)?,
                        url,
                    });
                }
                if list.is_empty() {
                    return Err("sources: at least one source".into());
                }
                sources = Some(list);
            }
            _ => unreachable!("checked against FIELDS"),
        }
    }
    let missing = |f: &str| format!("front matter: {f} is missing");
    licence.ok_or_else(|| missing("licence"))?;

    let body = body.trim().to_owned();
    let sections = sections(&body)?;
    if sections.is_empty() {
        return Err("the body has no ## section".into());
    }
    let words = body.split_whitespace().count();
    if words > MAX_WORDS {
        return Err(format!(
            "the body has {words} words; split guides over {MAX_WORDS}"
        ));
    }
    Ok(Guide {
        guide_id: guide_id.to_owned(),
        title: title.ok_or_else(|| missing("title"))?,
        applies_to: applies_to.ok_or_else(|| missing("applies_to"))?,
        topic: topic.ok_or_else(|| missing("topic"))?,
        summary: summary.ok_or_else(|| missing("summary"))?,
        updated: updated.ok_or_else(|| missing("updated"))?,
        sources: sources.ok_or_else(|| missing("sources"))?,
        body,
        sections,
    })
}

/// Split the body at its `## ` headings. Text before the first heading is
/// not allowed (it would belong to no section), and headings are unique so
/// `read_setup_guide` can find one.
fn sections(body: &str) -> Result<Vec<Section>, String> {
    let mut out: Vec<Section> = Vec::new();
    for line in body.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let heading = h.trim().to_owned();
            if heading.is_empty() || heading.chars().count() > 80 {
                return Err(format!("heading {heading:?}: must be 1 to 80 characters"));
            }
            if out.iter().any(|s| s.heading.eq_ignore_ascii_case(&heading)) {
                return Err(format!("heading {heading:?} is repeated"));
            }
            out.push(Section {
                heading,
                text: format!("{line}\n"),
            });
        } else if line.starts_with("# ") {
            return Err("use ## headings, not #".into());
        } else if let Some(s) = out.last_mut() {
            s.text.push_str(line);
            s.text.push('\n');
        } else if !line.trim().is_empty() {
            return Err("text before the first ## heading".into());
        }
    }
    for s in &mut out {
        s.text = s.text.trim_end().to_owned();
    }
    Ok(out)
}
