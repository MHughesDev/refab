//! The design state machine (`job-lifecycle.md`, "Design states"): which
//! transition each actor may make. Pure: the service asks [`allowed`]
//! before every change of state and stores nothing it refuses.

use serde::{Deserialize, Serialize};

pub use crate::projects::manifest::{DesignSource as Source, DesignState as State, VersionState};

/// Who made a transition: the spec's "Actor" column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// The tray or a paired phone, through the HTTP API.
    Person,
    /// A design tool called under an agent grant.
    Agent,
    /// The server itself (a worker run ended, a design started).
    System,
}

impl ActorKind {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::Person => "person",
            ActorKind::Agent => "agent",
            ActorKind::System => "system",
        }
    }
}

/// A state as stored and shown.
pub fn state_str(s: State) -> &'static str {
    match s {
        State::Created => "created",
        State::Capturing => "capturing",
        State::Reconstructing => "reconstructing",
        State::Cleaning => "cleaning",
        State::Intake => "intake",
        State::Modeling => "modeling",
        State::Review => "review",
        State::Approved => "approved",
        State::Failed => "failed",
        State::Abandoned => "abandoned",
    }
}

/// A stored state.
pub fn parse_state(s: &str) -> Option<State> {
    serde_json::from_value(serde_json::Value::from(s)).ok()
}

/// A source as stored and shown.
pub fn source_str(s: Source) -> &'static str {
    match s {
        Source::Description => "description",
        Source::Photos => "photos",
        Source::Model => "model",
    }
}

/// `failed` and `abandoned` are final.
pub fn is_final(s: State) -> bool {
    matches!(s, State::Failed | State::Abandoned)
}

/// While a design is in one of these, a worker run or the person's capture
/// is under way and `update_design` is `design_busy`.
pub fn is_busy(s: State) -> bool {
    matches!(
        s,
        State::Created
            | State::Capturing
            | State::Reconstructing
            | State::Cleaning
            | State::Modeling
    )
}

/// May `actor` move a design from `from` (`None`: it does not exist yet)
/// to `to`? The spec's transition table, row by row.
pub fn allowed(from: Option<State>, to: State, actor: ActorKind) -> bool {
    use ActorKind::{Agent, Person, System};
    use State::*;
    let Some(from) = from else {
        return to == Created && actor == Agent;
    };
    if is_final(from) {
        return false;
    }
    match (from, to) {
        (Created, Capturing | Cleaning | Intake) => actor == System,
        (Capturing, Reconstructing) => actor == Person,
        (Reconstructing, Cleaning) => actor == System,
        (Reconstructing | Cleaning, Capturing | Failed) => actor == System,
        (Cleaning, Intake) => actor == System,
        (Intake | Review | Approved, Modeling) => actor == Agent,
        (Modeling, Intake | Review | Approved) => actor == System,
        (Review, Approved) => actor == Person,
        // Only migration `0012_design_outputs`, for an approval it could
        // not carry over, and a project folder re-read that withdrew one
        // (`withdraw_approvals`; job-lifecycle spec).
        (Approved, Review) => actor == System,
        (_, Abandoned) => matches!(actor, Agent | Person),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [State; 10] = [
        State::Created,
        State::Capturing,
        State::Reconstructing,
        State::Cleaning,
        State::Intake,
        State::Modeling,
        State::Review,
        State::Approved,
        State::Failed,
        State::Abandoned,
    ];
    const ACTORS: [ActorKind; 3] = [ActorKind::Person, ActorKind::Agent, ActorKind::System];

    /// Exactly the spec's table: every (from, to, actor) it lists is
    /// allowed and nothing else is.
    #[test]
    fn transition_table_is_the_specs() {
        use ActorKind::{Agent, Person, System};
        use State::*;
        let mut want: Vec<(Option<State>, State, ActorKind)> = vec![
            (None, Created, Agent),
            (Some(Created), Capturing, System),
            (Some(Created), Cleaning, System),
            (Some(Created), Intake, System),
            (Some(Capturing), Reconstructing, Person),
            (Some(Reconstructing), Cleaning, System),
            (Some(Reconstructing), Capturing, System),
            (Some(Cleaning), Capturing, System),
            (Some(Reconstructing), Failed, System),
            (Some(Cleaning), Failed, System),
            (Some(Cleaning), Intake, System),
            (Some(Intake), Modeling, Agent),
            (Some(Review), Modeling, Agent),
            (Some(Approved), Modeling, Agent),
            (Some(Modeling), Review, System),
            (Some(Modeling), Intake, System),
            (Some(Modeling), Approved, System),
            (Some(Review), Approved, Person),
            (Some(Approved), Review, System),
        ];
        for s in ALL.into_iter().filter(|s| !is_final(*s)) {
            want.push((Some(s), Abandoned, Agent));
            want.push((Some(s), Abandoned, Person));
        }
        let mut got = Vec::new();
        for from in std::iter::once(None).chain(ALL.into_iter().map(Some)) {
            for to in ALL {
                for actor in ACTORS {
                    if allowed(from, to, actor) {
                        got.push((from, to, actor));
                    }
                }
            }
        }
        let key = |t: &(Option<State>, State, ActorKind)| {
            format!(
                "{}>{}>{}",
                t.0.map_or("-", state_str),
                state_str(t.1),
                t.2.as_str()
            )
        };
        let mut want: Vec<String> = want.iter().map(key).collect();
        let mut got: Vec<String> = got.iter().map(key).collect();
        want.sort();
        got.sort();
        assert_eq!(got, want);
    }

    /// Only a person approves; no agent and not the system.
    #[test]
    fn only_a_person_approves() {
        assert!(allowed(
            Some(State::Review),
            State::Approved,
            ActorKind::Person
        ));
        assert!(!allowed(
            Some(State::Review),
            State::Approved,
            ActorKind::Agent
        ));
        assert!(!allowed(
            Some(State::Review),
            State::Approved,
            ActorKind::System
        ));
    }

    #[test]
    fn states_round_trip() {
        for s in ALL {
            assert_eq!(parse_state(state_str(s)), Some(s));
        }
    }
}
