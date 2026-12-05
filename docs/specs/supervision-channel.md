# Supervision channel (draft v0)

The tray app starts the server, `refab-api`, as its child process and supervises it (ADR-0028). They talk over the child's standard input and output: the **supervision channel**. Only the parent process holds these pipes, so the channel is how the tray gets what must never go on disk or over a network socket: the tray's own credential and the bridge's pairing codes (`safety-policy.md`, "Phone pairing and agent credentials"; `bridge-hub-protocol.md`, "Authentication and pairing", steps 1–2).

## Starting the server
The tray runs `refab-api serve --supervised`. Without `--supervised` the server opens no channel: it writes nothing to standard output, ignores standard input and issues no tray credential, so nothing can act as the tray (a development run).

The tray sets the environment:

| Variable | Meaning |
|---|---|
| `REFAB_DATA_DIR` | The data folder (default `%LOCALAPPDATA%\Refab Data`, ADR-0044). |
| `REFAB_LISTEN_ADDR` | The loopback listener, default `127.0.0.1:47100`. Its port is used on 127.0.0.1 (a loopback address in it is used as given); the local-network listener is set only by `REFAB_LAN_ADDR`. |
| `REFAB_LAN_ADDR` | Optional. The local-network listener for phones, `<private address>:<port>` (the tray uses port 47101). Unset: there is none, and phones cannot reach the server. The tray sets it from the first time a person asks to pair a phone, and at every start after that; turning it on restarts the server, which a running print survives (`safety-policy.md`, "Server disconnect"). It must be a private-network address (IPv4 10/8, 172.16/12, 192.168/16, IPv6 fc00::/7); anything else stops the server at start. |
| `RUST_LOG` | The log filter (`refab_bridge_core::logging::filter_directives`): the chosen level, the HTTP, TLS and WebSocket libraries capped at DEBUG, and `mainline::rpc::socket` (the remote link's DHT socket) at ERROR at every level. On Windows a quiet DHT read ends in a timeout (os error 10060) that `mainline` reports as an `IO error` warning about 15 times a second; uncapped, it filled the 5 MiB log in about 15 minutes, so the log held a quarter of an hour of history and `Save diagnostics` held nothing else. The server's own default, without the variable, is the same. Test `dht_socket_timeouts_never_flood_the_log`. |

## Framing
- One JSON object per line, UTF-8, ending in `\n`, in both directions. A line is at most 64 KiB.
- Every object has a `type`. A request from the tray may carry an `id` (1–64 characters), which the answer repeats.
- The server writes **nothing else** to standard output. Its logs go to standard error (and the log file).
- Neither side logs a line of this channel: `ready` holds the tray credential and `bridge_pairing_code` holds a pairing code.
- When standard input closes (the tray exited or crashed), the server shuts down, so it never outlives the tray.

## Server → tray

**`ready`**: once, after both listeners are bound and before the server answers any request.

```json
{"type": "ready", "v": 1,
 "loopback": {"addr": "127.0.0.1:47100"},
 "lan": {"addr": "192.168.1.20:47101"},
 "cert_fingerprint": "<64 lower-case hex>",
 "tray_credential": "rft.<64 lower-case hex>",
 "token_keys": {"keys": [{"kid": "…", "alg": "Ed25519", "public_key": "…"}]}}
```

| Field | Meaning |
|---|---|
| `v` | The channel's version, `1`. The tray refuses a version it does not know and stops the server. |
| `loopback.addr` | Where the bridge, the tray and agents reach the server (`http://`). |
| `lan` | The local-network listener (`https://`), or `null` when `REFAB_LAN_ADDR` is unset. |
| `cert_fingerprint` | SHA-256 of the server's DER certificate, the `f` of the pairing QR code. Present even without a local-network listener: the certificate is made at first start and kept. |
| `tray_credential` | A secret: the tray's credential for this run of the server, sent as `Authorization: Bearer` on every request the tray makes over loopback. Made fresh at each start, never stored. |
| `token_keys` | The approval-token public key set (`bridge-hub-protocol.md`, "Approval token"). The tray hands the bridge core this set; the bridge pins the set from `/devices/pair` only if it equals this one. |

**`bridge_pairing_code`**: the answer to the request of the same name.

```json
{"type": "bridge_pairing_code", "id": "7", "code": "K7QX2M9P", "expires_at": "2026-12-02T10:10:00Z"}
```

`code` is a bridge pairing code (`bridge-hub-protocol.md`, step 1: 8 Crockford base-32 characters, single use, valid 10 minutes), a secret. The tray hands it to the bridge core and nobody types it.

**`error`**: a request that could not be answered.

```json
{"type": "error", "id": "7", "error": "unavailable", "message": "…"}
```

`error` is `malformed` (the line is not a JSON object with a known shape, or is too long), `unknown_type`, or `unavailable` (the server could not do it now). A message never holds a secret.

**`notification`**: an event a person at the PC should see, for the tray to show as a Windows notification (ADR-0028: no push). Sent unasked, whenever it happens.

```json
{"type": "notification", "v": 1, "event_id": "evt_01J…", "title": "Bracket needs approval on Ender 3", "detail": "…", "kind": "approval"}
```

| Field | Meaning |
|---|---|
| `v` | The message's version, `1`. |
| `event_id` | The event (`jobs-api.md`, "Notifications"); the tray may open the app's view of it. |
| `title` | One line for people. |
| `detail` | Optional. More words for people. |
| `kind` | The `notifications.windows` event it belongs to: `approval` (an approval or a bed-clear confirmation is waiting), `done`, `failed` (failed or not delivered), or `needs_attention` (a fault pause, the kill switch); or `remote_connected` (below). |

**`remote_connected`**: a paired phone connected over the remote link for the first time, or from a network it had not used before (`remote-link.md`, "Security requirements"). It is a security notice, so it is always sent, whatever `notifications.windows` and quiet hours say:

```json
{"type": "notification", "v": 1, "event_id": "evt_9", "kind": "remote_connected", "title": "Pixel 8 connected from outside your network", "detail": "Turn its Remote access off in Refab if this was not you."}
```

Apart from `remote_connected`, the server sends only kinds listed in the install's `notifications.windows`, and none during the printer's quiet hours with `no_notifications` (when the install's time zone is not known, quiet hours cannot be checked and the notification is sent). It never holds a secret.

## Tray → server

| `type` | Fields | Answer |
|---|---|---|
| `bridge_pairing_code` | `id` | `bridge_pairing_code` with a new code, or `error` |
| `shutdown` | | None: the server stops accepting requests, finishes the ones in flight and exits |

## Versioning
`v` changes only for a change the other side cannot ignore. New optional fields and new message types are added without changing it; each side ignores fields it does not know.
