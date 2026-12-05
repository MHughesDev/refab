//! Compute tiers (`photos-to-cad.md`, "Compute tiers"): from the PC's
//! graphics adapters to the detected tier, the pin and the effective tier.
//! Pure: the adapters are read elsewhere (`detect`), so tests inject lists.

use refab_protocol::worker::{GpuVendor, Tier};
use serde::Serialize;

/// PCI vendor IDs (`docs/research/gpu-tiers.md`).
pub const VENDOR_NVIDIA: u32 = 0x10DE;
/// AMD.
pub const VENDOR_AMD: u32 = 0x1002;
/// Intel.
pub const VENDOR_INTEL: u32 = 0x8086;
/// Microsoft (the Basic Render Driver, a software adapter).
pub const VENDOR_MICROSOFT: u32 = 0x1414;

/// A `major.minor` version (a CUDA compute capability or CUDA version).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MajorMinor(pub u32, pub u32);

impl MajorMinor {
    /// Parse `"8.6"`.
    pub fn parse(s: &str) -> Option<Self> {
        let (a, b) = s.trim().split_once('.')?;
        Some(MajorMinor(a.parse().ok()?, b.parse().ok()?))
    }
}

impl std::fmt::Display for MajorMinor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

/// One graphics adapter as DXGI (and, for NVIDIA, NVML) reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    /// The PCI vendor ID.
    pub vendor_id: u32,
    /// Its name.
    pub name: String,
    /// Dedicated video memory, MiB (from NVML for NVIDIA when known).
    pub vram_mb: Option<u64>,
    /// DXGI's software flag (the Basic Render Driver).
    pub software: bool,
    /// The PCI bus ID (NVML), for `CUDA_VISIBLE_DEVICES`.
    pub pci_bus_id: Option<String>,
    /// NVIDIA only: the compute capability (NVML).
    pub cuda_compute_capability: Option<MajorMinor>,
    /// NVIDIA only: the highest CUDA version the driver supports (NVML).
    pub driver_cuda_version: Option<MajorMinor>,
}

impl Adapter {
    /// The maker.
    pub fn vendor(&self) -> GpuVendor {
        match self.vendor_id {
            VENDOR_NVIDIA => GpuVendor::Nvidia,
            VENDOR_AMD => GpuVendor::Amd,
            VENDOR_INTEL => GpuVendor::Intel,
            _ => GpuVendor::Other,
        }
    }

    /// A hardware GPU: not DXGI's software adapter, not Microsoft's.
    pub fn is_hardware(&self) -> bool {
        !self.software && self.vendor_id != VENDOR_MICROSOFT
    }
}

/// What the `cuda` tier needs: from the engine pack's manifest when there
/// is one, else the defaults (`docs/research/gpu-tiers.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CudaNeeds {
    /// The lowest compute capability.
    pub min_compute_capability: MajorMinor,
    /// The lowest CUDA version the driver must support.
    pub min_driver_cuda: MajorMinor,
    /// The least video memory, MiB (4 GiB, to confirm in P1-06).
    pub min_vram_mb: u64,
}

impl Default for CudaNeeds {
    /// AliceVision 3.3 built with CUDA 12 runs on compute capability 5.0 and
    /// newer; 4 GiB of video memory until P1-06 measures it.
    fn default() -> Self {
        CudaNeeds {
            min_compute_capability: MajorMinor(5, 0),
            min_driver_cuda: MajorMinor(12, 0),
            min_vram_mb: 4096,
        }
    }
}

/// Order: `cuda` > `other_gpu` > `cpu`.
pub fn rank(tier: Tier) -> u8 {
    match tier {
        Tier::Cuda => 2,
        Tier::OtherGpu => 1,
        Tier::Cpu => 0,
    }
}

/// The lower of two tiers.
pub fn lower(a: Tier, b: Tier) -> Tier {
    if rank(a) <= rank(b) { a } else { b }
}

/// A person's pin is a ceiling: the effective tier is the lower of the
/// detected tier and the pin (`photos-to-cad.md`, "A pinned lower tier").
pub fn effective(detected: Tier, pinned: Option<Tier>) -> Tier {
    pinned.map_or(detected, |p| lower(detected, p))
}

/// Does this NVIDIA adapter qualify for `cuda`?
fn qualifies(a: &Adapter, needs: &CudaNeeds) -> bool {
    a.vendor_id == VENDOR_NVIDIA
        && a.is_hardware()
        && a.cuda_compute_capability
            .is_some_and(|cc| cc >= needs.min_compute_capability)
        && a.driver_cuda_version
            .is_some_and(|v| v >= needs.min_driver_cuda)
        && a.vram_mb.is_some_and(|m| m >= needs.min_vram_mb)
}

/// The detected tier and the GPU it would use: `cuda` with the qualifying
/// NVIDIA GPU of the highest compute capability, then the most memory;
/// else `other_gpu` with the hardware adapter with the most memory; else
/// `cpu` (no hardware GPU).
pub fn classify(adapters: &[Adapter], needs: &CudaNeeds) -> (Tier, Option<Adapter>) {
    let best_cuda = adapters
        .iter()
        .filter(|a| qualifies(a, needs))
        .max_by_key(|a| (a.cuda_compute_capability, a.vram_mb));
    if let Some(a) = best_cuda {
        return (Tier::Cuda, Some(a.clone()));
    }
    let best_other = adapters
        .iter()
        .filter(|a| a.is_hardware())
        .max_by_key(|a| a.vram_mb.unwrap_or(0));
    match best_other {
        Some(a) => (Tier::OtherGpu, Some(a.clone())),
        None => (Tier::Cpu, None),
    }
}

/// A GPU as `ComputeStatus` shows it (`mcp-tools.md`, `Gpu`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GpuView {
    /// The maker.
    pub vendor: GpuVendor,
    /// Its name.
    pub name: String,
    /// Video memory, MiB.
    pub vram_mb: Option<u64>,
    /// NVIDIA: the compute capability.
    pub cuda_compute_capability: Option<String>,
    /// NVIDIA: the driver's CUDA version.
    pub driver_cuda_version: Option<String>,
}

impl From<&Adapter> for GpuView {
    fn from(a: &Adapter) -> Self {
        GpuView {
            vendor: a.vendor(),
            name: a.name.clone(),
            vram_mb: a.vram_mb,
            cuda_compute_capability: a.cuda_compute_capability.map(|v| v.to_string()),
            driver_cuda_version: a.driver_cuda_version.map(|v| v.to_string()),
        }
    }
}

/// The protocol's `gpu` of a `run` message.
pub fn run_gpu(a: &Adapter) -> refab_protocol::worker::Gpu {
    refab_protocol::worker::Gpu {
        vendor: a.vendor(),
        name: a.name.clone(),
        pci_bus_id: a.pci_bus_id.clone().unwrap_or_default(),
        vram_mb: a.vram_mb.unwrap_or(0),
        cuda_compute_capability: a.cuda_compute_capability.map(|v| v.to_string()),
        driver_cuda_version: a.driver_cuda_version.map(|v| v.to_string()),
    }
}

/// The wire name of a tier.
pub fn tier_str(tier: Tier) -> &'static str {
    match tier {
        Tier::Cuda => "cuda",
        Tier::OtherGpu => "other_gpu",
        Tier::Cpu => "cpu",
    }
}

/// A tier from its wire name.
pub fn parse_tier(s: &str) -> Option<Tier> {
    match s {
        "cuda" => Some(Tier::Cuda),
        "other_gpu" => Some(Tier::OtherGpu),
        "cpu" => Some(Tier::Cpu),
        _ => None,
    }
}
