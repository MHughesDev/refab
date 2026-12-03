//! Worker containment on Windows (`worker-protocol.md`, "Windows job
//! object"): the process is created suspended, put in a new job object and
//! only then resumed, so neither it nor any program it starts can escape.
//! The job kills every process when its handle closes (the server holds the
//! only one), limits the whole tree's memory and its process count, runs at
//! below-normal priority and has the UI limits. The memory limit is
//! reported through the job's completion port.
//!
//! Built and type-checked for Windows; tested on a Windows PC only (CI runs
//! the Linux side, `sys_unix`).
//
// Job objects, Toolhelp and completion ports are FFI calls, so this module
// allows `unsafe` (the workspace denies it by default). Each call is one
// `unsafe` block with its safety argument next to it.
#![allow(unsafe_code)]

use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_ASSOCIATE_COMPLETION_PORT, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

/// `JOB_OBJECT_MSG_JOB_MEMORY_LIMIT`: a process of the job tried to commit
/// memory over the job's limit.
const JOB_OBJECT_MSG_JOB_MEMORY_LIMIT: u32 = 10;

/// At most this many processes in a job.
const MAX_PROCESSES: u32 = 32;

/// The worker's job object.
pub struct Containment {
    /// The job's handle, as an integer so the struct is `Send`.
    job: isize,
    memory_hit: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// Create the process suspended, at below-normal priority, without a
/// console window (before it is spawned).
pub fn prepare(command: &mut std::process::Command) {
    command.creation_flags(CREATE_SUSPENDED | BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
}

fn last_error(what: &str) -> std::io::Error {
    let e = std::io::Error::last_os_error();
    std::io::Error::new(e.kind(), format!("{what}: {e}"))
}

fn handle(h: isize) -> HANDLE {
    h as HANDLE
}

impl Containment {
    /// Put the suspended process `process` (its handle, as an integer;
    /// `pid` its ID) in a new job with the limits, then resume it.
    pub fn attach(process: isize, pid: u32, memory_limit_mb: u64) -> std::io::Result<Containment> {
        // SAFETY: no security attributes and no name: a new, unnamed job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(last_error("CreateJobObjectW"));
        }
        let containment = Containment {
            job: job as isize,
            memory_hit: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
        };

        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is plain old data.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_JOB_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        limits.BasicLimitInformation.ActiveProcessLimit = MAX_PROCESSES;
        limits.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        limits.JobMemoryLimit =
            usize::try_from(memory_limit_mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
        // SAFETY: `job` is our open job handle; the pointer and size describe
        // `limits`, alive for the call.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("job limits"));
        }

        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        };
        // SAFETY: as above, for `ui`.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                (&raw const ui).cast(),
                size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("job UI limits"));
        }

        containment.watch_memory()?;

        // SAFETY: `job` and `process` are open handles; the process is
        // suspended, so nothing of it has run yet.
        if unsafe { AssignProcessToJobObject(job, handle(process)) } == 0 {
            return Err(last_error("AssignProcessToJobObject"));
        }
        resume_threads(pid)?;
        Ok(containment)
    }

    /// A completion port for the job's messages, read on its own thread:
    /// the memory limit's message sets a flag the host polls.
    fn watch_memory(&self) -> std::io::Result<()> {
        // SAFETY: a new completion port, not tied to any file.
        let port =
            unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(last_error("CreateIoCompletionPort"));
        }
        let assoc = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: std::ptr::null_mut(),
            CompletionPort: port,
        };
        // SAFETY: our open job handle; the pointer and size describe `assoc`.
        let ok = unsafe {
            SetInformationJobObject(
                handle(self.job),
                JobObjectAssociateCompletionPortInformation,
                (&raw const assoc).cast(),
                size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
            )
        };
        if ok == 0 {
            // SAFETY: the port is ours and no one else uses it.
            unsafe { CloseHandle(port) };
            return Err(last_error("job completion port"));
        }
        let port = port as isize;
        let hit = self.memory_hit.clone();
        let stop = self.stop.clone();
        std::thread::Builder::new()
            .name("worker-job-port".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let mut code = 0u32;
                    let mut key = 0usize;
                    let mut overlapped: *mut OVERLAPPED = std::ptr::null_mut();
                    // SAFETY: the port stays open until this thread closes it
                    // below; the out-pointers are valid locals.
                    let ok = unsafe {
                        GetQueuedCompletionStatus(
                            handle(port),
                            &mut code,
                            &mut key,
                            &mut overlapped,
                            250,
                        )
                    };
                    if ok != 0 && code == JOB_OBJECT_MSG_JOB_MEMORY_LIMIT {
                        hit.store(true, Ordering::Relaxed);
                    }
                }
                // SAFETY: only this thread holds the port.
                unsafe { CloseHandle(handle(port)) };
            })
            .map_err(std::io::Error::other)?;
        Ok(())
    }

    /// Whether the job reported a process over its memory limit.
    pub fn memory_limit_hit(&self) -> bool {
        self.memory_hit.load(Ordering::Relaxed)
    }

    /// The job object enforces the limit itself; nothing to measure.
    pub fn over_memory(&mut self) -> bool {
        self.memory_limit_hit()
    }

    /// End every process of the job.
    pub fn kill(&mut self) {
        // SAFETY: our open job handle.
        unsafe {
            TerminateJobObject(handle(self.job), 1);
        }
    }
}

impl Drop for Containment {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // SAFETY: the job handle is ours and closed once; with
        // KILL_ON_JOB_CLOSE this ends any process left in the job.
        unsafe {
            CloseHandle(handle(self.job));
        }
    }
}

/// Resume every thread of the suspended process `pid` (its first thread;
/// nothing else exists yet).
fn resume_threads(pid: u32) -> std::io::Result<()> {
    // SAFETY: a snapshot of every thread on the system; closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateToolhelp32Snapshot"));
    }
    // SAFETY: THREADENTRY32 is plain old data; dwSize is set as required.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut resumed = 0;
    // SAFETY: `snap` is open and `entry` valid and sized.
    let mut more = unsafe { Thread32First(snap, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: opening a thread by ID; the handle is closed below.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if !thread.is_null() {
                // SAFETY: an open thread handle with THREAD_SUSPEND_RESUME.
                unsafe {
                    ResumeThread(thread);
                    CloseHandle(thread);
                }
                resumed += 1;
            }
        }
        // SAFETY: as for Thread32First.
        more = unsafe { Thread32Next(snap, &mut entry) } != 0;
    }
    // SAFETY: the snapshot handle is ours.
    unsafe { CloseHandle(snap) };
    if resumed == 0 {
        return Err(std::io::Error::other("the worker's thread was not found"));
    }
    Ok(())
}

/// Free space on the disk holding `dir`, MiB.
pub fn free_disk_mb(dir: &Path) -> Option<u64> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated; `free` is a valid out-pointer and the
    // other two may be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free / (1024 * 1024))
}

/// The memory of this PC, MiB.
pub fn total_memory_mb() -> Option<u64> {
    // SAFETY: MEMORYSTATUSEX is plain old data; dwLength is set as required.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a valid, sized out-structure.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullTotalPhys / (1024 * 1024))
}
