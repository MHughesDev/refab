//! Reading the PC's graphics adapters (`photos-to-cad.md`, "Detection"):
//! DXGI for the list, NVML from the installed NVIDIA driver for CUDA facts.
//! A [`Detector`] is injected, so tests give adapter lists; the system one
//! is Windows only (elsewhere it reports no adapter: `cpu`).

use super::tier::Adapter;

/// Lists the PC's graphics adapters. Blocking; the host runs it on a
/// blocking thread with a 5 s limit.
pub trait Detector: Send + Sync + 'static {
    /// Every adapter, software ones included (the tier logic skips them).
    fn adapters(&self) -> Result<Vec<Adapter>, String>;
}

/// A fixed list (tests, and a PC whose detection is not built).
#[derive(Clone, Debug)]
pub struct FixedAdapters(pub Result<Vec<Adapter>, String>);

impl Detector for FixedAdapters {
    fn adapters(&self) -> Result<Vec<Adapter>, String> {
        self.0.clone()
    }
}

impl Default for FixedAdapters {
    fn default() -> Self {
        FixedAdapters(Ok(Vec::new()))
    }
}

/// This PC's adapters: DXGI and NVML on Windows; none elsewhere
/// (development and CI only).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDetector;

impl Detector for SystemDetector {
    fn adapters(&self) -> Result<Vec<Adapter>, String> {
        #[cfg(windows)]
        {
            super::detect_windows::adapters()
        }
        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }
}
