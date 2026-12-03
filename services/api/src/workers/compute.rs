//! The PC's compute status (`mcp-tools.md`, `ComputeStatus`; `jobs-api.md`,
//! `GET /v1/compute`): the detected tier, a person's pin, the effective
//! tier, the engine pack, and the workers.

use refab_protocol::Timestamp;
use refab_protocol::worker::Tier;
use serde::Serialize;

use super::engine::{EnginePack, Pipeline};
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
        message.push_str(" Scans are off until the scan engine is added (in the tray).");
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
    }
}
