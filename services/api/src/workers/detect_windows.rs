//! GPU detection on Windows (`docs/research/gpu-tiers.md`): DXGI lists the
//! adapters; for NVIDIA, NVML from the installed driver (`nvml.dll`, loaded
//! at run time from the system folder; Refab never ships it) adds the
//! driver's CUDA version and each GPU's compute capability, memory and PCI
//! bus ID, matched to the DXGI adapters by PCI device ID.
//!
//! Built and type-checked for Windows; tested on a Windows PC only. The
//! tier logic itself (`tier`) is tested everywhere from injected lists.
//
// DXGI is COM and NVML a C library loaded at run time: both are FFI, so this
// module allows `unsafe` (the workspace denies it by default). Each call is
// one `unsafe` block with its safety argument next to it.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_void};

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use super::tier::{Adapter, MajorMinor, VENDOR_NVIDIA};

/// One DXGI adapter with its PCI device ID, for matching NVML's.
struct Listed {
    adapter: Adapter,
    device_id: u32,
}

/// Every adapter, NVIDIA ones completed from NVML when it loads.
pub fn adapters() -> Result<Vec<Adapter>, String> {
    let mut listed = dxgi_adapters()?;
    if listed.iter().any(|l| l.adapter.vendor_id == VENDOR_NVIDIA) {
        match nvml_devices() {
            Ok(devices) => merge(&mut listed, devices),
            Err(e) => tracing::info!(error = %e, "NVML is not available: no CUDA facts"),
        }
    }
    Ok(listed.into_iter().map(|l| l.adapter).collect())
}

fn dxgi_adapters() -> Result<Vec<Listed>, String> {
    // SAFETY: a plain COM factory call; no COM apartment is needed for DXGI.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| format!("DXGI: {e}"))?;
    let mut out = Vec::new();
    for i in 0..64u32 {
        // SAFETY: `factory` is a live interface; the index is in range or the
        // call returns DXGI_ERROR_NOT_FOUND.
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(format!("DXGI adapter {i}: {e}")),
        };
        // SAFETY: `adapter` is a live interface.
        let desc = unsafe { adapter.GetDesc1() }.map_err(|e| format!("DXGI desc: {e}"))?;
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        out.push(Listed {
            adapter: Adapter {
                vendor_id: desc.VendorId,
                name: String::from_utf16_lossy(&desc.Description[..len]),
                vram_mb: Some(desc.DedicatedVideoMemory as u64 / (1024 * 1024)),
                software: desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0,
                pci_bus_id: None,
                cuda_compute_capability: None,
                driver_cuda_version: None,
            },
            device_id: desc.DeviceId,
        });
    }
    Ok(out)
}

/// One NVIDIA GPU as NVML reports it.
struct NvmlDevice {
    name: String,
    device_id: u32,
    pci_bus_id: String,
    vram_mb: u64,
    compute_capability: MajorMinor,
    driver_cuda: Option<MajorMinor>,
}

fn merge(listed: &mut [Listed], devices: Vec<NvmlDevice>) {
    let mut devices: Vec<Option<NvmlDevice>> = devices.into_iter().map(Some).collect();
    for l in listed
        .iter_mut()
        .filter(|l| l.adapter.vendor_id == VENDOR_NVIDIA)
    {
        let found = devices
            .iter()
            .position(|d| d.as_ref().is_some_and(|d| d.device_id == l.device_id))
            .or_else(|| {
                devices
                    .iter()
                    .position(|d| d.as_ref().is_some_and(|d| d.name == l.adapter.name))
            });
        if let Some(d) = found.and_then(|i| devices[i].take()) {
            l.adapter.pci_bus_id = Some(d.pci_bus_id);
            l.adapter.vram_mb = Some(d.vram_mb);
            l.adapter.cuda_compute_capability = Some(d.compute_capability);
            l.adapter.driver_cuda_version = d.driver_cuda;
        }
    }
}

type NvmlReturn = i32;
type NvmlDeviceHandle = *mut c_void;

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
struct NvmlPciInfo {
    bus_id_legacy: [c_char; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_device_id: u32,
    pci_sub_system_id: u32,
    bus_id: [c_char; 32],
}

/// The loaded `nvml.dll`, freed (after `nvmlShutdown`) when dropped.
struct Nvml {
    lib: isize,
    initialised: bool,
}

impl Nvml {
    fn load() -> Result<Nvml, String> {
        let name: Vec<u16> = "nvml.dll".encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name, searched for in System32 only (never
        // the current folder), where the NVIDIA driver installs it.
        let lib = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if lib.is_null() {
            return Err("nvml.dll is not installed (no NVIDIA driver)".into());
        }
        Ok(Nvml {
            lib: lib as isize,
            initialised: false,
        })
    }

    /// The address of `symbol` (NUL-terminated).
    fn symbol(&self, symbol: &CStr) -> Result<*const c_void, String> {
        // SAFETY: the library is loaded; `symbol` is NUL-terminated.
        let f = unsafe { GetProcAddress(self.lib as _, symbol.as_ptr().cast()) };
        f.map(|f| f as *const c_void)
            .ok_or_else(|| format!("nvml.dll lacks {}", symbol.to_string_lossy()))
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        if self.initialised
            && let Ok(f) = self.symbol(c"nvmlShutdown")
        {
            // SAFETY: nvmlShutdown has this signature in every NVML version;
            // it is called once, after a successful nvmlInit_v2.
            let shutdown: unsafe extern "C" fn() -> NvmlReturn = unsafe { std::mem::transmute(f) };
            // SAFETY: as above.
            unsafe { shutdown() };
        }
        // SAFETY: the module handle from LoadLibraryExW, freed once.
        unsafe { FreeLibrary(self.lib as _) };
    }
}

fn check(what: &str, rc: NvmlReturn) -> Result<(), String> {
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("NVML {what} failed ({rc})"))
    }
}

fn c_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Every NVIDIA GPU NVML sees.
fn nvml_devices() -> Result<Vec<NvmlDevice>, String> {
    let mut nvml = Nvml::load()?;
    // SAFETY (every transmute below): each symbol is looked up by its exact
    // NVML name, and the function type is that name's documented C
    // signature (nvml.h), stable across NVML versions.
    let init: unsafe extern "C" fn() -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlInit_v2")?) };
    // SAFETY: as above; no arguments.
    check("init", unsafe { init() })?;
    nvml.initialised = true;

    let cuda_version: unsafe extern "C" fn(*mut i32) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlSystemGetCudaDriverVersion_v2")?) };
    let count: unsafe extern "C" fn(*mut u32) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetCount_v2")?) };
    let by_index: unsafe extern "C" fn(u32, *mut NvmlDeviceHandle) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetHandleByIndex_v2")?) };
    let get_name: unsafe extern "C" fn(NvmlDeviceHandle, *mut c_char, u32) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetName")?) };
    let get_cc: unsafe extern "C" fn(NvmlDeviceHandle, *mut i32, *mut i32) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetCudaComputeCapability")?) };
    let get_memory: unsafe extern "C" fn(NvmlDeviceHandle, *mut NvmlMemory) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetMemoryInfo")?) };
    let get_pci: unsafe extern "C" fn(NvmlDeviceHandle, *mut NvmlPciInfo) -> NvmlReturn =
        unsafe { std::mem::transmute(nvml.symbol(c"nvmlDeviceGetPciInfo_v3")?) };

    let mut v = 0i32;
    // SAFETY: a valid out-pointer.
    let driver_cuda = (unsafe { cuda_version(&mut v) } == 0 && v > 0)
        .then_some(MajorMinor((v / 1000) as u32, ((v % 1000) / 10) as u32));
    let mut n = 0u32;
    // SAFETY: a valid out-pointer.
    check("device count", unsafe { count(&mut n) })?;

    let mut out = Vec::new();
    for i in 0..n.min(16) {
        let mut dev: NvmlDeviceHandle = std::ptr::null_mut();
        // SAFETY: `i` < the count; a valid out-pointer.
        if unsafe { by_index(i, &mut dev) } != 0 {
            continue;
        }
        let mut name = [0 as c_char; 96];
        let mut major = 0i32;
        let mut minor = 0i32;
        // SAFETY: zeroed POD out-structures, valid for the calls below.
        let mut memory: NvmlMemory = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        let mut pci: NvmlPciInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `dev` came from NVML; every pointer is a valid local of the
        // size given or of the type NVML writes.
        let ok = unsafe {
            get_name(dev, name.as_mut_ptr(), name.len() as u32) == 0
                && get_cc(dev, &mut major, &mut minor) == 0
                && get_memory(dev, &mut memory) == 0
                && get_pci(dev, &mut pci) == 0
        };
        if !ok {
            continue;
        }
        out.push(NvmlDevice {
            name: c_string(&name),
            device_id: pci.pci_device_id >> 16,
            pci_bus_id: c_string(&pci.bus_id),
            vram_mb: memory.total / (1024 * 1024),
            compute_capability: MajorMinor(major.max(0) as u32, minor.max(0) as u32),
            driver_cuda,
        });
    }
    Ok(out)
}
