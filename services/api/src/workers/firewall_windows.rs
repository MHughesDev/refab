//! Windows Firewall for Refab's rules (`worker-protocol.md`, "The firewall
//! rules"; P1-22, G-03): rules are read through `INetFwPolicy2` (no
//! administrator needed, and the same in every Windows language) and added
//! or removed with `netsh` from the system folder (an administrator only).
//!
//! Built and type-checked for Windows; its test runs in CI's Windows job,
//! as an administrator, and is skipped otherwise.
//
// COM and the token and folder queries are FFI calls, so this module allows
// `unsafe` (the workspace denies it by default). Each call is one `unsafe`
// block with its safety argument next to it.
#![allow(unsafe_code)]

use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, RPC_E_CHANGED_MODE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NET_FW_ACTION_BLOCK, NET_FW_IP_PROTOCOL_ANY, NET_FW_IP_PROTOCOL_TCP,
    NET_FW_PROFILE2_ALL, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
    NET_FW_RULE_DIR_OUT, NetFwPolicy2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{BSTR, HRESULT};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken,
};

use super::firewall::{FirewallRule, FirewallRules, Netsh, Profiles, Protocol};

/// COM, initialised on this thread for as long as it lives.
struct Com {
    uninit: bool,
}

impl Com {
    fn init() -> Result<Com, String> {
        // SAFETY: no reserved pointer; a thread already in another apartment
        // answers RPC_E_CHANGED_MODE, which still lets us use COM.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Com { uninit: false });
        }
        hr.ok().map_err(|e| format!("COM: {e}"))?;
        Ok(Com { uninit: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balanced with the successful CoInitializeEx above; a
            // `Com` lives in one function, on the thread that made it.
            unsafe { CoUninitialize() };
        }
    }
}

/// Expand `%VAR%` in a path the firewall gives back.
fn expand(path: &str) -> String {
    if !path.contains('%') {
        return path.to_owned();
    }
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain([0])
        .collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated; `buf` is writable for its length.
    let n = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize > buf.len() {
        return path.to_owned();
    }
    let len = (n as usize).saturating_sub(1);
    std::ffi::OsString::from_wide(&buf[..len])
        .to_string_lossy()
        .into_owned()
}

/// Windows Firewall's rules.
pub struct WindowsFirewall;

fn read_rule(rule: &INetFwRule) -> windows::core::Result<FirewallRule> {
    // SAFETY (each call below): a live COM interface pointer of this
    // thread's apartment, read-only getters with out-values the bindings own.
    let program = unsafe { rule.ApplicationName() }?.to_string();
    let enabled = unsafe { rule.Enabled() }? == VARIANT_TRUE;
    let outbound = unsafe { rule.Direction() }? == NET_FW_RULE_DIR_OUT;
    let block = unsafe { rule.Action() }? == NET_FW_ACTION_BLOCK;
    let profiles = profiles_of(unsafe { rule.Profiles() }?);
    let protocol = match unsafe { rule.Protocol() }? {
        p if p == NET_FW_IP_PROTOCOL_ANY.0 => Protocol::Any,
        p if p == NET_FW_IP_PROTOCOL_TCP.0 => Protocol::Tcp,
        p => Protocol::Other(p),
    };
    let local_ports = unsafe { rule.LocalPorts() }?.to_string();
    let remote_addresses = unsafe { rule.RemoteAddresses() }?.to_string();
    let edge_traversal = unsafe { rule.EdgeTraversal() }? == VARIANT_TRUE;
    Ok(FirewallRule {
        program: (!program.is_empty()).then(|| expand(&program)),
        enabled,
        outbound,
        block,
        profiles,
        protocol,
        local_ports: if local_ports.is_empty() {
            "*".into()
        } else {
            local_ports
        },
        remote_addresses,
        edge_traversal,
    })
}

/// The profiles of Windows Firewall's bit mask.
fn profiles_of(mask: i32) -> Profiles {
    if mask == NET_FW_PROFILE2_ALL.0 {
        return Profiles::ALL;
    }
    Profiles {
        domain: mask & NET_FW_PROFILE2_DOMAIN.0 != 0,
        private: mask & NET_FW_PROFILE2_PRIVATE.0 != 0,
        public: mask & NET_FW_PROFILE2_PUBLIC.0 != 0,
    }
}

impl FirewallRules for WindowsFirewall {
    fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String> {
        let _com = Com::init()?;
        // SAFETY: COM is initialised on this thread; the class is Windows
        // Firewall's own policy object, created in this process.
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("Windows Firewall: {e}"))?;
        // SAFETY: a live interface pointer, as above.
        let rules =
            unsafe { policy.Rules() }.map_err(|e| format!("Windows Firewall rules: {e}"))?;
        // SAFETY: a live interface pointer; the BSTR lives across the call.
        match unsafe { rules.Item(&BSTR::from(name)) } {
            Ok(rule) => read_rule(&rule)
                .map(Some)
                .map_err(|e| format!("rule {name}: {e}")),
            Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => Ok(None),
            Err(e) => Err(format!("rule {name}: {e}")),
        }
    }

    fn active_profiles(&self) -> Option<Profiles> {
        let _com = Com::init().ok()?;
        // SAFETY: COM is initialised on this thread; the class is Windows
        // Firewall's own policy object, created in this process.
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }.ok()?;
        // SAFETY: a live interface pointer. No administrator needed.
        let mask = unsafe { policy.CurrentProfileTypes() }.ok()?;
        Some(profiles_of(mask))
    }
}

/// `netsh.exe` in the system folder (never one found on `PATH`).
pub struct SystemNetsh {
    program: PathBuf,
}

impl SystemNetsh {
    /// Find `netsh.exe` in the system folder.
    pub fn new() -> Result<SystemNetsh, String> {
        let mut buf = vec![0u16; 512];
        // SAFETY: `buf` is writable for its length.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() {
            return Err("cannot find the system folder".into());
        }
        let dir = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        Ok(SystemNetsh {
            program: dir.join("netsh.exe"),
        })
    }
}

impl Netsh for SystemNetsh {
    fn run(&self, args: &str) -> Result<(), String> {
        let out = std::process::Command::new(&self.program)
            .raw_arg(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("netsh: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let text = String::from_utf8_lossy(&out.stdout);
            Err(format!("netsh failed ({}): {}", out.status, text.trim()))
        }
    }
}

/// Whether this process runs as an administrator (elevated). Only the
/// real-firewall test needs it.
#[cfg_attr(not(test), allow(dead_code))]
pub fn elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle of this process; `token` is a valid out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    // SAFETY: an open token; the pointer and size describe `elevation`.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    // SAFETY: the token handle is ours.
    unsafe { CloseHandle(token) };
    ok != 0 && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::firewall::{
        FenceRule, RuleState, check_list, firewall_status, rule_list_named, run_command,
        server_rule_named,
    };

    /// The real firewall: add, check and remove rules of a test prefix (three
    /// workers' rules and the server's inbound rule, G-03), for a folder
    /// that does not exist. Only as an administrator (GitHub's Windows
    /// runners are); skipped otherwise.
    #[test]
    fn real_firewall_add_check_remove() {
        if !elevated() {
            eprintln!("skipped: not an administrator");
            return;
        }
        // Not `temp_dir()`: on GitHub's runners it is an 8.3 short path
        // (`RUNNER~1`), which netsh cannot resolve for a program that does
        // not exist. `%LOCALAPPDATA%` is the long form, as a real install's
        // is, and the programs are not created: the installer adds rules for
        // engine programs before they exist.
        let local = std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA");
        let install = PathBuf::from(local).join(format!("refab-fw-test-{}", std::process::id()));
        let mut list: Vec<FenceRule> = rule_list_named("Refab P1-22 test rule: ", &install)
            .into_iter()
            .take(3)
            .collect();
        list.push(server_rule_named(
            "Refab G-03 test rule: refab-api.exe",
            &install,
        ));
        let netsh = SystemNetsh::new().unwrap();
        let rules = WindowsFirewall;

        run_command(&["remove"], &list, &rules, &netsh).unwrap();
        assert!(check_list(&list, &rules).is_err());
        assert!(run_command(&["present"], &list, &rules, &netsh).is_err());

        run_command(&["add"], &list, &rules, &netsh).unwrap();
        // Adding again replaces them: still exactly in place.
        run_command(&["add"], &list, &rules, &netsh).unwrap();
        run_command(&["check"], &list, &rules, &netsh).unwrap();
        let found = rules.rule(&list[0].name).unwrap().unwrap();
        assert_eq!(found, FirewallRule::blocking(&list[0].program));
        // The server's rule reads back exactly as netsh made it: inbound,
        // allow, TCP on the listener's port, Private only, the local subnet
        // only, no edge traversal.
        let server = list.last().unwrap();
        let found = rules.rule(&server.name).unwrap().unwrap();
        assert_eq!(found, FirewallRule::expected(server));
        assert!(found.profiles.private && !found.profiles.public && !found.profiles.domain);
        let status = firewall_status(&list, Ok(&rules));
        assert!(
            status.rules.iter().all(|r| r.state == RuleState::InPlace),
            "{status:?}"
        );

        // The same names for another folder: in place for that one only.
        let mut moved: Vec<FenceRule> =
            rule_list_named("Refab P1-22 test rule: ", &install.join("moved"))
                .into_iter()
                .take(3)
                .collect();
        moved.push(server_rule_named(
            "Refab G-03 test rule: refab-api.exe",
            &install.join("moved"),
        ));
        assert_eq!(check_list(&moved, &rules).unwrap_err().len(), moved.len());

        run_command(&["remove"], &list, &rules, &netsh).unwrap();
        assert_eq!(rules.rule(&list[0].name).unwrap(), None);
        assert_eq!(rules.rule(&server.name).unwrap(), None);
        assert!(run_command(&["check"], &list, &rules, &netsh).is_err());
        let status = firewall_status(&list, Ok(&rules));
        assert!(
            status.rules.iter().all(|r| r.state == RuleState::Missing),
            "{status:?}"
        );
    }
}
