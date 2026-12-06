//! The PC's compute status (`mcp-tools.md`, `ComputeStatus`; `jobs-api.md`,
//! `GET /v1/compute`): the detected tier, a person's pin, the effective
//! tier, the engine pack, the workers, and whether Windows Firewall's
//! inbound rule for phones is in place (G-06). The firewall is only read,
//! through the same reader as `refab-api firewall status`
//! ([`super::firewall::firewall_status`]); nothing here changes it.

use refab_protocol::Timestamp;
use refab_protocol::worker::Tier;
use serde::Serialize;

use super::engine::{EnginePack, Pipeline};
use super::firewall::{
    FenceRule, FirewallRules, FirewallStatus, NetworkFence, RuleGroup, RuleState, firewall_status,
    server_rule,
};
use super::tier::{Adapter, GpuView, effective};

/// What the last detection found.
#[derive(Clone, Debug)]
pub struct Detection {
    /// The detected tier.
    pub tier: Tier,
    /// The GPU that tier would use.
    pub gpu: Option<Adapter>,
    /// Every adapter seen (software ones left out).
    pub adapters: Vec<Adapter>,
    /// When it finished.
    pub at: Option<Timestamp>,
    /// Why it failed (the tier is then `cpu`).
    pub error: Option<String>,
}

impl Default for Detection {
    fn default() -> Self {
        Detection {
            tier: Tier::Cpu,
            gpu: None,
            adapters: Vec::new(),
            at: None,
            error: None,
        }
    }
}

/// The engine pack as `ComputeStatus` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnginePackView {
    /// Whether a usable pack is installed.
    pub installed: bool,
    /// Its name.
    pub name: Option<String>,
    /// Its version.
    pub version: Option<String>,
    /// `refab` for our own build; `null` without a pack.
    pub build: Option<&'static str>,
}

/// The workers, for the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct WorkersView {
    /// Runs starting or running.
    pub running: u32,
    /// Runs waiting.
    pub queued: u32,
}

/// `ComputeStatus` (`mcp-tools.md`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComputeStatus {
    /// A detection is running; scans wait for it.
    pub detecting: bool,
    /// The highest tier the hardware supports.
    pub detected_tier: Tier,
    /// A person's ceiling, if any.
    pub pinned_tier: Option<Tier>,
    /// The lower of the two.
    pub effective_tier: Tier,
    /// What a scan gives on this PC now.
    pub scan_quality: &'static str,
    /// What the tier means for a scan, for people.
    pub message: String,
    /// The GPU scans use, if any.
    pub gpu: Option<GpuView>,
    /// Every hardware adapter.
    pub adapters: Vec<GpuView>,
    /// The engine pack.
    pub engine_pack: EnginePackView,
    /// The workers.
    pub workers: WorkersView,
    /// When the last detection finished.
    pub detected_at: Option<Timestamp>,
    /// Why the last detection failed.
    pub detection_error: Option<String>,
    /// Whether the inbound rule for phones is in place.
    pub firewall: FirewallState,
}

/// Whether Windows Firewall's inbound rule for paired phones is in place
/// (`ComputeStatus.firewall`; ADR-0048).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallState {
    /// In place, exactly as `refab-api firewall add` makes it.
    Ok,
    /// Missing, or there but not as Refab makes it.
    Missing,
    /// Not read: not Windows, or the firewall did not answer.
    Unknown,
}

/// The phones' rule's state in `status` (the reader's answer): a rule
/// missing or wrong is [`FirewallState::Missing`]; none listed, or one not
/// checkable, is [`FirewallState::Unknown`].
pub fn phones_state(status: &FirewallStatus) -> FirewallState {
    let mut phones = status
        .rules
        .iter()
        .filter(|r| r.group == RuleGroup::Phones)
        .peekable();
    if phones.peek().is_none() {
        return FirewallState::Unknown;
    }
    let mut state = FirewallState::Ok;
    for rule in phones {
        match rule.state {
            RuleState::InPlace => {}
            RuleState::Missing | RuleState::Wrong => state = FirewallState::Missing,
            RuleState::Unchecked => return FirewallState::Unknown,
        }
    }
    state
}

/// Read the phones' rule of `rule` through `rules` (`Err`: no firewall to
/// read).
pub fn read_phones_rule(
    rule: &FenceRule,
    rules: Result<&dyn FirewallRules, String>,
) -> FirewallState {
    phones_state(&firewall_status(std::slice::from_ref(rule), rules))
}

/// The phones' rule's state for the install the host's `fence` guards:
/// read from Windows Firewall on Windows; [`FirewallState::Unknown`]
/// without a firewall to read (Linux and macOS, and tests). Blocking only
/// for one rule's lookup by name.
pub fn firewall_of(fence: &NetworkFence) -> FirewallState {
    match fence {
        NetworkFence::Unchecked => FirewallState::Unknown,
        NetworkFence::Firewall { install_dir, rules } => {
            read_phones_rule(&server_rule(install_dir), Ok(rules.as_ref()))
        }
    }
}

impl ComputeStatus {
    /// The status with the firewall's state.
    pub fn with_firewall(mut self, firewall: FirewallState) -> Self {
        self.firewall = firewall;
        self
    }
}

/// Build the status.
pub fn status(
    detecting: bool,
    detection: &Detection,
    pinned: Option<Tier>,
    engine: Option<&EnginePack>,
    workers: WorkersView,
) -> ComputeStatus {
    let effective_tier = effective(detection.tier, pinned);
    let scan_quality = match engine {
        None => "unavailable",
        Some(pack) => match pack.choose(effective_tier).0 {
            Pipeline::Full => "full",
            Pipeline::Draft => "draft",
        },
    };
    let gpu = if effective_tier == Tier::Cpu {
        None
    } else {
        detection.gpu.as_ref().map(GpuView::from)
    };
    let mut message = match (scan_quality, effective_tier) {
        ("full", _) => "Scans run on this PC's NVIDIA graphics at full quality.".to_owned(),
        (_, Tier::Cuda) => {
            "This PC's NVIDIA graphics can run full-quality scans, but the scan engine \
             runs them on the processor as a coarse draft."
                .to_owned()
        }
        (_, Tier::OtherGpu) => {
            "No scan engine can use this PC's graphics yet, so scans run on the processor: \
             a coarse draft, and slower."
                .to_owned()
        }
        (_, Tier::Cpu) => {
            "Scans run on the processor: a coarse draft, and slower than with an NVIDIA GPU."
                .to_owned()
        }
    };
    if pinned.is_some() && effective_tier != detection.tier {
        message.push_str(" A lower tier is pinned in Settings.");
    }
    if engine.is_none() {
        message.push_str(" Scans start once the scan engine is added: it downloads by itself the first time you scan.");
    }
    if detecting {
        message.push_str(" Checking this PC's graphics now.");
    }
    ComputeStatus {
        detecting,
        detected_tier: detection.tier,
        pinned_tier: pinned,
        effective_tier,
        scan_quality,
        message,
        gpu,
        adapters: detection.adapters.iter().map(GpuView::from).collect(),
        engine_pack: EnginePackView {
            installed: engine.is_some(),
            name: engine.map(|e| e.name.clone()),
            version: engine.map(|e| e.version.clone()),
            build: engine.map(|_| "refab"),
        },
        workers,
        detected_at: detection.at,
        detection_error: detection.error.clone(),
        firewall: FirewallState::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::workers::firewall::{FirewallRule, FixedRules, install_rules};

    fn install() -> &'static Path {
        Path::new(r"C:\Program Files\Refab")
    }

    fn fence(rules: FixedRules) -> NetworkFence {
        NetworkFence::Firewall {
            install_dir: install().to_owned(),
            rules: Arc::new(rules),
        }
    }

    /// A firewall that does not answer.
    struct Broken;

    impl FirewallRules for Broken {
        fn rule(&self, _name: &str) -> Result<Option<FirewallRule>, String> {
            Err("the firewall service is not running".into())
        }
    }

    /// `ComputeStatus.firewall` (G-06): the phones' rule read through the
    /// same reader as `refab-api firewall status`: `ok` in place, `missing`
    /// when gone or not as Refab makes it, `unknown` when it cannot be read
    /// and off Windows; in the status as `firewall`, which nothing changes.
    #[test]
    fn compute_status_reports_firewall() {
        let all = FixedRules::all(&install_rules(install()));
        assert_eq!(firewall_of(&fence(all.clone())), FirewallState::Ok);

        // Gone: the workers' rules alone do not let phones in.
        let workers_only = FixedRules(
            all.0
                .iter()
                .filter(|(name, _)| !name.starts_with("Refab phone access"))
                .cloned()
                .collect(),
        );
        assert_eq!(firewall_of(&fence(workers_only)), FirewallState::Missing);

        // There, but open to the public profile: as good as missing.
        let mut wrong = all.clone();
        for (name, rule) in &mut wrong.0 {
            if name.starts_with("Refab phone access") {
                rule.profiles = crate::workers::firewall::Profiles::ALL;
            }
        }
        assert_eq!(firewall_of(&fence(wrong)), FirewallState::Missing);

        // The firewall does not answer, or there is none to read.
        let broken = NetworkFence::Firewall {
            install_dir: install().to_owned(),
            rules: Arc::new(Broken),
        };
        assert_eq!(firewall_of(&broken), FirewallState::Unknown);
        assert_eq!(
            firewall_of(&NetworkFence::Unchecked),
            FirewallState::Unknown
        );
        assert_eq!(
            read_phones_rule(&server_rule(install()), Err("not Windows".into())),
            FirewallState::Unknown
        );
        assert_eq!(
            phones_state(&FirewallStatus {
                rules: Vec::new(),
                public_network: false,
            }),
            FirewallState::Unknown
        );

        // Off Windows the install's own fence reads nothing: unknown.
        #[cfg(not(windows))]
        assert_eq!(
            firewall_of(&NetworkFence::for_install(install())),
            FirewallState::Unknown
        );

        // In the status, as the API and get_compute_status show it.
        let workers = WorkersView {
            running: 0,
            queued: 0,
        };
        let s = status(false, &Detection::default(), None, None, workers);
        assert_eq!(serde_json::to_value(&s).unwrap()["firewall"], "unknown");
        for (state, word) in [
            (FirewallState::Ok, "ok"),
            (FirewallState::Missing, "missing"),
            (FirewallState::Unknown, "unknown"),
        ] {
            let v = serde_json::to_value(s.clone().with_firewall(state)).unwrap();
            assert_eq!(v["firewall"], word);
        }
    }
}
