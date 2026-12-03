# Printer driver interface (draft v0)

Every printer brand is one crate in `apps/bridge/crates/drivers/<name>` (`refab-driver-<name>`) implementing this interface (ADR-0011, ADR-0018). The interface itself lives in `refab-driver` (`apps/bridge/crates/driver`), which depends on no other Refab crate. Nothing outside a driver crate knows brand specifics.

```rust
#[async_trait]
pub trait PrinterDriver: Send + Sync {
    /// Static info + what this printer can do. Re-detected on connect.
    async fn connect(&mut self) -> Result<Capabilities>;
    async fn disconnect(&mut self) -> Result<()>;
    /// Reads everything the printer reports about itself, through
    /// read-only queries only, each one passed to `allow` (the bridge's
    /// gate) before it is sent. Default: `Unsupported`.
    async fn detect(&mut self, allow: &(dyn Fn(&str) -> bool + Send + Sync)) -> Result<Capabilities>;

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
All of these are in `refab_driver` and are plain data (`Clone + Debug + PartialEq`). `Result<T>` is `Result<T, DriverError>`; `BoxStream` is `futures::stream::BoxStream`.

- `Capabilities`: firmware name/version, build volume, nozzle count, heaters (+ max temps), sd_upload, auto_temp_report, filament_sensor, auto_bed_leveling, camera kind, multi-material slots, supports_raw_gcode.
  - Fields: `firmware_name: String`, `firmware_version: String`, `build_volume: BuildVolume { x_mm, y_mm, z_mm }`, `nozzle_count: u8`, `heaters: Vec<HeaterInfo { heater, max_temp_c }>`, `sd_upload`, `auto_temp_report`, `filament_sensor`, `auto_bed_leveling: bool`, `camera: CameraKind (None | Snapshot | Stream)`, `material_slots: u8` (0 = no multi-material unit), `supports_raw_gcode: bool`, `detected: DetectedProfile` (see "Detection").
  - `max_temp_c` is the printer's own maximum for that heater. It is a hard ceiling the driver enforces; the user's lower caps are the safety gate's job.
- `PrinterState`: `Offline | Idle | Preparing | Printing | Paused | Finishing | Error{code,message} | Busy`.
  - `Error.code` is a short machine-readable string. Codes every driver uses where they apply: `disconnected` (the transport was lost, e.g. USB unplugged), `timeout` (the printer stopped answering), `emergency_stop` (after `emergency_stop`), `firmware` (the printer reported a fatal error). A driver may add its own codes.
- `PrinterEvent`: `State`, `Telemetry{temps, progress_pct, layer, eta_s}`, `JobFinished`, `JobFailed{reason}`, `FilamentRunout`, `Log`.
  - Shapes: `State(PrinterState)`; `Telemetry { temps: Vec<Temperature { heater, actual_c, target_c }>, progress_pct: Option<f32>, layer: Option<u32>, eta_s: Option<u64> }`; `JobFinished`; `JobFailed { reason: String }`; `Log { line: String }`.
  - **Fault events.** The bridge core pauses a print as a *fault pause* (safety policy, gate rule 8; job lifecycle `pause_reason: fault`) on these driver events, so they are explicit variants: `FilamentRunout`; `ThermalWarning { heater: Option<Heater>, message: String }` (the printer warns about a heater, e.g. heating failed or a temperature out of range, but has not halted); `PrinterError { code: String, message: String }` (a non-fatal printer error). A fatal printer error is a `State(Error{..})` instead. A driver emits the fault event *before* any state change it causes (e.g. `FilamentRunout` then `State(Paused)`), and never resumes a print on its own after one. Failed-print detection and "interrupted by a bridge restart or sleep" are decided by the bridge core, not by drivers.
  - `Log` carries printer output for diagnostics. It never contains a secret (access codes, API keys): drivers drop or redact any line that could.
- Other types used by the trait: `Heater (Nozzle(u8) | Bed | Chamber)`; `Axes { x, y, z: bool }` (`Axes::ALL`); `RelativeMove { x_mm, y_mm, z_mm: f32, feedrate_mm_min: f32 }`; `Jpeg(Vec<u8>)`; `LocalJob { job_id, name, path }` (the G-code file in the bridge's local cache, already hash-checked by the core); `PreparedJob { job_id, location: Local(PathBuf) | Remote(String), size_bytes }`.
- `DriverError`: `NotConnected`, `Unsupported`, `WrongState { action, state }`, `InvalidArgument`, `Timeout`, `Disconnected`, `Printer { code, message }`, `Protocol`, `Transport(TransportError)`, `Io`.

## Detection
`Capabilities` holds what the driver needs to drive the printer, filled with the driver's defaults where the printer is silent (Marlin's build volume and maximum temperatures). `Capabilities.detected` (`DetectedProfile`, all `Default`) holds only what the printer itself reported, which the bridge core reports to the server (`bridge-hub-protocol.md`, "Printer capabilities"; ADR-0033):
- `machine_type: Option<String>`; `build_volume: Option<BuildVolume>`; `max_nozzle_c`, `max_bed_c: Option<f32>`;
- `leveling: Option<Leveling (None | Abl | Mesh)>` (`Mesh` for bilinear, unified or manual mesh levelling; `Abl` for probe levelling without a mesh); `mesh_saved: Option<bool>`; `heated_bed: Option<bool>` (`Some(true)` only where the printer shows one; never `Some(false)` from silence);
- `probe_offset: Option<ProbeOffset { x_mm: Option<f32>, y_mm: Option<f32>, z_mm: f32 }>`;
- `max_feedrate_mm_s`, `max_accel_mm_s2: Option<AxisLimits { x, y, z: f32, e: Option<f32> }>`.

`connect` fills what its handshake learns. `detect` reads the rest, only while the printer is `Idle` with no job (otherwise `WrongState`), and only with queries that read: it never moves, heats, starts, levels or writes the printer's settings or EEPROM. Every query goes first to `allow`; a query `allow` refuses is not sent, and `detect` returns what it learned without it. A query that fails leaves its part unknown rather than failing the connection. The bridge core runs `detect` after each connect, through its gate, which lets through only these queries (exactly these bytes):

| Driver | Queries | Never |
|---|---|---|
| `marlin_usb` | `M115`, `M503`, `M420 V` | `M500`, `M501`, `M502` (EEPROM), `G29`, `M420 S…`, `M851 …` with values, `M503` with parameters, anything that moves or heats |
| `moonraker` | `GET /printer/objects/query?configfile=settings`, `GET /printer/objects/query?bed_mesh`, `GET /machine/system_info` | any `POST`, `/printer/gcode/script`, `/printer/restart`, `/printer/firmware_restart`, `/machine/reboot`, `/machine/shutdown`, `/machine/services/…`, file changes |

## Behaviour every driver guarantees
The conformance suite (see Testing) checks each of these against the driver's simulator.
- Before `connect`, `state()` is `Offline` and every command returns `NotConnected`. `connect` ends in `Idle` (or `Busy`/`Error` if the printer is so), and `disconnect` ends in `Offline`.
- `start_job` only from `Idle`; otherwise `WrongState`. Never two jobs at once.
- Progress: while printing, `Telemetry.progress_pct` goes from 0 to 100 and never goes down. A finished job emits `JobFinished` and the printer returns to `Idle` (through `Finishing` if the printer has one).
- `pause` stops the job making progress until `resume`; `cancel` stops it for good and the printer returns to `Idle`; neither emits `JobFinished`.
- `emergency_stop` works in every connected state and goes ahead of anything queued (Marlin: `M112` through the emergency parser). Afterwards the state is `Error{code:"emergency_stop"}` or `Offline`, the job makes no more progress, and the printer never returns to `Idle` on its own: the user has to reconnect it.
- Losing the transport (USB unplugged, host unreachable) ends in `Error{code:"disconnected"}` or `Offline`, emitted as a `State` event, with no `JobFinished`. Commands then fail. A later `connect` starts clean: the driver **never resumes or replays** a job or command from before the loss (CLAUDE.md rule 2); resuming after such a fault is the bridge core's decision and needs a person (gate rule 8).
- Manual control is checked by the driver as well as the gate: `set_temperature` refuses a heater the printer does not have, and a value that is not finite, below 0 or above that heater's `max_temp_c` (`InvalidArgument`); `move_axes` refuses non-finite distances or a feed rate that is not positive (`InvalidArgument`); `home` and `move_axes` are refused while `Printing` (`WrongState`); `send_gcode` returns `Unsupported` unless `supports_raw_gcode`, and refuses anything but a single line (`InvalidArgument`), so one allowed command cannot smuggle in another. Setting a heater to 0 (off) is always allowed when connected.
- `snapshot` returns `Ok(None)` when `camera` is `None`.
- Time (timeouts, keepalives, polling) comes from the injected `Clock`, never from `std::time` or `tokio::time` directly, so tests run with paused time.

## Transport
Drivers never own sockets or ports; they talk to a transport they are given (ADR-0020). A transport only one brand uses lives in that driver's crate (serialport in `marlin_usb`, later MQTT in `bambu`). The HTTP and WebSocket transports several drivers share (`moonraker`, `octoprint`, later `prusalink`) live in `refab_driver::transport::net`, compiled only with `refab-driver`'s `net` feature, which those driver crates turn on. Without the feature (`marlin_usb`, the simulators) `refab-driver` has no network code, and it never has serial code. The printer address check is always compiled (see "Printer addresses").

**Async traits.** Every async trait here (`PrinterDriver` and the transports) uses the `async-trait` crate, so `Box<dyn PrinterDriver>` (held by the printer manager) and `Box<dyn StreamTransport>` are dyn-compatible. Native `async fn` in traits is not. `Clock` returns boxed futures.

- **`StreamTransport`** (byte stream: USB serial). `open()` returns a `StreamConnection { stream, disconnected }`: `stream` is `AsyncRead + AsyncWrite + Send + Unpin`, and `disconnected` is a `DisconnectSignal` the transport fires when it knows the device is gone (a serial port can fail silently, so the driver also watches for read EOF, write errors and its own timeouts). `close()` releases the port. Used by `marlin_usb`.
- **`RequestTransport`** (request/response: HTTP). `send(Request) -> Response`, with `Request { method, path, headers, body }` and `Body (Empty | Bytes | FileUpload { file_name, path })`; `FileUpload` is sent as a multipart file upload. `Request`'s `Debug` output redacts header values, because API keys travel in headers. Used by `moonraker` (M2) and later `octoprint`, `prusalink`.
- **`MessageTransport`** (message socket: WebSocket JSON-RPC, later MQTT). `open()` returns a `MessageConnection { outgoing, incoming, disconnected }` of `Message (Text | Binary)` channels. Used by `moonraker` (M2).
- **Network transports** (`net` feature): `HttpTransport` (a `RequestTransport`) and `WsTransport` (a `MessageTransport`), each built for one `Endpoint { host, port }` (a printer's IP address or local name) with the injected `Clock`. Plain `http`/`ws` only: printers on the local network do not offer TLS. They:
  - check the printer's address before every connection: a name is resolved, every address it resolves to must pass `check_printer_ip`, and the transport connects to the address it checked (no second lookup). A refused address is `TransportError::Unavailable` and no connection is attempted;
  - never follow a redirect: an HTTP `3xx` is returned to the driver as it came (drivers treat it as a failure), and a WebSocket upgrade answered with anything but `101` fails;
  - time out on the `Clock`: connecting 5 s, a whole request and its response 30 s, an upload 30 s plus 1 s per 256 KiB of the file; a response body over 16 MiB is refused. The WebSocket sends a ping every 15 s and closes (firing its disconnect signal) when nothing has been heard for 45 s;
  - send secret headers (`with_secret_header`, e.g. an API key in `X-Api-Key`) on every request and on the WebSocket upgrade. Their values never appear in `Debug` output or logs; the crates that link `tungstenite` keep the `log` crate's `max_level_debug` (orchestrator's ruling, M1-04), and each driver using them keeps a test that captures TRACE output and searches it for the key;
  - send `Body::FileUpload` as `multipart/form-data` with one part, `file`, streamed from disk with its length known in advance.
- **Printer addresses.** `refab_driver::transport::address::check_printer_ip(ip)` is the one rule for where the bridge may connect to a network printer (CLAUDE.md rule 4); the bridge core calls it on an address a person typed, and the network transports call it again at every connection. Allowed: loopback (127/8, `::1`) and private-network addresses (IPv4 10/8, 172.16/12, 192.168/16; IPv6 unique-local fc00::/7), the same set as the Assistant's `http` rule (`safety-policy.md`). An IPv4-mapped IPv6 address is checked as its IPv4 address. Everything else is refused, with the reason: unspecified, broadcast, multicast, link-local (169.254/16, fe80::/10), shared (100.64/10), documentation and benchmarking ranges, and every public address.
- In-memory versions for simulators, in `refab_driver::transport::memory`: `stream_link()` (a transport, the device end and a `PlugHandle` that can `unplug()` and `replug()`), `MemoryRequestTransport` (requests answered by a handler, can be unplugged), and `message_link()`.
- A transport that has been unplugged refuses `open()` with `TransportError::Unavailable` until it is plugged back in.

**Clock.** `Clock` gives `now()` and `sleep_until()` in `tokio::time::Instant`; `TokioClock` is the production clock. Because it is built on tokio time, `#[tokio::test(start_paused = true)]` makes every driver timeout deterministic and instant. Drivers take an `Arc<dyn Clock>` at construction.

## Drivers (v1 order)
| Driver | Transport | Notes |
|---|---|---|
| `marlin_usb` | Serial (serialport-rs), 115200/250000 baud | Line numbers + XOR checksum, `Resend:` handling, `busy:` keepalive, `M155` auto temp reports, `M115` capability detection, host action commands, `M112` for emergency stop. Streams from the local cache. Optional SD upload via Marlin binary transfer when the firmware supports it. |
| `moonraker` | HTTP + WebSocket JSON-RPC, port 7125 (shared `net` transports) | Klipper through Moonraker: upload (`POST /server/files/upload`) + start (`POST /printer/print/start`), subscribe to printer objects over `/websocket`, optional API key in `X-Api-Key`, emergency stop with `POST /printer/emergency_stop`. See "`moonraker` specifics". |
| `octoprint` | REST + push socket, API key | Upload + select + print. |
| `prusalink` | REST, digest auth | v1.1 |
| `bambu` | MQTT over TLS 8883 + FTPS 990 | Requires LAN-only + Developer Mode. Beta, isolated. |
| later | `elegoo_sdcp`, `flashforge`, `anycubic_lan`, `creality_ws` | See research notes |

### `marlin_usb` specifics
What the bridge core can rely on beyond the shared behaviour above.
- **Flow.** One numbered, checksummed line is in flight at a time; the next is sent after the printer's `ok`. Order of what goes next: lines to resend, then manual commands and `M105` polls, then the job. A job starts with `M110 N0` and ends with `M400`: the printer is `Finishing` until that `M400` is answered, then `JobFinished` and `Idle`. Sent lines are kept for `Resend:`; a resend request for a line no longer kept (or never sent) stops the job: `JobFailed`, then `Error{code:"protocol"}`, and the driver resets the line number with `M110`. A reconnect clears it.
- **Timeouts.** A line not answered within the reply timeout (default 30 s) ends the connection with `Error{code:"timeout"}`. Each `busy:` keepalive restarts the wait, and so does each temperature report while a heat-and-wait command (`M109`, `M190`) runs.
- **Temperatures.** `M155` automatic reports when `M115` says `Cap:AUTOREPORT_TEMP:1`, otherwise `M105` polling, at the same interval (default 2 s). Each report is a `Telemetry` event (with the job's progress and layer while a job runs).
- **Emergency stop.** `M112` is written at once, unnumbered, ahead of the line in flight and anything queued; the driver sends nothing more until a reconnect (which resets the board). Firmware without the emergency parser (`Cap:EMERGENCY_PARSER:0`, as on stock Ender 3 Marlin 1.1.x) acts on `M112` only after the command it is running; the driver logs this at connect.
- **Faults from the printer.** A `//action:` runout (`out_of_filament`, or a pause naming filament or runout) is `FilamentRunout`, then `State(Paused)`. Any other pause the printer reports or asks for (its screen, `M600`, a prompt) is `PrinterError{code:"printer_paused"}`, then `State(Paused)`: the cause is unknown, so it counts as a fault. `//action:resume` from the printer is only logged: the driver never resumes on its own. `//action:cancel` is `JobFailed`, then `Idle`. An `Error:` naming a heater (thermal runaway, heating failed, MINTEMP/MAXTEMP) is `ThermalWarning`; other non-fatal `Error:` lines are `PrinterError{code:"firmware"}`. The printer halting (`kill()`) or restarting (`start`) mid-session is `Error{code:"firmware"}` (after `JobFailed` if a job ran); nothing more is sent until a reconnect.
- **Checks of its own.** `prepare_job` reads the file once and refuses (`InvalidArgument`) a file with no G-code, a line longer than 80 characters or containing `*` (it could not be framed), or a heater command above that heater's `max_temp_c`. `send_gcode` refuses `M110` (line numbers are the driver's) and `M112` (stopping is `emergency_stop`, a human-only control). `move_axes` sends `G91`, the move, then puts back the positioning modes the job (or the idle printer) had: `G90`/`G91`, and `M82`/`M83` once one was sent.
- **Detection.** `M115` gives the firmware, the machine type and, where the firmware reports it (`area:` in the extended capabilities report, Marlin 2), the build volume. `M503` gives the maximum feed rates (`M203`) and accelerations (`M201`), the probe offset (`M851`), the levelling system (its section heading: auto, unified or mesh bed levelling, with a grid where there is one), whether levelling is on and a mesh saved (`M420 S`, mesh lines), and a heated bed (`M304` bed PID values). `M420 V` is sent only when `M503` shows levelling, to confirm the mesh. Each runs as one numbered line with the driver's other traffic, only while idle; replies up to its `ok` belong to it. Stock Ender 3 firmware (Marlin 1.1.x) reports no build volume and no probe; those stay unknown.
- **Not yet.** Upload to the SD card (Marlin binary file transfer) is not implemented: `sd_upload` is `false` and every job streams.

### `moonraker` specifics
Klipper printers through Moonraker's API (crate `refab-driver-moonraker`). Moonraker is GPL-3.0: the driver only talks to its HTTP and WebSocket API, and its recorded responses are written by hand from Moonraker's public API documentation.
- **Transports.** Commands, uploads and detection go over HTTP (`RequestTransport`); state and telemetry come from one WebSocket JSON-RPC connection (`MessageTransport`, path `/websocket`) that subscribes with `printer.objects.subscribe` to `webhooks`, `print_stats`, `virtual_sdcard`, `idle_timeout`, `pause_resume`, `toolhead`, `extruder` (and `extruder1`…), `heater_bed`, a chamber heater (a `heater_generic` whose name contains `chamber`) and every `filament_switch_sensor`/`filament_motion_sensor`, as far as `printer/objects/list` has them. Status diffs (`notify_status_update`) are merged into the last full status; `notify_klippy_ready` subscribes again (a read, never a command). The optional API key goes in `X-Api-Key` on every request and on the WebSocket upgrade; `MoonrakerDriver::over_network(endpoint, api_key, clock, config)` builds both transports.
- **Connect.** `GET /server/info` (Moonraker's version, whether Klipper is connected), `GET /printer/info` (Klipper's version and state), `GET /printer/objects/list`, `GET /printer/objects/query?configfile=settings`, then the WebSocket and its subscription. Capabilities: `firmware_name` `Klipper`, `firmware_version` Klipper's `software_version`; nozzles and heaters from the `extruder…`, `heater_bed` and chamber sections, each with Klipper's `max_temp` as `max_temp_c` (Klipper shuts down above it, so the driver enforces it as the printer's own ceiling; the person's cap is the gate's); build volume from `stepper_x`/`stepper_y`/`stepper_z` `position_max` less `position_min` where that is above 0 (a negative `position_min` is travel past the bed for homing or probing, not printable; cartesian, corexy, corexz, hybrid kinematics), or for `delta` twice `print_radius` (else `delta_radius`) wide and `stepper_a` `position_endstop` high; `sd_upload` and `auto_temp_report` are `true`; `filament_sensor` when a filament sensor object exists; `auto_bed_leveling` when there is a `bed_mesh` or a probe (`probe`, `bltouch`); `camera` `None` (webcams are not read yet); `supports_raw_gcode` `true`. Where Klipper's configuration cannot be read (Klipper not ready), the defaults are 220 × 220 × 250 mm, one nozzle up to 250 °C and a bed up to 100 °C, and `detected` stays empty.
- **Detection.** `connect` fills `detected.build_volume`, `max_nozzle_c`, `max_bed_c` and `heated_bed` from the configuration, as facts the printer reported (never as caps). `detect`, only while `Idle`, sends the three queries in the table above through `allow`: the configuration again (levelling `Mesh` with a `bed_mesh` section, `Abl` with a probe and no mesh, else `None`; the probe's `x_offset`, `y_offset`, `z_offset`; `max_feedrate_mm_s` from `printer` `max_velocity` (x, y) and `max_z_velocity`, `e` from the extruder's `max_extrude_only_velocity`; `max_accel_mm_s2` likewise from `max_accel`, `max_z_accel` and `max_extrude_only_accel`), `bed_mesh` (`mesh_saved` when its `profiles` are not empty), and `machine.system_info` for a stable identity, `MoonrakerDriver::identity()`: `cpu:<serial>` from the CPU serial number where the board reports one (not empty, not all zeros), else `mac:<address>` from the MAC address of the first network interface by name (not loopback, not all zeros); `None` when neither is reported. `machine_type` stays unknown: Klipper does not report a model.
- **States.** `webhooks.state` `startup` is `Busy`; `shutdown` and `error` are `Error{code:"firmware"}` with Klipper's own message (`webhooks.state_message`); Moonraker up with Klipper not connected (`klippy_connected` false, `notify_klippy_disconnected`) is `Error{code:"klippy_disconnected"}`. While Klipper is `ready`, `print_stats.state`: `standby` is `Idle` (`Busy` while `idle_timeout.state` is `Printing`, i.e. Klipper is running commands outside a job); `printing` is `Printing`; `paused` is `Paused`; `complete`, `cancelled` and `error` end the job and are `Idle`. After `start_job` the state is `Preparing` until `print_stats` shows the job running: a `complete`, `cancelled` or `error` left over from the last job does not end the new one, and a job that has not started within 30 s is `JobFailed`, then `Idle`. A job Refab started that completes emits `Telemetry` at 100 %, `JobFinished`, then `Idle`; one cancelled on the printer (not by `cancel`) or ended by a print error is `JobFailed` with the reason, then `Idle`; one cut off by Klipper shutting down or restarting is `JobFailed`, then the error. Progress is `virtual_sdcard.progress` (never going down within a job), the layer `print_stats.info.current_layer`, the time left estimated from `print_duration` and progress.
- **Faults.** A pause Refab did not command (`print_stats` turning `paused` with no `pause` from the driver: a `PAUSE` macro, the printer's screen, another client) is a fault: `FilamentRunout` when an enabled filament sensor reports no filament, else `PrinterError{code:"printer_paused"}` with `print_stats.message`, then `State(Paused)`. The driver never resumes on its own.
- **Emergency stop.** `POST /printer/emergency_stop` (Klipper shuts down at once, ahead of anything queued), and `printer.emergency_stop` over the WebSocket if HTTP fails. The state is `Error{code:"emergency_stop"}` from then on, whatever Klipper reports, until a reconnect; if neither reaches the printer, `emergency_stop` fails and the state is `Error{code:"disconnected"}`. Klipper stays shut down until a `FIRMWARE_RESTART`, which the driver never sends on its own.
- **Commands.** `start_job` only from `Idle`, with a `PreparedJob` whose location is `Remote` (the path Moonraker gave on upload). `pause` only while `Printing`, `resume` only while `Paused`, `cancel` while a job is on the printer. Manual control goes through `POST /printer/gcode/script`, built by the driver: `SET_HEATER_TEMPERATURE HEATER=<name> TARGET=<°C>`; `G28` with the axes; a move as `SAVE_GCODE_STATE`, `G91`, `G1`, `RESTORE_GCODE_STATE` (the job's or idle printer's modes come back). `home` and `move_axes` are refused while a job is on the printer. `send_gcode` takes one line with no control characters, and never `M112` (stopping is `emergency_stop`). `prepare_job` refuses a file with no G-code or with a heater command (`M104`, `M109`, `M140`, `M190`, `M141`, `M191`, `SET_HEATER_TEMPERATURE`) above that heater's `max_temp_c`, then uploads it as `refab-<job_id>.gcode` (characters other than letters, digits, `-` and `_` replaced by `_`) to the `gcodes` root.
- **Losing the printer.** The WebSocket closing (or the transport's keepalive giving up) is `Error{code:"disconnected"}`, with no `JobFinished` and no `JobFailed` (Klipper may still be printing); commands then return `NotConnected`. The driver keeps no queue: nothing is retried or replayed after a reconnect, which reads the state fresh and reports a job the printer is still running as `Printing`; the bridge core decides what that means for its own job.

## Testing
Each driver ships with a simulator: a fake Marlin serial device (configurable errors, resends, busy states), recorded Moonraker/OctoPrint HTTP fixtures, and an MQTT broker fixture for Bambu. The fake Moonraker (`refab_driver_moonraker::sim`) answers HTTP from hand-written JSON responses and runs a simulated Klipper behind the WebSocket; its tests run it over the in-memory transports and, for the network rules, behind a real HTTP and WebSocket server on 127.0.0.1 with the `net` transports.

### Conformance suite
`refab_driver::conformance::run(sim).await` is a public function every driver crate calls from its own tests, against its simulator, normally under `#[tokio::test(start_paused = true)]`. `sim` implements `conformance::Simulator`, whose `create()` returns a fresh `SimPrinter { driver: Box<dyn PrinterDriver>, control: Box<dyn SimControl> }`: a driver wired to a new simulated printer that is powered on and idle. `SimControl` has `unplug()` (the cable is pulled or the host disappears) and `replug()`.

A simulator must make printing take simulated time (for example a few milliseconds of tokio time per line), so control commands can land mid-job; with paused time this costs no wall-clock time. It accepts any plain G-code (`G0`/`G1`/`G90`/`G92`/`M117` lines and `;` comments).

Scenarios, each on a fresh simulated printer:
1. `before_connect`: `state()` is `Offline`; commands return `NotConnected`.
2. `connect_capabilities`: `connect` returns sane capabilities (firmware name, build volume, at least one nozzle and its heater, finite positive max temps); the state reaches `Idle`; `snapshot` matches the camera kind; `disconnect` ends in `Offline`.
3. `short_file_to_completion`: a short file prints to `JobFinished` with progress events going 0 → 100 without going down, a second `start_job` while printing is refused, and the printer returns to `Idle`.
4. `pause_resume`: pause mid-job reaches `Paused` and progress stops; resume reaches `Printing` and the job finishes.
5. `cancel`: cancel mid-job reaches `Idle`, no `JobFinished`, no more progress, and a new job can then run.
6. `emergency_stop`: during a print it returns promptly, the state becomes `Error{code:"emergency_stop"}` or `Offline`, no more progress, no `JobFinished`, and `start_job` is refused.
7. `disconnect_mid_job`: after `unplug()` mid-job the state becomes `Error` or `Offline` (as an event and from `state()`), no `JobFinished`, commands fail; after `replug()` and `connect`, the old job is not resumed or replayed.
8. `manual_control_guards`: the `set_temperature`, `home`, `move_axes` and `send_gcode` refusals listed under "Behaviour every driver guarantees".

On failure `run` returns a `ConformanceFailure { scenario, step, detail }` naming the scenario and the step that failed; on success a `ConformanceReport` listing the scenarios passed. `refab-driver` ships a trivial `NullPrinter` simulator (a tiny line protocol over the in-memory stream transport) that passes the suite and shows how to wire one.
