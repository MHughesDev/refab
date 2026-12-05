//! The intake questions (`photos-to-cad.md`, "Intake"): a fixed list per
//! source, and whether the answers so far are complete.

use serde_json::{Map, Value, json};

use super::machine::Source;

/// One question: its key, its text, and whether it is required for this
/// source.
struct Question {
    key: &'static str,
    text: &'static str,
}

const QUESTIONS: &[Question] = &[
    Question {
        key: "purpose",
        text: "What is the part for, and what does it attach to or hold?",
    },
    Question {
        key: "mode",
        text: "Print it as it is (replicate), model a clean new part from it (remodel), or change it (modify)?",
    },
    Question {
        key: "material",
        text: "Which material? (PLA, PETG, ABS, ASA, TPU, another name, or unknown)",
    },
    Question {
        key: "key_dimensions",
        text: "Which dimensions must be exact, and their values?",
    },
    Question {
        key: "printer_id",
        text: "Which printer will print it?",
    },
    Question {
        key: "notes",
        text: "Anything else?",
    },
];

/// Does `key` apply to `source`, and is it required?
fn applies(source: Source, key: &str) -> Option<bool> {
    match key {
        "purpose" | "material" => Some(true),
        "mode" => (source != Source::Description).then_some(true),
        "key_dimensions" => Some(source == Source::Description),
        "printer_id" | "notes" => Some(false),
        _ => None,
    }
}

fn answered(answers: &Map<String, Value>, key: &str) -> bool {
    match answers.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    }
}

/// `Design.intake`: the questions with what is answered, the answers, and
/// whether every required question is answered.
pub fn view(source: Source, answers: &Map<String, Value>) -> Value {
    let questions: Vec<Value> = QUESTIONS
        .iter()
        .filter_map(|q| {
            applies(source, q.key).map(|required| {
                json!({
                    "key": q.key,
                    "text": q.text,
                    "required": required,
                    "answered": answered(answers, q.key),
                })
            })
        })
        .collect();
    json!({
        "questions": questions,
        "answers": answers,
        "complete": complete(source, answers),
    })
}

/// Every required question for `source` is answered.
pub fn complete(source: Source, answers: &Map<String, Value>) -> bool {
    QUESTIONS
        .iter()
        .filter(|q| applies(source, q.key) == Some(true))
        .all(|q| answered(answers, q.key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_answers_per_source() {
        let mut a = Map::new();
        a.insert("purpose".into(), json!("Holds a shelf"));
        a.insert("material".into(), json!("PETG"));
        assert!(!complete(Source::Description, &a), "needs key dimensions");
        assert!(!complete(Source::Photos, &a), "needs the mode");
        a.insert("mode".into(), json!("remodel"));
        assert!(complete(Source::Photos, &a));
        assert!(complete(Source::Model, &a));
        a.insert("key_dimensions".into(), json!([]));
        assert!(!complete(Source::Description, &a), "at least one");
        a.insert(
            "key_dimensions".into(),
            json!([{"name": "hole", "value_mm": 5, "source": "person"}]),
        );
        assert!(complete(Source::Description, &a));
        // A description design has no mode question.
        let v = view(Source::Description, &a);
        assert!(
            v["questions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|q| q["key"] != "mode")
        );
    }
}
