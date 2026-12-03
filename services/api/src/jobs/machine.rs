//! The print-job state machine (job-lifecycle spec, "Print job states";
//! ADR-0007): which event moves a job from which state to which. Pure: the
//! store applies it inside a write transaction and logs every transition
//! with its actor; anything not in [`next`] is refused.

use super::JobState;

/// What happens to a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// Slicing starts (a model file; not in M1).
    StartSlicing,
    /// The G-code is ready (ready G-code needs no slicing).
    Prepared,
    /// Slicing failed, or no slicer can run (M1: a model file).
    SliceFailed,
    /// The policy needs a person: an approval request is open.
    AskApproval,
    /// Approved by a person (or allowed by the policy): into the queue.
    Approve,
    /// A person denied it.
    Deny,
    /// `job.prepare` sent.
    Deliver,
    /// Delivered; the printer needs a person to confirm the bed is clear.
    AwaitBedClear,
    /// The token is minted and `job.start` sent.
    Start,
    /// The bridge accepted `job.start`.
    Started,
    /// Back to the queue for a fresh command later (a retryable rejection,
    /// a command that did not run, the printer not idle at mint time).
    Requeue,
    /// The command expired without an ack; never retried.
    NotDelivered,
    /// The printer paused the print.
    Pause,
    /// The printer resumed the print.
    Resume,
    /// The print finished.
    Finish,
    /// A final rejection, a refusal at dispatch, or the bridge reported
    /// `job.failed`.
    Fail,
    /// A person, an agent or the kill switch cancelled it.
    Cancel,
    /// Re-routed to another printer (ADR-0046): a new approval request
    /// names the new printer.
    Reroute,
    /// Re-routed under auto-approve with the standing decision for the new
    /// printer allowing it: it joins that printer's queue at its end.
    RerouteQueued,
}

impl Event {
    /// Every event, for the table test.
    pub const ALL: [Event; 19] = [
        Event::StartSlicing,
        Event::Prepared,
        Event::SliceFailed,
        Event::AskApproval,
        Event::Approve,
        Event::Deny,
        Event::Deliver,
        Event::AwaitBedClear,
        Event::Start,
        Event::Started,
        Event::Requeue,
        Event::NotDelivered,
        Event::Pause,
        Event::Resume,
        Event::Finish,
        Event::Fail,
        Event::Cancel,
        Event::Reroute,
        Event::RerouteQueued,
    ];

    /// The name stored with the transition.
    pub fn name(self) -> &'static str {
        match self {
            Event::StartSlicing => "start_slicing",
            Event::Prepared => "prepared",
            Event::SliceFailed => "slice_failed",
            Event::AskApproval => "ask_approval",
            Event::Approve => "approve",
            Event::Deny => "deny",
            Event::Deliver => "deliver",
            Event::AwaitBedClear => "await_bed_clear",
            Event::Start => "start",
            Event::Started => "started",
            Event::Requeue => "requeue",
            Event::NotDelivered => "not_delivered",
            Event::Pause => "pause",
            Event::Resume => "resume",
            Event::Finish => "finish",
            Event::Fail => "fail",
            Event::Cancel => "cancel",
            Event::Reroute => "reroute",
            Event::RerouteQueued => "reroute_queued",
        }
    }
}

/// An event the job's state does not allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Illegal {
    /// The job's state.
    pub from: JobState,
    /// The event refused.
    pub event: Event,
}

impl std::fmt::Display for Illegal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a job in {} cannot {}",
            state_name(self.from),
            self.event.name()
        )
    }
}

/// Every state, for the table test.
pub const STATES: [JobState; 14] = [
    JobState::Draft,
    JobState::Slicing,
    JobState::Ready,
    JobState::AwaitingApproval,
    JobState::Queued,
    JobState::Delivering,
    JobState::AwaitingBedClear,
    JobState::Starting,
    JobState::Printing,
    JobState::Paused,
    JobState::Completed,
    JobState::Failed,
    JobState::Cancelled,
    JobState::NotDelivered,
];

/// The state's name as the spec writes it.
pub fn state_name(s: JobState) -> &'static str {
    match s {
        JobState::Draft => "draft",
        JobState::Slicing => "slicing",
        JobState::Ready => "ready",
        JobState::AwaitingApproval => "awaiting_approval",
        JobState::Queued => "queued",
        JobState::Delivering => "delivering",
        JobState::AwaitingBedClear => "awaiting_bed_clear",
        JobState::Starting => "starting",
        JobState::Printing => "printing",
        JobState::Paused => "paused",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
        JobState::NotDelivered => "not_delivered",
    }
}

/// The state named `s`.
pub fn parse_state(s: &str) -> Option<JobState> {
    STATES.into_iter().find(|st| state_name(*st) == s)
}

/// On the printer: delivered to it or running there. The kill switch
/// cancels these; one at a time per printer.
pub fn on_printer(s: JobState) -> bool {
    matches!(
        s,
        JobState::Delivering
            | JobState::AwaitingBedClear
            | JobState::Starting
            | JobState::Printing
            | JobState::Paused
    )
}

/// The state `event` moves a job in `from` to.
pub fn next(from: JobState, event: Event) -> Result<JobState, Illegal> {
    use Event as E;
    use JobState as S;
    let to = match (from, event) {
        (S::Draft, E::StartSlicing) => S::Slicing,
        (S::Draft | S::Slicing, E::Prepared) => S::Ready,
        (S::Draft | S::Slicing, E::SliceFailed) => S::Failed,
        (S::Ready | S::Queued, E::AskApproval) => S::AwaitingApproval,
        (S::Ready | S::AwaitingApproval, E::Approve) => S::Queued,
        (S::AwaitingApproval | S::Queued, E::Reroute) => S::AwaitingApproval,
        (S::Queued, E::RerouteQueued) => S::Queued,
        (S::AwaitingApproval, E::Deny) => S::Cancelled,
        (S::Queued, E::Deliver) => S::Delivering,
        (S::Delivering, E::AwaitBedClear) => S::AwaitingBedClear,
        (S::Delivering | S::AwaitingBedClear, E::Start) => S::Starting,
        (S::Starting, E::Started) => S::Printing,
        (S::Delivering | S::AwaitingBedClear | S::Starting, E::Requeue) => S::Queued,
        (S::Delivering | S::Starting, E::NotDelivered) => S::NotDelivered,
        (S::Printing, E::Pause) => S::Paused,
        (S::Paused, E::Resume) => S::Printing,
        (S::Starting | S::Printing | S::Paused, E::Finish) => S::Completed,
        (
            S::Queued | S::Delivering | S::AwaitingBedClear | S::Starting | S::Printing | S::Paused,
            E::Fail,
        ) => S::Failed,
        (s, E::Cancel) if !s.is_final() => S::Cancelled,
        _ => return Err(Illegal { from, event }),
    };
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every legal transition, written out by hand from the spec; every
    /// other state × event pair must be refused.
    fn legal() -> Vec<(JobState, Event, JobState)> {
        use Event as E;
        use JobState as S;
        let mut t = vec![
            (S::Draft, E::StartSlicing, S::Slicing),
            (S::Draft, E::Prepared, S::Ready),
            (S::Slicing, E::Prepared, S::Ready),
            (S::Draft, E::SliceFailed, S::Failed),
            (S::Slicing, E::SliceFailed, S::Failed),
            (S::Ready, E::AskApproval, S::AwaitingApproval),
            (S::Queued, E::AskApproval, S::AwaitingApproval),
            (S::Ready, E::Approve, S::Queued),
            (S::AwaitingApproval, E::Approve, S::Queued),
            (S::AwaitingApproval, E::Deny, S::Cancelled),
            (S::Queued, E::Deliver, S::Delivering),
            (S::Delivering, E::AwaitBedClear, S::AwaitingBedClear),
            (S::Delivering, E::Start, S::Starting),
            (S::AwaitingBedClear, E::Start, S::Starting),
            (S::Starting, E::Started, S::Printing),
            (S::Delivering, E::Requeue, S::Queued),
            (S::AwaitingBedClear, E::Requeue, S::Queued),
            (S::Starting, E::Requeue, S::Queued),
            (S::Delivering, E::NotDelivered, S::NotDelivered),
            (S::Starting, E::NotDelivered, S::NotDelivered),
            (S::Printing, E::Pause, S::Paused),
            (S::Paused, E::Resume, S::Printing),
            (S::Starting, E::Finish, S::Completed),
            (S::Printing, E::Finish, S::Completed),
            (S::Paused, E::Finish, S::Completed),
            (S::AwaitingApproval, E::Reroute, S::AwaitingApproval),
            (S::Queued, E::Reroute, S::AwaitingApproval),
            (S::Queued, E::RerouteQueued, S::Queued),
        ];
        for s in [
            S::Queued,
            S::Delivering,
            S::AwaitingBedClear,
            S::Starting,
            S::Printing,
            S::Paused,
        ] {
            t.push((s, E::Fail, S::Failed));
        }
        for s in STATES.into_iter().filter(|s| !s.is_final()) {
            t.push((s, E::Cancel, S::Cancelled));
        }
        t
    }

    #[test]
    fn illegal_transitions_refused() {
        let legal = legal();
        let mut checked = 0;
        for from in STATES {
            for event in Event::ALL {
                let expected = legal
                    .iter()
                    .find(|(s, e, _)| *s == from && *e == event)
                    .map(|(_, _, to)| *to);
                match (next(from, event), expected) {
                    (Ok(to), Some(want)) => assert_eq!(to, want, "{from:?} × {event:?}"),
                    (Err(illegal), None) => {
                        assert_eq!(illegal, Illegal { from, event });
                        assert!(!illegal.to_string().is_empty());
                    }
                    (got, want) => panic!("{from:?} × {event:?}: got {got:?}, want {want:?}"),
                }
                checked += 1;
            }
        }
        assert_eq!(checked, STATES.len() * Event::ALL.len());
        // Nothing leaves a final state.
        for from in STATES.into_iter().filter(|s| s.is_final()) {
            for event in Event::ALL {
                assert!(next(from, event).is_err(), "{from:?} × {event:?}");
            }
        }
        // A job is never started from the queue directly: delivery first.
        assert!(next(JobState::Queued, Event::Start).is_err());
        assert!(next(JobState::AwaitingApproval, Event::Deliver).is_err());
        assert!(next(JobState::Ready, Event::Deliver).is_err());
        // Never moved once delivering or later (ADR-0046).
        for s in STATES
            .into_iter()
            .filter(|s| on_printer(*s) || s.is_final())
        {
            assert!(next(s, Event::Reroute).is_err(), "{s:?}");
            assert!(next(s, Event::RerouteQueued).is_err(), "{s:?}");
        }
    }

    #[test]
    fn state_names_round_trip() {
        for s in STATES {
            assert_eq!(parse_state(state_name(s)), Some(s));
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                serde_json::json!(state_name(s))
            );
        }
        assert_eq!(parse_state("feedback"), None);
    }
}
