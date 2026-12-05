//! The search index (`setup-guides.md`, "How the tools search them"):
//! plain word matching over each guide's title, summary, section headings
//! and body, weighted in that order. Words are lower-cased, stop words are
//! dropped and a simple English stemmer folds "levelling", "leveling",
//! "levelled" and "level" together. No network, no model, no file.

use std::collections::{HashMap, HashSet};

use super::guide::Guide;

/// Weights of the fields, highest first.
const TITLE: f64 = 4.0;
const SUMMARY: f64 = 3.0;
const HEADINGS: f64 = 2.0;
const BODY: f64 = 1.0;

/// Words too common to tell guides apart.
const STOP_WORDS: &[&str] = &[
    "a", "about", "after", "all", "also", "an", "and", "any", "are", "as", "at", "be", "before",
    "by", "can", "do", "does", "each", "for", "from", "get", "has", "have", "how", "i", "if", "in",
    "into", "is", "it", "its", "me", "my", "of", "on", "or", "our", "should", "so", "some", "than",
    "that", "the", "them", "then", "there", "these", "this", "to", "up", "use", "was", "we",
    "what", "when", "which", "why", "will", "with", "you", "your",
];

/// Fold a word to its stem. Applied the same way to guides and queries, so
/// it only has to be consistent, not linguistically right.
fn stem(word: &str) -> String {
    let mut w = word.to_owned();
    if w.len() <= 3 {
        return w;
    }
    if let Some(s) = w.strip_suffix("ies")
        && s.len() >= 3
    {
        w = format!("{s}y");
    } else if w.ends_with('s')
        && !w.ends_with("ss")
        && !w.ends_with("us")
        && !w.ends_with("is")
        && w.len() > 4
    {
        w.pop();
    }
    for suffix in ["ing", "ed"] {
        if let Some(s) = w.strip_suffix(suffix)
            && s.len() >= 3
        {
            w = s.to_owned();
            break;
        }
    }
    // "levell" (from "levelling") and "level" end the same.
    let b = w.as_bytes();
    if b.len() > 3 {
        let (x, y) = (b[b.len() - 2], b[b.len() - 1]);
        if x == y && !matches!(x, b'a' | b'e' | b'i' | b'o' | b'u') {
            w.pop();
        }
    }
    w
}

/// The stems of `text`, in order, without stop words or one-letter words.
pub fn terms(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() > 1 && !STOP_WORDS.contains(&w.as_str()))
        .map(|w| stem(&w))
        .collect()
}

/// One guide's term counts per field.
struct Entry {
    fields: [(f64, HashMap<String, u32>); 4],
}

fn counts(text: &str) -> HashMap<String, u32> {
    let mut m = HashMap::new();
    for t in terms(text) {
        *m.entry(t).or_insert(0) += 1;
    }
    m
}

/// The index over the whole library, built once from the embedded text.
pub struct Index {
    entries: Vec<Entry>,
    /// How many guides hold each term, in any field.
    doc_freq: HashMap<String, u32>,
}

impl Index {
    /// Index `guides`, in the library's order.
    pub fn build(guides: &[Guide]) -> Index {
        let mut doc_freq: HashMap<String, u32> = HashMap::new();
        let entries: Vec<Entry> = guides
            .iter()
            .map(|g| {
                let headings: Vec<&str> = g.sections.iter().map(|s| s.heading.as_str()).collect();
                let body: String = g
                    .body
                    .lines()
                    .filter(|l| !l.starts_with("## "))
                    .collect::<Vec<_>>()
                    .join("\n");
                let entry = Entry {
                    fields: [
                        (TITLE, counts(&g.title)),
                        (SUMMARY, counts(&g.summary)),
                        (HEADINGS, counts(&headings.join("\n"))),
                        (BODY, counts(&body)),
                    ],
                };
                let mut all: HashSet<&String> = HashSet::new();
                for (_, m) in &entry.fields {
                    all.extend(m.keys());
                }
                for t in all {
                    *doc_freq.entry(t.clone()).or_insert(0) += 1;
                }
                entry
            })
            .collect();
        Index { entries, doc_freq }
    }

    /// How well guide number `i` matches `query` (its distinct stems):
    /// each term's weighted, damped count in each field times the term's
    /// rarity, scaled by the share of the query's terms the guide holds.
    /// Zero when no term matches.
    pub fn score(&self, i: usize, query: &[String]) -> f64 {
        if query.is_empty() {
            return 0.0;
        }
        let n = self.entries.len() as f64;
        let entry = &self.entries[i];
        let mut total = 0.0;
        let mut matched = 0usize;
        for t in query {
            let df = f64::from(self.doc_freq.get(t).copied().unwrap_or(0));
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            let mut s = 0.0;
            for (weight, m) in &entry.fields {
                if let Some(&tf) = m.get(t) {
                    s += weight * (1.0 + f64::from(tf).ln());
                }
            }
            if s > 0.0 {
                matched += 1;
                total += s * idf;
            }
        }
        total * matched as f64 / query.len() as f64
    }
}

/// The distinct stems of a query, in order.
pub fn query_terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    terms(query)
        .into_iter()
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_fold_spellings_together() {
        for w in ["levelling", "leveling", "levelled", "leveled", "levels"] {
            assert_eq!(stem(w), stem("level"), "{w}");
        }
        assert_eq!(stem("nozzles"), "nozzle");
        assert_eq!(stem("bed"), "bed");
        assert_eq!(stem("glass"), stem("glass"));
        assert_eq!(terms("Level the BED!"), vec!["level", "bed"]);
        assert_eq!(query_terms("bed bed level"), vec!["bed", "level"]);
    }
}
