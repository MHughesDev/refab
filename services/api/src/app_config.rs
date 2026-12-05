//! Runtime configuration (ADR-0028). Everything has a default, so the
//! server starts with no configuration at all; the names in `.env.example`
//! override them for development:
//!
//! - `REFAB_DATA_DIR`: the data folder holding `refab.db`, `files\` and
//!   `secrets\` (default `%LOCALAPPDATA%\Refab Data` on Windows: beside
//!   the install folder `%LOCALAPPDATA%\Refab`, never inside it; ADR-0044).
//! - `REFAB_LISTEN_ADDR`: the address to listen on (default
//!   `127.0.0.1:47100`). Only a loopback or private-network address is
//!   accepted: never `0.0.0.0`, `::` or a public address (CLAUDE.md rule 4).
//! - `RUST_LOG`: the log filter (default `info`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

/// The default port on 127.0.0.1.
pub const DEFAULT_PORT: u16 = 47100;

/// Everything `serve` needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    /// The data folder.
    pub data_dir: PathBuf,
    /// Where to listen.
    pub listen_addr: SocketAddr,
}

/// Is `ip` an address the server may listen on: loopback, or a
/// private-network address (IPv4 10/8, 172.16/12, 192.168/16; IPv6 unique
/// local fc00::/7)? Unspecified, link-local, shared (100.64/10) and public
/// addresses are refused.
pub fn bind_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return bind_allowed(IpAddr::V4(v4));
            }
            v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Check a listen address.
pub fn check_listen_addr(addr: SocketAddr) -> Result<SocketAddr, String> {
    if bind_allowed(addr.ip()) {
        Ok(addr)
    } else {
        Err(format!(
            "refusing to listen on {addr}: only loopback (127.0.0.1) or a private-network \
             address is allowed, never all interfaces or a public address"
        ))
    }
}

/// The data folder's name under `%LOCALAPPDATA%` on Windows (ADR-0044);
/// the tray uses the same (`apps/bridge/src-tauri/src/data_folder.rs`).
pub const WINDOWS_DATA_FOLDER: &str = "Refab Data";

fn default_data_dir(lookup: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    windows_data_dir(cfg!(windows), lookup).unwrap_or_else(|| other_data_dir(lookup))
}

fn windows_data_dir(windows: bool, lookup: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if !windows {
        return None;
    }
    lookup("LOCALAPPDATA").map(|local| PathBuf::from(local).join(WINDOWS_DATA_FOLDER))
}

fn other_data_dir(lookup: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(xdg) = lookup("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("refab");
    }
    if let Some(home) = lookup("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("refab");
    }
    PathBuf::from("refab-data")
}

impl AppConfig {
    /// Read the configuration from the environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// Read the configuration through `lookup` (tests pass their own).
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |name: &str| lookup(name).filter(|v| !v.trim().is_empty());
        let data_dir = get("REFAB_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| default_data_dir(&get));
        let listen_addr = match get("REFAB_LISTEN_ADDR") {
            Some(v) => v
                .trim()
                .parse::<SocketAddr>()
                .map_err(|_| format!("REFAB_LISTEN_ADDR is not an address:port: {v}"))?,
            None => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DEFAULT_PORT),
        };
        Ok(AppConfig {
            data_dir,
            listen_addr: check_listen_addr(listen_addr)?,
        })
    }

    /// The database file.
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("refab.db")
    }

    /// The files folder.
    pub fn files_dir(&self) -> PathBuf {
        self.data_dir.join("files")
    }

    /// The secrets folder (DPAPI files).
    pub fn secrets_dir(&self) -> PathBuf {
        self.data_dir.join("secrets")
    }

    /// The server's base URL on loopback, which the bridge uses (signed file
    /// URLs start with it). When listening on a private-network address
    /// only, the loopback listener that M1-16 adds serves it.
    pub fn loopback_url(&self) -> String {
        let port = self.listen_addr.port();
        match self.listen_addr.ip() {
            IpAddr::V6(v6) if v6 == Ipv6Addr::LOCALHOST => format!("http://[::1]:{port}"),
            _ => format!("http://127.0.0.1:{port}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-0044: on Windows the data folder is beside the install folder
    /// (`%LOCALAPPDATA%\Refab`), never the same folder.
    #[test]
    fn windows_data_folder_is_beside_the_install_folder() {
        let local =
            |name: &str| (name == "LOCALAPPDATA").then(|| "C:/Users/a/AppData/Local".to_string());
        let dir = windows_data_dir(true, &local).unwrap();
        assert_eq!(
            dir,
            PathBuf::from("C:/Users/a/AppData/Local").join("Refab Data")
        );
        assert_ne!(dir, PathBuf::from("C:/Users/a/AppData/Local").join("Refab"));
        assert_eq!(windows_data_dir(false, &local), None);
        assert_eq!(windows_data_dir(true, &|_| None), None);
        // REFAB_DATA_DIR still wins.
        let cfg = AppConfig::from_lookup(&|name| match name {
            "REFAB_DATA_DIR" => Some("/tmp/refab-dev".into()),
            "LOCALAPPDATA" => Some("C:/Users/a/AppData/Local".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(cfg.data_dir, PathBuf::from("/tmp/refab-dev"));
    }

    #[test]
    fn private_and_loopback_only() {
        for ok in [
            "127.0.0.1",
            "127.0.0.2",
            "::1",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.20",
            "fd12:3456::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(bind_allowed(ok.parse().unwrap()), "{ok}");
        }
        for bad in [
            "0.0.0.0",
            "::",
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "fe80::1",
            "2001:db8::1",
            "255.255.255.255",
            "::ffff:8.8.8.8",
        ] {
            assert!(!bind_allowed(bad.parse().unwrap()), "{bad}");
        }
    }
}
