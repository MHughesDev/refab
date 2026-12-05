//! The Refab tray app (ADR-0019, ADR-0028): the one app the user installs.
//!
//! It hosts the bridge core in-process, supervises the `refab-api` server as
//! its child process, pairs the bridge with that server over 127.0.0.1
//! without typing, and holds the human-only controls of a person at the PC:
//! phone pairing, agent grants, printer access codes, the "Allow
//! auto-approve" tick, Stop Printer, the kill switch and the model API key.
//!
//! Everything but the window is in this library and is tested on every
//! platform:
//! - [`channel`]: the supervision channel (`supervision-channel.md`);
//! - [`supervisor`]: start, health check, restart with backoff, shutdown;
//!   planned restarts (updates, phone access) never mid-print;
//! - [`pairing`]: bridge pairing with the key set the tray read;
//! - [`http`]: the tray's client for the server, with its credential;
//! - [`stop`]: Stop Printer through the core's gate, server or not;
//! - [`lan`]: the phones' listener address;
//! - [`host`]: all of it wired together; [`commands`]: what the UI calls;
//! - [`logging`]: the redacted log file; [`data_folder`]: where the data
//!   lives, beside the install folder, and the one-time move (ADR-0044);
//! - [`updater`]: signed updates, never mid-print;
//! - [`engine_pack`]: the scan engine, added from this version's release,
//!   checked against the values built into the app (P1-26);
//! - [`firewall`]: Refab's Windows Firewall rules as Home › This PC shows
//!   them, and `Fix` (ADR-0048);
//! - [`diagnostics`]: Settings › About's `Save diagnostics…` (M4-01);
//! - [`claude`], [`claude_config`]: Claude on this PC (W-08): the
//!   installer's choice, the switch, and Refab's entry in Claude Code's and
//!   Claude Desktop's settings files;
//! - [`remote_link`]: Phones & agents' **Reach from anywhere** switch
//!   and its firewall rule (ADR-0055);
//! - [`window`]: the window's commands, the press behind the ones that
//!   act, its one way to the server, and closing and quitting.
//!
//! The Tauri shell (`shell`) is Windows only.

pub mod channel;
pub mod claude;
pub mod claude_config;
pub mod clipboard;
pub mod commands;
pub mod data;
pub mod data_folder;
pub mod diagnostics;
pub mod engine_pack;
pub mod firewall;
pub mod host;
pub mod http;
pub mod ids;
pub mod lan;
pub mod logging;
pub mod pairing;
pub mod qr;
pub mod remote_link;
pub mod settings;
pub mod stop;
pub mod supervisor;
pub mod updater;
pub mod window;

#[cfg(windows)]
pub mod shell;

pub use host::{Host, HostConfig, Notifier};
