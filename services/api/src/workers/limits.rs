//! Each task's limits, lane and outputs (`worker-protocol.md`, "Tasks" and
//! "Limits"). The numbers live here, not in settings; they are a first
//! setting, to confirm on real scans in P1-06, P1-07 and P1-08.

use refab_protocol::worker::{Limits, Task, Tier};

/// Which queue a task waits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    /// One run at a time (`photogrammetry.reconstruct`, `mesh.clean_scale`).
    Heavy,
    /// Up to two at a time.
    Light,
}

impl Lane {
    /// How many runs of the lane run at once.
    pub fn width(self) -> usize {
        match self {
            Lane::Heavy => 1,
            Lane::Light => 2,
        }
    }
}

/// At most this many runs wait in all; more are refused (`busy`).
pub const MAX_QUEUED: usize = 20;

/// A single output is at most 512 MiB.
pub const MAX_OUTPUT_BYTES: u64 = 512 * 1024 * 1024;

/// The task's lane.
pub fn lane(task: Task) -> Lane {
    match task {
        Task::PhotogrammetryReconstruct | Task::MeshCleanScale => Lane::Heavy,
        _ => Lane::Light,
    }
}

const GIB: u64 = 1024;

/// The task's default limits on a PC with `total_memory_mb` of memory.
/// `noop.echo` takes what its caller gives (tests only); these are its
/// defaults otherwise. `cad.build` gets 10 minutes with a `split`.
pub fn default_limits(task: Task, tier: Tier, total_memory_mb: Option<u64>, split: bool) -> Limits {
    let (time_s, memory_mb) = match task {
        Task::NoopEcho => (60, GIB),
        Task::PhotogrammetryReconstruct => {
            let three_quarters = total_memory_mb.map_or(16 * GIB, |m| m * 3 / 4);
            let time = if tier == Tier::Cuda {
                60 * 60
            } else {
                180 * 60
            };
            (time, (16 * GIB).min(three_quarters))
        }
        Task::MeshCleanScale => (20 * 60, 8 * GIB),
        Task::MeshPrepare => (10 * 60, 4 * GIB),
        Task::CadInspect => (5 * 60, 4 * GIB),
        Task::MeshMeasure => (2 * 60, 2 * GIB),
        Task::CadBuild => (if split { 10 * 60 } else { 5 * 60 }, 4 * GIB),
    };
    let (output_mb, disk_mb) = if task == Task::PhotogrammetryReconstruct {
        (2048, 30_720)
    } else {
        (512, 2048)
    };
    Limits {
        time_s,
        memory_mb,
        output_mb,
        disk_mb,
    }
}

/// The output names a task may return.
pub fn output_allowed(task: Task, name: &str) -> bool {
    let render = name
        .strip_prefix("render_")
        .is_some_and(|v| matches!(v, "iso" | "front" | "top" | "right"));
    let piece = name.strip_prefix("piece_").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    });
    match task {
        Task::NoopEcho => name == "echo",
        Task::PhotogrammetryReconstruct => matches!(name, "mesh" | "cameras" | "markers"),
        Task::MeshCleanScale | Task::MeshPrepare => {
            matches!(name, "clean" | "cad_mesh" | "preview") || render
        }
        Task::CadInspect => matches!(name, "clean" | "preview") || render,
        Task::MeshMeasure => false,
        Task::CadBuild => {
            matches!(name, "step" | "stl" | "3mf" | "glb" | "plate") || render || piece
        }
    }
}

/// The media type an output must carry, from its file's extension
/// (`worker-protocol.md`, "Checking outputs"); `noop.echo`'s `echo` is
/// `application/octet-stream`.
pub fn media_type(task: Task, name: &str, path: &str) -> Option<&'static str> {
    if task == Task::NoopEcho && name == "echo" {
        return Some("application/octet-stream");
    }
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "stl" => "model/stl",
        "3mf" => "model/3mf",
        "step" | "stp" => "model/step",
        "glb" => "model/gltf-binary",
        "ply" => "application/x-ply",
        "png" => "image/png",
        "json" => "application/json",
        _ => return None,
    })
}

/// The files-store kind an output is kept as.
pub fn file_kind(media_type: &str) -> &'static str {
    match media_type {
        "model/step" => "cad",
        "image/png" => "render",
        "application/json" | "application/x-ply" => "scan",
        "model/stl" | "model/3mf" | "model/gltf-binary" => "mesh",
        _ => "other",
    }
}
