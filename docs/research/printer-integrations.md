# Printer integration notes (Dec 2026)

Findings from research; verify against current firmware before implementing each driver.

## USB (Marlin)
- Host protocol: `N<line> <gcode>*<checksum>`, checksum = XOR of all characters before `*`; line numbers must be sequential; on error Marlin replies `Resend: <n>` and the host resends that line. `busy: processing` keepalives during long operations (e.g. G29). Source: g2core Marlin compatibility notes; Prusa G-code docs.
- Marlin Binary File Transfer (Mark II) can upload G-code to the SD card over serial; a Rust host implementation exists (`marlin-binary-transfer` crate). Requires `BINARY_FILE_TRANSFER` in firmware — stock Ender 3 firmware likely lacks it, so streaming is the default.
- Original Ender 3 / Pro / V2 have no networking; Windows needs the CH340 driver.

## Klipper (Moonraker)
- HTTP + WebSocket JSON-RPC, default port 7125; optional API key. Widely used by third-party tools (Printago Fuse, SimplyPrint, Obico).

## Creality
- Ender-3 V3 KE / K1 series run Klipper-based Creality OS. Moonraker usually requires enabling root and installing it; some 2025 models (K1C/K1 Max revisions) do not support root but expose a Moonraker-compatible API on 7125. Creality's own status WebSocket is on port 9999. K2/Hi/Ender-3 V4 vary. Test per model.

## Prusa
- PrusaLink built into CORE One, XL, MK4/S, MK3.9/S, MK3.5/S (local REST, digest auth). MINI needs the Wi-Fi module. Prusa Connect is Prusa's cloud with a limited API.

## Bambu Lab
- Since 2025, third-party write access requires **LAN-only mode + Developer Mode** (MQTT over TLS 8883, FTPS 990). Developer Mode disconnects the printer from Bambu Cloud (no Bambu Handy). Bambu's official route for third parties is Bambu Connect. Policy risk: isolate the driver, label beta.

## Elegoo
- Centauri Carbon: SDCP v3 over WebSocket, `ws://<ip>:3030/websocket`. Centauri Carbon 2: MQTT, requires LAN Only mode.

## Flashforge
- AD5X, Adventurer 5M/Pro, Creator 5/Pro: enable LAN-only mode, use IP + LAN access code.

## Anycubic
- Kobra 3 / S1 series: stock LAN mode with a local MQTT broker, no cloud account or root.

## Phone ↔ printer directly
- Android can drive USB printers via OTG (Octo4a proves it); iOS cannot use generic USB-serial devices. Out of scope for v1 (bridge is Windows-only).
- ESP32 + ESP3D can add Wi-Fi to UART-accessible printers; possible future accessory.
