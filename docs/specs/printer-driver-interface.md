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
Drivers never own sockets or ports; they talk to a transport they are given (ADR-0020). Production transports (serialport, HTTP, WebSocket, MQTT) live in the driver crate that needs them; `refab-driver` holds only the traits and in-memory versions for simulators. There is no real serial or network code in `refab-driver`.

**Async traits.** Every async trait here (`PrinterDriver` and the transports) uses the `async-trait` crate, so `Box<dyn PrinterDriver>` (held by the printer manager) and `Box<dyn StreamTransport>` are dyn-compatible. Native `async fn` in traits is not. `Clock` returns boxed futures.

- **`StreamTransport`** (byte stream: USB serial). `open()` returns a `StreamConnection { stream, disconnected }`: `stream` is `AsyncRead + AsyncWrite + Send + Unpin`, and `disconnected` is a `DisconnectSignal` the transport fires when it knows the device is gone (a serial port can fail silently, so the driver also watches for read EOF, write errors and its own timeouts). `close()` releases the port. Used by `marlin_usb`.
- **`RequestTransport`** (request/response: HTTP). `send(Request) -> Response`, with `Request { method, path, headers, body }` and `Body (Empty | Bytes | FileUpload { file_name, path })`; `FileUpload` is sent as a multipart file upload. `Request`'s `Debug` output redacts header values, because API keys travel in headers. Used by `moonraker` (M2) and later `octoprint`, `prusalink`.
- **`MessageTransport`** (message socket: WebSocket JSON-RPC, later MQTT). `open()` returns a `MessageConnection { outgoing, incoming, disconnected }` of `Message (Text | Binary)` channels. Used by `moonraker` (M2).
- In-memory versions for simulators, in `refab_driver::transport::memory`: `stream_link()` (a transport, the device end and a `PlugHandle` that can `unplug()` and `replug()`), `MemoryRequestTransport` (requests answered by a handler, can be unplugged), and `message_link()`.
- A transport that has been unplugged refuses `open()` with `TransportError::Unavailable` until it is plugged back in.

**Clock.** `Clock` gives `now()` and `sleep_until()` in `tokio::time::Instant`; `TokioClock` is the production clock. Because it is built on tokio time, `#[tokio::test(start_paused = true)]` makes every driver timeout deterministic and instant. Drivers take an `Arc<dyn Clock>` at construction.

## Drivers (v1 order)
| Driver | Transport | Notes |
|---|---|---|
| `marlin_usb` | Serial (serialport-rs), 115200/250000 baud | Line numbers + XOR checksum, `Resend:` handling, `busy:` keepalive, `M155` auto temp reports, `M115` capability detection, host action commands, `M112` for emergency stop. Streams from the local cache. Optional SD upload via Marlin binary transfer when the firmware supports it. |
| `moonraker` | HTTP + WebSocket JSON-RPC, port 7125 | Upload + start, subscribe to printer objects, optional API key. |
| `octoprint` | REST + push socket (plain WebSocket at `/sockjs/websocket`), API key in `X-Api-Key`, `http` on a loopback or private address only | Upload, then select + print. Push socket for state and temperatures, polling as the fallback. See "`octoprint` specifics". |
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

### `octoprint` specifics
OctoPrint (AGPL-3.0) is only ever talked to through its HTTP API and push socket; no code, plugin or test fixture of OctoPrint, Obico or Kiln is copied (`docs/licensing.md`). The simulator's recorded responses are written by hand from OctoPrint's public REST API documentation.
- **Address (ADR-0045).** The base URL is `http://host[:port][/prefix]` (default port 80): no `https` (yet), no user name or password, query or fragment. The host must be private-network: IPv4 10/8, 172.16/12, 192.168/16 or IPv6 fc00::/7; an IPv4-mapped IPv6 address is checked as its IPv4 address. Loopback, link-local (169.254/16, fe80::/10), shared (100.64/10), multicast, broadcast, unspecified and public addresses are refused. An IP address is checked when the driver is built; a name is resolved by the driver itself at each connection, refused whole if any of its addresses is outside the ranges, and the connection goes only to an address that was checked, with no second lookup. No proxy (system or environment), no cookies, no retries: a request that failed is never sent again. A refused address is `Printer{code:"address_not_allowed"}` and nothing is sent. The server's own listeners are refused by the bridge core before it hands an address to the driver (the driver does not know them). Until M2-02's shared address check lands in `refab-driver`, the rule lives in this crate's `address` module; in this crate's own unit tests only, loopback is also accepted so the transports can be tested on real sockets.
- **No redirects.** A `3xx` answer is never followed; it is `Printer{code:"redirect"}`, so the API key never goes anywhere but the checked address. The push socket's upgrade is not followed either.
- **The API key** travels only in `X-Api-Key` on REST requests. It is held in a type whose `Debug` shows `<redacted>`, cleared from memory on drop, and never logged; error messages never carry a response body (the login answer can contain keys). The push socket is authenticated with the session from a passive login (`POST /api/login` `{"passive":true}`, then `{"auth":"<name>:<session>"}` on the socket); the session is a secret too.
- **Connect.** With no key stored, `connect` fails with `Printer{code:"key_required"}` and sends nothing. Otherwise `GET /api/version` (a `401` or `403` to any request with the key is `Printer{code:"key_refused"}`), `GET /api/connection` (the current printer profile), `GET /api/printerprofiles`, a first poll, then the push socket. If the login or the socket fails, the driver polls instead. Capabilities: before the printer's firmware is known, `firmware_name` is `OctoPrint` and `firmware_version` OctoPrint's version; once `detect` has read it, `firmware_name` is the printer firmware's name without its version (the first word of `FIRMWARE_NAME` and the words after it up to the first holding a digit: `Marlin`, `Prusa-Firmware`) and `firmware_version` the rest followed by ` (OctoPrint <version>)`. Build volume, nozzle count, heated bed and chamber come from the current printer profile (a circular bed's diameter is its width and depth; a shared nozzle is one nozzle with `material_slots` = the extruder count); maximum temperatures are the driver's defaults (nozzle 260 °C, bed 110 °C, chamber 60 °C), since OctoPrint reports none. `sd_upload`, `auto_temp_report`, `filament_sensor`, `auto_bed_leveling` and `supports_raw_gcode` are `false`; `camera` is `None`.
- **State.** From the push socket's `current` messages (state text and flags, temperatures, progress), or, as the fallback and whenever the socket has been silent for 15 s, from polling `GET /api/printer` and `GET /api/job` every 2 s (a `409` from `/api/printer` means no operational printer, and `GET /api/connection` then gives the state). OctoPrint's states map as: `Operational` → `Idle`; `Starting`, `Starting print from SD`, `Starting to send file to SD` → `Preparing`; `Printing`, `Printing from SD`, `Sending file to SD`, `Resuming` → `Printing`; `Pausing`, `Paused` → `Paused`; `Finishing` → `Finishing`; `Cancelling`, `Transferring file to SD`, `Opening serial connection`, `Detecting serial connection`, `Detecting baudrate`, `Connecting` → `Busy`; `Offline`, `Closed` (OctoPrint connected to no printer) → `Error{code:"disconnected"}`; `Error`, `Offline after error`, `Closed with error` and any state flagged `error` → `Error{code:"firmware"}` with OctoPrint's error text. An unknown text falls back to the flags (printing, paused, ready), else `Busy`. When OctoPrint connects to its printer again, the state follows; the driver never asks OctoPrint to connect or disconnect the printer.
- **Faults.** A pause the driver did not command (OctoPrint's screen or a plugin, `M600`, a filament sensor plugin) is `PrinterError{code:"printer_paused"}`, then `State(Paused)`. A job that ends without the driver cancelling it and without reaching 100 % (cancelled on OctoPrint, an error) is `JobFailed` with the reason; a job reaching `Error` is `JobFailed`, then `State(Error{code:"firmware"})`. A job that reached 100 %, or that OctoPrint reported done (`PrintDone` on the push socket), is `JobFinished`, then `Idle`.
- **Jobs.** `prepare_job` uploads the file with `POST /api/files/local` as a multipart file named `refab-<job_id>.gcode` (characters outside `A-Z a-z 0-9 . _ -` become `_`), without the `select` and `print` fields, which OctoPrint reads as false; an answer saying it selected or started the file is a protocol error. `start_job` (only from `Idle`) sends `POST /api/files/local/<path>` `{"command":"select","print":true}`. `pause`, `resume` and `cancel` are `POST /api/job` with `{"command":"pause","action":"pause"|"resume"}` and `{"command":"cancel"}`. Stop is `cancel`.
- **Emergency stop.** OctoPrint has no true emergency stop. The driver's `emergency_stop` (the human-only kill switch) sends `M112` with `POST /api/printer/command`, and is the only raw G-code the driver ever sends besides the detection query. Whether `M112` goes ahead of OctoPrint's own send queue depends on OctoPrint and the firmware's emergency parser; it is not guaranteed. Afterwards the state is `Error{code:"emergency_stop"}`, the driver stops watching the printer and refuses jobs until a reconnect. Stopping a print normally is `cancel`.
- **Manual control** uses OctoPrint's typed endpoints only: `POST /api/printer/tool` `{"command":"target","targets":{"toolN":c}}`, `/api/printer/bed` and `/api/printer/chamber` `{"command":"target","target":c}`, and `/api/printer/printhead` `{"command":"home","axes":[…]}` and `{"command":"jog","x","y","z","absolute":false,"speed":mm/min}`. `send_gcode` is `Unsupported`.
- **Detection.** `connect` reports the printer profile's build volume and a heated bed as `detected` facts. `detect` sends `M115` (after `allow`) with `POST /api/printer/command` and reads its reply (`FIRMWARE_NAME`, `MACHINE_TYPE`) from the push socket's terminal log within 5 s; a `FirmwareData` event on the socket gives the same. Without the push socket the firmware stays unknown. Gate queries: `M115` only.
- **Identity (what the bridge compares).** OctoPrint has no stable identity, so a printer behind it is known by its address (`net:octoprint:<host>:<port>`). What the driver reports that the server compares to spot a different device at the same address (`printers-api.md`, "Network printers (M2)", `identity_check`): after `detect`, `firmware_name` (the printer firmware's name, not its version), `detected.machine_type` (`MACHINE_TYPE` from `M115`) and `detected.build_volume` (the current printer profile's volume). A fact counts only when both reports have it: `firmware_name` `OctoPrint` means the firmware was not read (no push socket, or the gate refused `M115`), and an absent machine type or volume is unknown, not a change. Any change to a known fact holds the printer until a person confirms it.
- **Identification (read-only, no key).** What a scan or a probe sends before a printer is added (`bridge-hub-protocol.md`, `discovery.probe`; `OctoPrintDriver::identify`, `identify_address`): `GET /api/version` without a key; a `200` whose `text` starts with `OctoPrint` identifies it, with its version. A `401` or `403` (OctoPrint wants a key) is followed by `GET /login/`, also without a key; a `200` page that names `OctoPrint` identifies it, version unknown. Anything else is `Printer{code:"not_a_printer"}`; a `3xx` is `redirect`. At most these two `GET`s: nothing on OctoPrint or the printer changes. A found OctoPrint always has `needs_key: true`. The same address rules apply.
- **Key errors.** `key_required`: no key is stored for the printer (nothing is sent). `key_refused`: OctoPrint answered `401` or `403` to a request carrying the key (connect, or any later request, which then fails with that code). Neither message carries the key or a response body.
- **mDNS (not verified).** OctoPrint's bundled discovery plugin is understood to advertise `_octoprint._tcp` (and `_http._tcp`) with TXT keys such as `path`, `version`, `api`, `model` and `vendor`; this was not checked against a running OctoPrint. TXT records are hints only: the identification above decides, and the `path` key is the base URL's prefix.
- **Lost host.** The socket closing and a poll failing, or a poll failing in polling mode, is `State(Error{code:"disconnected"})` with no `JobFinished` or `JobFailed` (OctoPrint may still be printing). Commands then return `NotConnected`. Nothing is queued or retried: a later `connect` starts clean and reports whatever state OctoPrint reports then.
- **Not yet.** `https`, the webcam (`snapshot` is `Ok(None)`), deleting uploaded files, reopening the push socket within a session, and printing from OctoPrint's SD card.

## Testing
Each driver ships with a simulator: a fake Marlin serial device (configurable errors, resends, busy states), recorded Moonraker/OctoPrint HTTP fixtures, and an MQTT broker fixture for Bambu.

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
