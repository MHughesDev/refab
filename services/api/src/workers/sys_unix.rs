//! Worker containment on Linux and macOS (development and CI only; the
//! product ships on Windows): the worker leads its own process group at a
//! lower priority; the host sums the group's resident memory (Linux, from
//! `/proc`) and kills the whole group on any limit, on cancel and when the
//! host stops (`worker-protocol.md`, "The worker process").
//
// `killpg`, `setpriority` and `statvfs` are FFI calls, so this module allows
// `unsafe` (the workspace denies it by default). Each call is one `unsafe`
// block with its safety argument next to it.
#![allow(unsafe_code)]

use std::os::unix::process::CommandExt as _;
use std::path::Path;

/// The worker's process group.
pub struct Containment {
    pgid: i32,
    memory_limit_kb: u64,
}

/// Put the command in a new process group (before it is spawned).
pub fn prepare(command: &mut std::process::Command) {
    command.process_group(0);
}

impl Containment {
    /// Contain the just-spawned process `pid` with a memory limit.
    pub fn attach(pid: u32, memory_limit_mb: u64) -> std::io::Result<Containment> {
        let pgid = i32::try_from(pid).map_err(std::io::Error::other)?;
        // SAFETY: setpriority takes plain integers and touches no memory of
        // ours. A failure only leaves the priority unchanged.
        unsafe {
            libc::setpriority(libc::PRIO_PGRP, pgid as libc::id_t, 10);
        }
        Ok(Containment {
            pgid,
            memory_limit_kb: memory_limit_mb.saturating_mul(1024),
        })
    }

    /// The group's resident memory, KiB (Linux; `None` elsewhere).
    pub fn resident_kb(&self) -> Option<u64> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let mut total = 0u64;
        for entry in std::fs::read_dir("/proc").ok()?.flatten() {
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // `pid (comm) state ppid pgrp …`: comm may hold spaces, so split
            // after its closing parenthesis.
            let Some((_, rest)) = stat.rsplit_once(')') else {
                continue;
            };
            let pgrp = rest
                .split_whitespace()
                .nth(2)
                .and_then(|s| s.parse::<i32>().ok());
            if pgrp != Some(self.pgid) {
                continue;
            }
            let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
                continue;
            };
            let rss = status
                .lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            total += rss;
        }
        Some(total)
    }

    /// Is the group over its memory limit now?
    pub fn over_memory(&mut self) -> bool {
        self.resident_kb()
            .is_some_and(|kb| kb > self.memory_limit_kb)
    }

    /// Whether the operating system itself ended the run for its memory
    /// (Windows only; never here).
    pub fn memory_limit_hit(&self) -> bool {
        false
    }

    /// Kill every process of the group.
    pub fn kill(&mut self) {
        // SAFETY: killpg takes plain integers. The group is the worker's own
        // (it leads it); a group that is already gone returns ESRCH.
        unsafe {
            libc::killpg(self.pgid, libc::SIGKILL);
        }
    }
}

impl Drop for Containment {
    fn drop(&mut self) {
        // Nothing of a run outlives it: a leftover grandchild dies too.
        self.kill();
    }
}

/// Free space on the disk holding `dir`, MiB.
pub fn free_disk_mb(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe {
        // SAFETY: statvfs is plain old data; all zeroes is a valid value.
        std::mem::zeroed()
    };
    // SAFETY: `path` is a valid NUL-terminated string and `stat` a valid,
    // writable statvfs for the duration of the call.
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    let bytes = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
    Some(bytes / (1024 * 1024))
}

/// The memory of this PC, MiB (Linux; `None` elsewhere).
pub fn total_memory_mb() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = info
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    Some(kb / 1024)
}
