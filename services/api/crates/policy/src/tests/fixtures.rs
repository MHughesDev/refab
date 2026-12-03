//! A small world to decide in: one install, an Ender 3, three agents.

use refab_config::{
    AgentGrant, ApprovalMode, BedClearAck, BuildVolume, ClockTime, GrantScope, LoadedMaterial,
    LocalPrinterSettings, ResolvedPrinter, TimeWindow,
};
use refab_protocol::events::PrinterState;
use refab_protocol::{AgentId, JobId, PrinterId, Timestamp, UserId};

use crate::{
    Action, Actor, Decision, HumanApproval, InstallFacts, JobFacts, PrinterFacts, PrinterRef,
    Request, StartRequest, Via,
};

/// A valid ULID ending in `n`.
pub fn ulid(n: u32) -> String {
    format!("01JD7X8K3M5N6P7Q8R9S0T{n:04}")
}

pub fn printer_id() -> PrinterId {
    PrinterId::parse(&format!("prn_{}", ulid(1))).unwrap()
}
pub fn other_printer_id() -> PrinterId {
    PrinterId::parse(&format!("prn_{}", ulid(2))).unwrap()
}
/// The tray's fixed person ID.
pub fn user_id() -> UserId {
    UserId::parse(&format!("usr_{}", ulid(1))).unwrap()
}
/// A paired phone's person ID.
pub fn phone_user_id() -> UserId {
    UserId::parse(&format!("usr_{}", ulid(2))).unwrap()
}
pub fn job_id() -> JobId {
    JobId::parse(&format!("job_{}", ulid(1))).unwrap()
}
pub fn claude() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(1))).unwrap()
}
pub fn chatgpt() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(2))).unwrap()
}
pub fn assistant() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(3))).unwrap()
}

pub fn at(s: &str) -> Timestamp {
    s.parse().unwrap()
}

/// 22:30 UTC; the install is on UTC, so 22:30 local.
pub fn night() -> Timestamp {
    at("2026-12-02T22:30:00Z")
}

/// 14:00 local.
pub fn afternoon() -> Timestamp {
    at("2026-12-02T14:00:00Z")
}

pub fn hm(h: u16, m: u16) -> ClockTime {
    ClockTime::new(h, m).unwrap()
}

pub const DEFAULT_SCOPES: [GrantScope; 5] = [
    GrantScope::View,
    GrantScope::Design,
    GrantScope::Prepare,
    GrantScope::Print,
    GrantScope::Control,
];

/// An outside MCP agent's grant with the Assistant's default scopes.
pub fn mcp_grant(agent: AgentId, name: &str) -> AgentGrant {
    AgentGrant {
        agent_id: agent,
        name: name.into(),
        scopes: DEFAULT_SCOPES.to_vec(),
        printers: None,
        revoked: false,
        suspended: false,
    }
}

pub fn claude_grant() -> AgentGrant {
    mcp_grant(claude(), "Claude")
}

pub fn chatgpt_grant() -> AgentGrant {
    mcp_grant(chatgpt(), "ChatGPT")
}

pub fn assistant_grant() -> AgentGrant {
    AgentGrant::refab_assistant(assistant())
}

pub fn agent(grant: AgentGrant) -> Actor {
    Actor::Agent(grant)
}

/// A person at the PC, in the tray.
pub fn user() -> Actor {
    Actor::tray(user_id())
}

/// A person on a paired phone.
pub fn phone() -> Actor {
    Actor::phone(phone_user_id())
}

/// A phone that was removed in the tray.
pub fn removed_phone() -> Actor {
    Actor::Person {
        user: phone_user_id(),
        via: Via::Phone { removed: true },
    }
}

/// Every kind of person: the tray and a paired phone.
pub fn people() -> [Actor; 2] {
    [user(), phone()]
}

pub fn install() -> InstallFacts {
    InstallFacts {
        kill_switch: false,
        utc_offset_s: Some(0),
    }
}

fn volume(x: f64, y: f64, z: f64) -> BuildVolume {
    BuildVolume { x, y, z }
}

/// An Ender 3 in `always_ask` (the default), PLA loaded, 260/110 °C max.
pub fn ender3() -> ResolvedPrinter {
    let mut p = ResolvedPrinter::default();
    p.identity.name = Some("Ender 3".into());
    p.machine.build_volume_mm = Some(volume(220.0, 220.0, 250.0));
    p.machine.nozzle_diameter_mm = Some(0.4);
    p.machine.max_nozzle_c = Some(260);
    p.machine.max_bed_c = Some(110);
    p.materials_loaded = vec![LoadedMaterial {
        slot: 0,
        material: "PLA".into(),
        color: None,
        brand: None,
        remaining_g: None,
    }];
    p
}

/// The Ender 3 in `auto_approve` for `agents`: PLA and PETG, nozzle 250 °C,
/// bed 70 °C, 8 h, 22:00–06:00. The acknowledgment is the tray user's.
pub fn ender3_auto(agents: &[AgentId]) -> ResolvedPrinter {
    let mut p = ender3();
    p.approval_mode = ApprovalMode::AutoApprove;
    let a = &mut p.auto_approve;
    a.allowed_agents = agents.to_vec();
    a.materials = vec!["PLA".into(), "PETG".into()];
    a.max_nozzle_c = Some(250);
    a.max_bed_c = Some(70);
    a.max_duration_s = Some(8 * 3600);
    a.allowed_hours = Some(TimeWindow {
        start: hm(22, 0),
        end: hm(6, 0),
    });
    a.bed_clear_ack = Some(BedClearAck {
        user: user_id(),
        printer: printer_id(),
        at: at("2026-12-01T09:00:00Z"),
    });
    p
}

pub fn load(p: &mut ResolvedPrinter, material: &str) {
    p.materials_loaded[0].material = material.into();
}

/// A PLA job: 210/60 °C, 2 h, 100×100×50 mm, 0.4 mm nozzle.
pub fn pla_job() -> JobFacts {
    JobFacts {
        job_id: job_id(),
        material: "PLA".into(),
        nozzle_c: 210,
        bed_c: 60,
        duration_s: Some(2 * 3600),
        extents_mm: Some(volume(100.0, 100.0, 50.0)),
        nozzle_diameter_mm: Some(0.4),
    }
}

/// A PETG job: 240/80 °C (S3).
pub fn petg_job() -> JobFacts {
    JobFacts {
        material: "PETG".into(),
        nozzle_c: 240,
        bed_c: 80,
        ..pla_job()
    }
}

pub fn start(job: JobFacts) -> Action {
    Action::Start(StartRequest {
        job,
        human_approval: None,
    })
}

pub fn approved_start(job: JobFacts) -> Action {
    Action::Start(StartRequest {
        job,
        human_approval: Some(HumanApproval {
            by_user: user_id(),
            at: night(),
        }),
    })
}

/// One install, one printer, decided at `now`.
#[derive(Clone, Debug)]
pub struct World {
    pub install: InstallFacts,
    pub printer_id: PrinterId,
    pub settings: ResolvedPrinter,
    pub local: LocalPrinterSettings,
    pub state: PrinterState,
    pub now: Timestamp,
    /// Standing starts on the printer in the last 24 hours.
    pub standing_starts: u32,
}

impl World {
    /// The Ender 3 in `always_ask`, idle, at night.
    pub fn always_ask() -> Self {
        World {
            install: install(),
            printer_id: printer_id(),
            settings: ender3(),
            local: LocalPrinterSettings::default(),
            state: PrinterState::Idle,
            now: night(),
            standing_starts: 0,
        }
    }

    /// The Ender 3 in `auto_approve` for `agents`, local opt-in ticked.
    pub fn auto(agents: &[AgentId]) -> Self {
        World {
            settings: ender3_auto(agents),
            local: LocalPrinterSettings {
                allow_auto_approve: true,
            },
            ..World::always_ask()
        }
    }

    pub fn printer(&self) -> PrinterFacts<'_> {
        PrinterFacts {
            printer_id: &self.printer_id,
            settings: &self.settings,
            local: &self.local,
            state: &self.state,
            standing_starts_24h: self.standing_starts,
        }
    }

    pub fn decide(&self, actor: &Actor, action: &Action) -> Decision {
        self.decide_on(actor, PrinterRef::OnInstall(self.printer()), action)
    }

    /// Decide without a printer.
    pub fn decide_no_printer(&self, actor: &Actor, action: &Action) -> Decision {
        self.decide_on(actor, PrinterRef::NotNamed, action)
    }

    /// Decide about the printer the API found (or did not find).
    pub fn decide_on(&self, actor: &Actor, printer: PrinterRef<'_>, action: &Action) -> Decision {
        crate::decide(&Request {
            actor,
            install: &self.install,
            printer,
            action,
            now: self.now,
        })
    }
}

/// The reason's code, or `allow`.
pub fn code(d: &Decision) -> &'static str {
    d.reason().map_or("allow", crate::Reason::code)
}
