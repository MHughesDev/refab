//! `Copy` for text that holds a secret (an agent's set-up text with its
//! token; `desktop-app.md`, "Keeping the token safe"): put on the Windows
//! clipboard marked as excluded from clipboard history, cloud clipboard and
//! clipboard monitors, and cleared after [`CLEAR_AFTER`] if it still holds
//! the text. Never logged, never written to a file.

use std::time::Duration;

/// How long the text stays on the clipboard.
pub const CLEAR_AFTER: Duration = Duration::from_secs(60);

/// Why the text could not be copied.
#[derive(Debug, PartialEq, Eq)]
pub struct CopyError;

/// Copy `text`; returns the clipboard's sequence number after the copy,
/// which [`clear_if_unchanged`] compares.
///
/// `unsafe_code` stays denied for the crate (workspace lints); the Win32
/// clipboard has no safe binding, so only this function and
/// [`clear_if_unchanged`] allow it, each block with its reason.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn copy_excluded(text: &str) -> Result<u32, CopyError> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use zeroize::Zeroizing;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Put `bytes` on the open clipboard under `format`.
    unsafe fn put(format: u32, bytes: &[u8]) -> bool {
        // SAFETY: the clipboard is open; the memory is moveable global memory
        // the clipboard owns once `SetClipboardData` succeeds, and is freed
        // here if it does not.
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
            if mem.is_null() {
                return false;
            }
            let ptr = GlobalLock(mem).cast::<u8>();
            if ptr.is_null() {
                GlobalFree(mem);
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            GlobalUnlock(mem);
            if SetClipboardData(format, mem).is_null() {
                GlobalFree(mem);
                return false;
            }
            true
        }
    }

    let text: Zeroizing<Vec<u8>> = Zeroizing::new(
        text.encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect(),
    );
    // SAFETY: plain Win32 clipboard calls, opened and closed here.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err(CopyError);
        }
        let ok = EmptyClipboard() != 0 && put(u32::from(CF_UNICODETEXT), &text) && {
            let zero = 0u32.to_le_bytes();
            let exclude = RegisterClipboardFormatW(
                wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr(),
            );
            let history = RegisterClipboardFormatW(wide("CanIncludeInClipboardHistory").as_ptr());
            let cloud = RegisterClipboardFormatW(wide("CanUploadToCloudClipboard").as_ptr());
            exclude != 0
                && history != 0
                && cloud != 0
                && put(exclude, &zero)
                && put(history, &zero)
                && put(cloud, &zero)
        };
        if !ok {
            EmptyClipboard();
        }
        CloseClipboard();
        if ok {
            Ok(GetClipboardSequenceNumber())
        } else {
            Err(CopyError)
        }
    }
}

/// Empty the clipboard if nothing was copied since `sequence`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn clear_if_unchanged(sequence: u32) {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    };
    // SAFETY: plain Win32 clipboard calls, opened and closed here.
    unsafe {
        if GetClipboardSequenceNumber() != sequence {
            return;
        }
        if OpenClipboard(std::ptr::null_mut()) != 0 {
            EmptyClipboard();
            CloseClipboard();
        }
    }
}

/// Elsewhere (tests on Linux): there is no clipboard to use.
#[cfg(not(windows))]
pub fn copy_excluded(_text: &str) -> Result<u32, CopyError> {
    Err(CopyError)
}

/// Elsewhere: nothing to clear.
#[cfg(not(windows))]
pub fn clear_if_unchanged(_sequence: u32) {}
