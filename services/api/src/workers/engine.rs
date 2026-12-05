//! The engine pack (`worker-protocol.md`, "The engine pack and compute tier
//! inputs"; ADR-0032, ADR-0034): an optional folder with a manifest,
//! `engine.json`. A missing or unreadable pack, a `build` other than
//! `refab`, or a listed programs folder that is missing all mean no engine
//! pack.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use refab_protocol::worker::Tier;
use serde::Deserialize;

use super::tier::{CudaNeeds, MajorMinor, parse_tier};

/// A pipeline of `photogrammetry.reconstruct`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipeline {
    /// Depth maps and a dense mesh.
    Full,
    /// From the sparse reconstruction, on the CPU.
    Draft,
}

impl Pipeline {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Pipeline::Full => "full",
            Pipeline::Draft => "draft",
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawPipeline {
    tiers: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawCuda {
    min_compute_capability: String,
    min_driver_cuda: String,
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    name: String,
    version: String,
    build: String,
    programs_dir: String,
    #[serde(default)]
    pipelines: BTreeMap<String, RawPipeline>,
    #[serde(default)]
    cuda: Option<RawCuda>,
}

/// A usable engine pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnginePack {
    /// `alicevision`.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The pack's folder (absolute).
    pub root: PathBuf,
    /// Its programs folder, relative to `root`.
    pub programs_dir: String,
    /// The tiers the `full` pipeline runs on.
    pub full_tiers: Vec<Tier>,
    /// What `cuda` needs, from the manifest.
    pub cuda: Option<CudaNeeds>,
}

impl EnginePack {
    /// Read `<root>/engine.json`. `Err` says why there is no engine pack.
    pub fn read(root: &Path) -> Result<EnginePack, String> {
        let text = std::fs::read_to_string(root.join("engine.json"))
            .map_err(|e| format!("no engine pack manifest: {e}"))?;
        Self::parse(root, &text)
    }

    /// Check a manifest's text; `root` is the pack's folder.
    pub fn parse(root: &Path, text: &str) -> Result<EnginePack, String> {
        let raw: RawManifest =
            serde_json::from_str(text).map_err(|e| format!("unreadable engine.json: {e}"))?;
        if raw.build != "refab" {
            return Err("the engine pack is not Refab's own build".into());
        }
        let programs_ok = !raw.programs_dir.is_empty()
            && raw
                .programs_dir
                .split(['/', '\\'])
                .all(|s| !s.is_empty() && s != "." && s != ".." && !s.contains(':'));
        if !programs_ok {
            return Err("engine.json names a bad programs folder".into());
        }
        if !root.join(&raw.programs_dir).is_dir() {
            return Err("the engine pack's programs folder is missing".into());
        }
        let full_tiers = raw
            .pipelines
            .get("full")
            .map(|p| p.tiers.iter().filter_map(|t| parse_tier(t)).collect())
            .unwrap_or_default();
        let cuda = match raw.cuda {
            Some(c) => Some(CudaNeeds {
                min_compute_capability: MajorMinor::parse(&c.min_compute_capability)
                    .ok_or("engine.json: bad cuda.min_compute_capability")?,
                min_driver_cuda: MajorMinor::parse(&c.min_driver_cuda)
                    .ok_or("engine.json: bad cuda.min_driver_cuda")?,
                ..CudaNeeds::default()
            }),
            None => None,
        };
        Ok(EnginePack {
            name: raw.name,
            version: raw.version,
            root: root.to_owned(),
            programs_dir: raw.programs_dir,
            full_tiers,
            cuda,
        })
    }

    /// The pipeline and tier a scan runs on a PC of `effective` tier: `full`
    /// on that tier when the pack lists it, otherwise `draft` on `cpu`.
    pub fn choose(&self, effective: Tier) -> (Pipeline, Tier) {
        if effective != Tier::Cpu && self.full_tiers.contains(&effective) {
            (Pipeline::Full, effective)
        } else {
            (Pipeline::Draft, Tier::Cpu)
        }
    }

    /// The `engine` of a `run` message.
    pub fn run_engine(&self) -> refab_protocol::worker::Engine {
        refab_protocol::worker::Engine {
            name: self.name.clone(),
            version: self.version.clone(),
            root: self.root.display().to_string(),
            programs_dir: self.programs_dir.clone(),
        }
    }
}
