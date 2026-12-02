# Printer driver interface (draft v0)

Every printer brand is one module in `apps/bridge/drivers/` implementing this interface (ADR-0011). Nothing outside a driver module knows brand specifics.

```rust
#[async_trait]
pub trait PrinterDriver: Send + Sync {
    /// Static info + what this printer can do. Re-detected on connect.
    async fn connect(&mut self) -> Result<Capabilities>;
    async fn disconnect(&mut self) -> Result<()>;

    /// Stream of normalized state/telemetry updates.
    fn events(&self) -> BoxStream<'static, PrinterEvent>;
    async fn state(&self) -> Result<PrinterState>;

    /// Jobs. `prepare` makes the file available to the printer
    /// (upload for Wi-Fi printers, local cache for USB streaming).
    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob>;
    async fn start_job(&mut self, job: &PreparedJob) -> Result<()>;
    async fn pause(&mut self) -> Result<()>;
    async fn resume(&mut self) -> Result<()>;
    async fn cancel(&mut self) -> Result<()>;
    async fn emergency_stop(&mut self) -> Result<()>;

    /// Manual control (each gated by capabilities and the safety gate).
    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()>;
    async fn home(&mut self, axes: Axes) -> Result<()>;
    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()>;
    async fn send_gcode(&mut self, line: &str) -> Result<()>;   // only if allowed

    /// Camera, if any.
    async fn snapshot(&self) -> Result<Option<Jpeg>>;
}
```

## Normalized types
- `Capabilities`: firmware name/version, build volume, nozzle count, heaters (+ max temps), sd_upload, auto_temp_report, filament_sensor, auto_bed_leveling, camera kind, multi-material slots, supports_raw_gcode.
- `PrinterState`: `Offline | Idle | Preparing | Printing | Paused | Finishing | Error{code,message} | Busy`.
- `PrinterEvent`: `State`, `Telemetry{temps, progress_pct, layer, eta_s}`, `JobFinished`, `JobFailed{reason}`, `FilamentRunout`, `Log`.

## Drivers (v1 order)
| Driver | Transport | Notes |
|---|---|---|
| `marlin_usb` | Serial (serialport-rs), 115200/250000 baud | Line numbers + XOR checksum, `Resend:` handling, `busy:` keepalive, `M155` auto temp reports, `M115` capability detection, host action commands, `M112` for emergency stop. Streams from the local cache. Optional SD upload via Marlin binary transfer when the firmware supports it. |
| `moonraker` | HTTP + WebSocket JSON-RPC, port 7125 | Upload + start, subscribe to printer objects, optional API key. |
| `octoprint` | REST + push socket, API key | Upload + select + print. |
| `prusalink` | REST, digest auth | v1.1 |
| `bambu` | MQTT over TLS 8883 + FTPS 990 | Requires LAN-only + Developer Mode. Beta, isolated. |
| later | `elegoo_sdcp`, `flashforge`, `anycubic_lan`, `creality_ws` | See research notes |

## Testing
Each driver ships with a simulator: a fake Marlin serial device (configurable errors, resends, busy states), recorded Moonraker/OctoPrint HTTP fixtures, and an MQTT broker fixture for Bambu.
