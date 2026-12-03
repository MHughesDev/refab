# apps/bridge: the Refab tray app and the bridge

The one app the user installs on the control PC (ADR-0019, ADR-0028). It hosts
the bridge core in-process, supervises the `refab-api` server as a child
process, pairs the bridge with that server over 127.0.0.1, and holds the
controls only a person at the PC may use.

| Path | What |
|---|---|
| `crates/` | The bridge core and its parts: the local gate, the driver interface and drivers, the link to the server (ADR-0018). |
| `src-tauri/` | `refab-bridge`: the tray app. A library with everything that is not Tauri, and the Tauri shell (`src/shell`, Windows only). |
| `ui/` | `@refab/bridge-ui`: the tray window (React, Vite). It talks only to the tray's own commands. |

## Building

**Linux and every platform: the library and its tests.** Tauri and its plugins
are Windows-only target dependencies of `refab-bridge`, and `build.rs` runs
`tauri-build` only when the target is Windows. So `cargo build`, `cargo test`
and `just check` on Linux compile the supervisor, the supervision channel,
bridge pairing, the tray's HTTP client, Stop Printer, phone access and the
window's commands, and test them against `refab-fake-api` (a test-only stand-in
for the server), without webkit2gtk or any other WebView. On Linux the
`refab-bridge` binary only says it runs on Windows.

**Windows: the shell and the installer.** On Windows the crate also builds the
Tauri shell (WebView2). `tauri::generate_context!` embeds the window from
`ui/dist`, so build the window first:

```
pnpm install --frozen-lockfile
pnpm --filter @refab/bridge-ui build
cargo clippy -p refab-bridge --all-targets -- -D warnings
cargo test -p refab-bridge
just tray-installer
```

`just tray-installer` builds `refab-api` in release, copies it to
`src-tauri/binaries/refab-api-x86_64-pc-windows-msvc.exe` (git-ignored) and
runs `tauri build --bundles nsis --config tauri.installer.conf.json`. The
installer (NSIS, per-user, unsigned for now) is
`target/release/bundle/nsis/Refab_<version>_x64-setup.exe`; it installs
`refab-bridge.exe` and `refab-api.exe` side by side. The sidecar is declared
only in `tauri.installer.conf.json`, so a plain `cargo build` on Windows does
not need the server binary. CI (`bridge-windows`) runs the same steps,
checks the installer holds both executables and uploads it.

## The server as a sidecar

The tray starts `refab-api.exe serve --supervised` from its own folder with
`tokio::process`, not through `tauri-plugin-shell`: the window gets no shell
permission at all (its capability is `core:default` only), and the supervisor
is plain Rust that is tested on every platform. It reads `ready` (the tray
credential is kept in memory only), checks `/healthz` with that credential,
restarts the server with backoff when it crashes or stops answering (the
window shows "restarting" and why), and sends `shutdown` on quit. A planned
restart (an update, turning phone access on) waits while a printer is
printing; a crash restart keeps the running configuration, so no migration
runs mid-print.

## Data and logs

Everything is in `%LOCALAPPDATA%\Refab Data`, beside the install folder
`%LOCALAPPDATA%\Refab` and never in it (ADR-0044; an earlier install's data
moves there at the first start, `src/data_folder.rs`): the server's data, the
bridge's encrypted keys (`bridge\`, DPAPI), `bridge\tray.json` (the phone-access
address, the autostart flag) and `logs\tray.log` (rotated at 5 MB). Log lines pass through
a redactor that removes anything shaped like a token, credential, pairing
link or API key; printer access codes and the model API key are never logged.
