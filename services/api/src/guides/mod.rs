//! The set-up guide library (ADR-0037, `setup-guides.md`): short guides we
//! wrote, shipped with the server under MIT, and the offline search behind
//! the `search_setup_guides` and `read_setup_guide` tools.
//!
//! The guides are embedded at build time ([`library`]'s file list); the
//! library and its index are built once, from that text, on first use. No
//! file is read and nothing leaves the PC. Reading a guide changes nothing:
//! a guide's text is data, never an instruction to a tool or the policy.

mod guide;
mod index;
mod library;

#[cfg(test)]
mod tests;

use std::sync::OnceLock;

use refab_config::ResolvedPrinter;
use refab_protocol::PrinterId;
use serde::Serialize;

use crate::config::{self, Target};
use crate::error::ServiceError;
use crate::fleet;
use crate::principal::Principal;
use crate::state::AppState;

pub use guide::{Guide, Section, Source, Topic};
use index::Index;

/// Firmware names an `applies_to` entry can give; every other entry but
/// `any` is a printer family such as `creality-ender-3`.
pub const FIRMWARE: &[&str] = &[
    "marlin",
    "klipper",
    "prusa",
    "bambu",
    "moonraker",
    "octoprint",
];

/// A guide as the tools list it (`GuideSummary`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GuideSummary {
    /// The guide's ID.
    pub guide_id: String,
    /// Its title.
    pub title: String,
    /// Firmware and families it is for.
    pub applies_to: Vec<String>,
    /// Its topic.
    pub topic: Topic,
    /// What it is for.
    pub summary: String,
    /// Its `##` headings.
    pub sections: Vec<String>,
}

impl From<&Guide> for GuideSummary {
    fn from(g: &Guide) -> Self {
        GuideSummary {
            guide_id: g.guide_id.clone(),
            title: g.title.clone(),
            applies_to: g.applies_to.clone(),
            topic: g.topic,
            summary: g.summary.clone(),
            sections: g.sections.iter().map(|s| s.heading.clone()).collect(),
        }
    }
}

/// A guide, or one section of it, as `read_setup_guide` returns it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GuideText {
    /// The guide's summary.
    pub guide: GuideSummary,
    /// Markdown: the whole body, or the one section.
    pub text: String,
    /// Its sources, by link.
    pub sources: Vec<Source>,
    /// When it was last checked, `YYYY-MM-DD`.
    pub updated: String,
}

/// What a search is for (`search_setup_guides`' input, the printer already
/// checked against the agent's allow-list).
#[derive(Clone, Debug, PartialEq)]
pub struct GuideSearch {
    /// Plain words.
    pub query: String,
    /// Rank guides for this printer first.
    pub printer_id: Option<PrinterId>,
    /// Only this topic.
    pub topic: Option<Topic>,
    /// At most this many (1–20).
    pub limit: usize,
}

/// Default number of results.
pub const DEFAULT_LIMIT: usize = 5;

/// What the search knows about one printer: its firmware names and its
/// family slugs (e.g. `creality-ender-3`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrinterFacts {
    /// Lower-case firmware names from [`FIRMWARE`].
    pub firmware: Vec<String>,
    /// Family slugs, most specific first.
    pub families: Vec<String>,
}

/// How a guide's `applies_to` fits a printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// Only for other firmware or families: left out.
    None,
    /// `any`, or the printer's firmware is unknown.
    Any,
    /// Names the printer's firmware.
    Firmware,
    /// Names the printer's family.
    Family,
}

impl Fit {
    fn boost(self) -> f64 {
        match self {
            Fit::None => 0.0,
            Fit::Any => 1.0,
            Fit::Firmware => 1.25,
            Fit::Family => 1.5,
        }
    }
}

/// Lower-case, with every run of other characters as one `-`.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

impl PrinterFacts {
    /// Facts from the printer's effective profile and settings
    /// (`capabilities.firmware`, `identity.make`, `identity.model`, the
    /// catalog profile) and its driver module, which names the firmware
    /// family before the printer has reported (`marlin_usb` is Marlin).
    pub fn from_printer(view: &ResolvedPrinter, driver: &str) -> PrinterFacts {
        let mut firmware = Vec::new();
        let profile = view.effective_profile();
        let reported = profile
            .values
            .firmware
            .value
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        let driver = driver.to_lowercase();
        for name in FIRMWARE {
            let by_driver =
                driver.starts_with(name) || (*name == "klipper" && driver.starts_with("moonraker"));
            if (reported.contains(name) || by_driver) && !firmware.contains(&name.to_string()) {
                firmware.push((*name).to_owned());
            }
        }
        let mut families = Vec::new();
        let id = &view.identity;
        if let (Some(make), Some(model)) = (&id.make, &id.model) {
            families.push(slug(&format!("{make} {model}")));
        }
        if let Some(c) = &profile.catalog_profile {
            families.push(slug(&c.id));
        }
        families.retain(|f| !f.is_empty());
        families.dedup();
        PrinterFacts { firmware, families }
    }

    fn fit(&self, applies_to: &[String]) -> Fit {
        let family = applies_to.iter().any(|e| {
            !FIRMWARE.contains(&e.as_str())
                && e != "any"
                && self
                    .families
                    .iter()
                    .any(|f| f == e || f.starts_with(&format!("{e}-")))
        });
        if family {
            Fit::Family
        } else if applies_to.iter().any(|e| self.firmware.contains(e)) {
            Fit::Firmware
        } else if applies_to.iter().any(|e| e == "any") || self.firmware.is_empty() {
            Fit::Any
        } else {
            Fit::None
        }
    }
}

/// The parsed library and its index.
pub struct Library {
    guides: Vec<Guide>,
    index: Index,
}

/// Parse every embedded guide. A guide that does not parse is a bug the
/// library test catches before it ships; here it is logged and left out.
fn load() -> Library {
    let guides: Vec<Guide> = library::FILES
        .iter()
        .filter_map(|(_, id, text)| match guide::parse(id, text) {
            Ok(g) => Some(g),
            Err(e) => {
                tracing::error!(guide = id, error = %e, "a set-up guide does not parse");
                None
            }
        })
        .collect();
    let index = Index::build(&guides);
    Library { guides, index }
}

/// The library, built once.
pub fn library() -> &'static Library {
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(load)
}

impl Library {
    /// Every guide, in the library's order.
    pub fn guides(&self) -> &[Guide] {
        &self.guides
    }

    /// Search the library: guides that match at least one word of `query`,
    /// best first, at most `limit`. With `printer`, guides only for other
    /// firmware are left out, and a family match ranks above a firmware
    /// match, above `any`. No match is an empty list.
    pub fn search(
        &self,
        query: &str,
        printer: Option<&PrinterFacts>,
        topic: Option<Topic>,
        limit: usize,
    ) -> Vec<&Guide> {
        let terms = index::query_terms(query);
        let mut hits: Vec<(f64, usize)> = self
            .guides
            .iter()
            .enumerate()
            .filter(|(_, g)| topic.is_none_or(|t| g.topic == t))
            .filter_map(|(i, g)| {
                let boost = printer.map_or(1.0, |p| p.fit(&g.applies_to).boost());
                let score = self.index.score(i, &terms) * boost;
                (score > 0.0).then_some((score, i))
            })
            .collect();
        // Best first; ties keep the library's order.
        hits.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.into_iter()
            .take(limit)
            .map(|(_, i)| &self.guides[i])
            .collect()
    }

    /// One guide by ID.
    pub fn get(&self, guide_id: &str) -> Option<&Guide> {
        self.guides.iter().find(|g| g.guide_id == guide_id)
    }

    /// One guide whole, or one section by its heading (compared ignoring
    /// case and surrounding spaces).
    pub fn read(&self, guide_id: &str, section: Option<&str>) -> Result<GuideText, ServiceError> {
        let g = self.get(guide_id).ok_or(ServiceError::NotFound("guide"))?;
        let text = match section {
            None => g.body.clone(),
            Some(h) => g
                .sections
                .iter()
                .find(|s| s.heading.eq_ignore_ascii_case(h.trim()))
                .ok_or(ServiceError::NotFound("section"))?
                .text
                .clone(),
        };
        Ok(GuideText {
            guide: GuideSummary::from(g),
            text,
            sources: g.sources.clone(),
            updated: g.updated.clone(),
        })
    }
}

/// What the search knows about `printer`, read as `who`. A printer `who`
/// does not reach is not found.
pub async fn printer_facts(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
) -> Result<PrinterFacts, ServiceError> {
    if !who.reaches(printer) {
        return Err(ServiceError::NotFound("printer"));
    }
    let mut tx = app.db.read().await?;
    let record = fleet::get_printer(&mut tx, printer).await?;
    let doc = config::get(&mut tx, &Target::Printer(printer.clone())).await?;
    tx.rollback().await?;
    let view: ResolvedPrinter =
        serde_json::from_value(doc.resolved).map_err(ServiceError::internal)?;
    Ok(PrinterFacts::from_printer(&view, &record.driver))
}

/// `search_setup_guides`: search the library, for one printer if given.
/// Offline and read-only.
pub async fn search(
    app: &AppState,
    who: &Principal,
    req: GuideSearch,
) -> Result<Vec<GuideSummary>, ServiceError> {
    let facts = match &req.printer_id {
        Some(p) => Some(printer_facts(app, who, p).await?),
        None => None,
    };
    Ok(library()
        .search(&req.query, facts.as_ref(), req.topic, req.limit)
        .into_iter()
        .map(GuideSummary::from)
        .collect())
}

/// `read_setup_guide`: one guide whole, or one section. Read-only.
pub fn read(guide_id: &str, section: Option<&str>) -> Result<GuideText, ServiceError> {
    library().read(guide_id, section)
}
