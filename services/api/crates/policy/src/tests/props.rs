//! Properties over arbitrary grants, printers, jobs, states and times:
//! an agent without the `print` scope never starts a print, and under
//! `always_ask` no agent request (without a person's approval) ever does.

use proptest::prelude::*;
use refab_config::{
    AgentGrant, ApprovalMode, BuildVolume, GrantScope, QuietHours, RemoteAction, TimeWindow,
};
use refab_protocol::events::{PauseReason, PrinterState};
use refab_protocol::{AgentId, Timestamp};

use super::fixtures::*;
use crate::{Action, ActionClass, Grounds, JobFacts, StartRequest};

const SCOPES: [GrantScope; 6] = [
    GrantScope::View,
    GrantScope::Design,
    GrantScope::Prepare,
    GrantScope::Print,
    GrantScope::Control,
    GrantScope::RawGcode,
];
const MATERIALS: [&str; 3] = ["PLA", "PETG", "ABS"];

fn pick<T: Clone>(items: &[T], mask: u8) -> Vec<T> {
    items
        .iter()
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, t)| t.clone())
        .collect()
}

fn window() -> impl Strategy<Value = Option<TimeWindow>> {
    proptest::option::of((0u16..24, 0u16..24).prop_filter_map("equal", |(a, b)| {
        (a != b).then(|| TimeWindow {
            start: hm(a, 0),
            end: hm(b, 0),
        })
    }))
}

prop_compose! {
    fn grant()(
        agent in prop_oneof![Just(claude()), Just(chatgpt()), Just(assistant())],
        mask in any::<u8>(),
        printers in 0u8..3,
        suspended in any::<bool>(),
        revoked in any::<bool>(),
    ) -> AgentGrant {
        AgentGrant {
            agent_id: agent,
            name: "agent".into(),
            scopes: pick(&SCOPES, mask),
            printers: match printers {
                0 => None,
                1 => Some(vec![printer_id()]),
                _ => Some(vec![other_printer_id()]),
            },
            monthly_credit_cap: None,
            revoked,
            suspended,
        }
    }
}

prop_compose! {
    fn job()(
        material in 0usize..3,
        nozzle_c in 0u16..320,
        bed_c in 0u16..130,
        duration_s in 0u32..(12 * 3600),
        z in proptest::option::of(1.0f64..300.0),
        nozzle in proptest::option::of(prop_oneof![Just(0.4f64), Just(0.6f64)]),
    ) -> JobFacts {
        JobFacts {
            job_id: job_id(),
            material: MATERIALS[material].into(),
            nozzle_c,
            bed_c,
            duration_s,
            extents_mm: z.map(|z| BuildVolume { x: 100.0, y: 100.0, z }),
            nozzle_diameter_mm: nozzle,
        }
    }
}

prop_compose! {
    fn world()(
        auto in any::<bool>(),
        ack in any::<bool>(),
        allowed_agents in any::<u8>(),
        local in any::<bool>(),
        materials in any::<u8>(),
        limits in (proptest::option::of(150u16..300), proptest::option::of(0u16..120),
                   proptest::option::of(60u32..(10 * 3600))),
        hours in window(),
        caps in (proptest::option::of(150u16..300), proptest::option::of(0u16..120)),
        enabled in any::<bool>(),
        schedule in window(),
        quiet in (window(), any::<bool>()),
        loaded in 0usize..3,
        remote in any::<u8>(),
        state in 0u8..5,
        kill_switch in any::<bool>(),
        offset in proptest::option::of(-12i32..14),
        secs in 0i64..86_400,
    ) -> World {
        let mut w = World::auto(&pick(&[claude(), chatgpt(), assistant()], allowed_agents));
        let s = &mut w.settings;
        if !auto {
            s.approval_mode = ApprovalMode::AlwaysAsk;
        }
        if !ack {
            s.auto_approve.bed_clear_ack = None;
        }
        w.local.allow_auto_approve = local;
        s.auto_approve.materials = pick(&MATERIALS.map(String::from), materials);
        (s.auto_approve.max_nozzle_c, s.auto_approve.max_bed_c, s.auto_approve.max_duration_s) = limits;
        s.auto_approve.allowed_hours = hours;
        (s.safety.max_nozzle_c, s.safety.max_bed_c) = caps;
        s.identity.enabled = enabled;
        s.queue.schedule = schedule;
        s.quiet_hours = quiet.0.map(|q| QuietHours {
            start: q.start,
            end: q.end,
            no_starts: quiet.1,
            no_notifications: false,
        });
        load(s, MATERIALS[loaded]);
        s.safety.allowed_remote_actions = pick(&RemoteAction::ALL, remote | 1);
        w.state = match state {
            0 => PrinterState::Idle,
            1 => PrinterState::Printing,
            2 => PrinterState::Busy,
            3 => PrinterState::Paused { reason: PauseReason::Command },
            _ => PrinterState::Paused { reason: PauseReason::Runout },
        };
        w.account.kill_switch = kill_switch;
        w.account.utc_offset_s = offset.map(|h| h * 3600);
        w.now = Timestamp::from_unix_seconds(1_796_169_600 + secs).unwrap();
        w
    }
}

fn agent_start(job: JobFacts) -> Action {
    Action::Start(StartRequest {
        job,
        human_approval: None,
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn proptest_agent_without_print_scope_never_starts(
        w in world(), mut g in grant(), job in job(), human in any::<bool>(),
    ) {
        g.scopes.retain(|s| *s != GrantScope::Print);
        // Not even with a person's approval of the job.
        let action = if human { approved_start(job) } else { agent_start(job) };
        let d = w.decide(&agent(g), &action);
        prop_assert!(!d.is_allow(), "{d:?}");
    }

    #[test]
    fn proptest_always_ask_agent_never_starts(
        mut w in world(), g in grant(), job in job(),
    ) {
        w.settings.approval_mode = ApprovalMode::AlwaysAsk;
        let d = w.decide(&agent(g), &agent_start(job));
        prop_assert!(!d.is_allow(), "{d:?}");
    }

    /// A standing approval only ever comes with every condition of ADR-0023
    /// holding, and names this agent and limits the job is inside.
    #[test]
    fn proptest_standing_only_inside_every_limit(
        w in world(), g in grant(), job in job(),
    ) {
        let d = w.decide(&agent(g.clone()), &agent_start(job.clone()));
        if let Some(Grounds::Standing { ack, limits }) = d.grounds() {
            let s = &w.settings;
            prop_assert_eq!(s.approval_mode, ApprovalMode::AutoApprove);
            prop_assert_eq!(Some(ack), s.auto_approve.bed_clear_ack.as_ref());
            prop_assert!(w.local.allow_auto_approve);
            prop_assert!(!w.account.kill_switch);
            prop_assert!(!g.suspended && !g.revoked && g.scopes.contains(&GrantScope::Print));
            prop_assert!(s.auto_approve.allowed_agents.contains(&g.agent_id));
            prop_assert_eq!(&limits.agent_id, &g.agent_id);
            prop_assert!(job.nozzle_c <= limits.max_nozzle_c);
            prop_assert!(job.bed_c <= limits.max_bed_c);
            prop_assert!(job.duration_s <= limits.max_duration_s);
            prop_assert!(limits.max_nozzle_c <= s.nozzle_cap_c().unwrap());
            prop_assert!(limits.max_bed_c <= s.bed_cap_c().unwrap());
            prop_assert!(limits.materials.iter().any(|m| m.eq_ignore_ascii_case(&job.material)));
        }
    }

    /// While the kill switch is engaged, an agent gets nothing but `view`.
    #[test]
    fn proptest_kill_switch_leaves_agents_only_observe(
        mut w in world(), g in grant(), job in job(), which in 0usize..9,
    ) {
        w.account.kill_switch = true;
        let actions = [
            Action::View, Action::Camera, Action::Design, Action::Prepare,
            agent_start(job.clone()), approved_start(job), Action::Pause, Action::Home,
            Action::RawGcode,
        ];
        let d = w.decide(&agent(g), &actions[which]);
        if d.is_allow() {
            prop_assert_eq!(actions[which].class(), ActionClass::Observe);
        }
    }

    /// Nothing about which agent asks matters but its grant: the Assistant
    /// with a given grant decides like any agent with that grant.
    #[test]
    fn proptest_agent_identity_only_matters_through_grant_and_list(
        w in world(), g in grant(), job in job(),
    ) {
        let other = AgentId::parse(&format!("agt_{}", ulid(9))).unwrap();
        let mut w2 = w.clone();
        for a in &mut w2.settings.auto_approve.allowed_agents {
            if *a == g.agent_id {
                *a = other.clone();
            }
        }
        let renamed = AgentGrant { agent_id: other, ..g.clone() };
        let a = w.decide(&agent(g), &agent_start(job.clone()));
        let b = w2.decide(&agent(renamed), &agent_start(job));
        prop_assert_eq!((a.kind(), a.check, code(&a)), (b.kind(), b.check, code(&b)));
    }
}
