//! `Add to Claude Desktop` (W-07; ADR-0038; `desktop-app.md`, "Add to
//! Claude Desktop"): a new agent grant and a Claude Desktop extension
//! (`.mcpb`, MCPB manifest `0.3`) that starts Refab's stdio launcher.
//!
//! The file holds no secret. Its manifest asks Claude Desktop for the token
//! in a `sensitive`, `required` `user_config` field, and Claude Desktop puts
//! the value into the launcher's environment (`${user_config.agent_token}`)
//! when it starts the server. Nothing here takes a token as input: the file
//! is built from [`InstallInfo`] (the server's path, port and version) and
//! fixed text only.

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::desk::InstallInfo;
use super::projects::{refuse, server_down};
use crate::commands::UiError;
use crate::http::{Grant, TrayClient};

/// The file name the save dialog offers.
pub const FILE_NAME: &str = "Refab.mcpb";

/// The MCPB manifest version this file follows.
pub const MANIFEST_VERSION: &str = "0.3";

/// The `user_config` key Claude Desktop asks the token for.
pub const TOKEN_KEY: &str = "agent_token";

/// What the manifest puts in the launcher's environment in the token's
/// place: Claude Desktop's substitution, never a value.
pub const TOKEN_REFERENCE: &str = "${user_config.agent_token}";

/// The stdio launcher's default port (`mcp-tools.md`, "Transports").
pub const DEFAULT_PORT: u16 = 47100;

/// The app's icon, shown by Claude Desktop.
const ICON: &[u8] = include_bytes!("../../icons/128x128.png");

/// The extension's `manifest.json` (`desktop-app.md` gives it exactly).
pub fn manifest(info: &InstallInfo) -> Value {
    let mut env = Map::new();
    env.insert("REFAB_AGENT_TOKEN".into(), TOKEN_REFERENCE.into());
    if info.port != DEFAULT_PORT {
        env.insert(
            "REFAB_LISTEN_ADDR".into(),
            format!("127.0.0.1:{}", info.port).into(),
        );
    }
    json!({
        "manifest_version": MANIFEST_VERSION,
        "name": "refab",
        "display_name": "Refab",
        "version": info.version,
        "description": "Your 3D printers through Refab on this PC. Approvals, Stop and the kill switch stay with you in the Refab app.",
        "author": {"name": "Refab"},
        "license": "MIT",
        "icon": "icon.png",
        "server": {
            "type": "binary",
            "entry_point": info.exe,
            "mcp_config": {
                "command": info.exe,
                "args": ["mcp"],
                "env": env,
            },
        },
        "tools_generated": true,
        "compatibility": {"platforms": ["win32"]},
        "user_config": {
            TOKEN_KEY: {
                "type": "string",
                "title": "Refab agent token",
                "description": "The token Refab showed once on Phones & agents when it saved this extension. Make a new token there if you lost it.",
                "sensitive": true,
                "required": true,
            },
        },
    })
}

/// The `.mcpb` file's bytes: a zip with `manifest.json` and `icon.png`.
pub fn bundle(info: &InstallInfo) -> std::io::Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let manifest = serde_json::to_vec_pretty(&manifest(info))?;
    zip.start_file("manifest.json", options)
        .map_err(std::io::Error::other)?;
    zip.write_all(&manifest)?;
    zip.start_file("icon.png", options)
        .map_err(std::io::Error::other)?;
    zip.write_all(ICON)?;
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

/// What the window gets back: the new grant, its token (shown once, as
/// after `Create`) and the saved file's name.
#[derive(Debug, Serialize)]
pub struct AddedToClaudeDesktop {
    /// The grant made for Claude Desktop.
    pub grant: Grant,
    /// Its token: shown once, never again. Never in the file.
    pub token: String,
    /// The saved file's name (not its folder).
    pub file: String,
}

fn partial(dest: &Path) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".partial");
    dest.with_file_name(name)
}

/// Save the extension at `dest` (the place the person chose), then make
/// the grant as `create_grant` does. A refused grant deletes the file, so
/// neither is left without the other.
pub async fn add_to_claude_desktop(
    client: Option<&TrayClient>,
    info: &InstallInfo,
    dest: &Path,
    name: &str,
    scopes: &[String],
    printers: Option<&[String]>,
) -> Result<AddedToClaudeDesktop, UiError> {
    let client = client.ok_or_else(server_down)?;
    let file = dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| refuse("bad_request", "Refab cannot use that file's name."))?
        .to_owned();
    let bytes =
        bundle(info).map_err(|_| refuse("cannot_write", "Refab could not make the extension."))?;
    let cannot_write = |_| refuse("cannot_write", "Refab cannot save the extension there.");
    let tmp = partial(dest);
    if let Err(e) = tokio::fs::write(&tmp, &bytes).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(cannot_write(e));
    }
    if let Err(e) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(cannot_write(e));
    }
    match client.create_grant(name, scopes, printers).await {
        Ok((grant, token)) => {
            tracing::info!(agent_id = %grant.agent_id, "agent grant created in the tray for Claude Desktop; extension saved");
            Ok(AddedToClaudeDesktop {
                grant,
                token: token.expose().to_owned(),
                file,
            })
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(dest).await;
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(port: u16) -> InstallInfo {
        InstallInfo {
            exe: r"C:\Program Files\Refab\refab-api.exe".into(),
            port,
            data_dir: r"C:\ProgramData\Refab".into(),
            version: "0.1.0".into(),
        }
    }

    #[test]
    fn manifest_follows_the_spec() {
        let m = manifest(&info(DEFAULT_PORT));
        assert_eq!(m["manifest_version"], "0.3");
        assert_eq!(m["server"]["type"], "binary");
        assert_eq!(m["server"]["mcp_config"]["args"], json!(["mcp"]));
        assert_eq!(
            m["server"]["mcp_config"]["env"],
            json!({"REFAB_AGENT_TOKEN": TOKEN_REFERENCE})
        );
        let other = manifest(&info(47200));
        assert_eq!(
            other["server"]["mcp_config"]["env"]["REFAB_LISTEN_ADDR"],
            "127.0.0.1:47200"
        );
        let field = &m["user_config"][TOKEN_KEY];
        assert_eq!(field["sensitive"], true);
        assert_eq!(field["required"], true);
        assert_eq!(field["type"], "string");
    }

    #[test]
    fn bundle_holds_manifest_and_icon_only() {
        let bytes = bundle(&info(DEFAULT_PORT)).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut names: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["icon.png", "manifest.json"]);
        let m: Value = serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
        assert_eq!(m, manifest(&info(DEFAULT_PORT)));
    }
}
