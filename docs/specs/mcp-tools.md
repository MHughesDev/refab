# MCP tools (draft v0)

This is the **one tool layer** (ADR-0021). Each tool is defined once in the application services (`services/api › tools`) and exposed through two thin adapters with identical powers:
- the **local MCP server** in the server on the PC (rmcp; ADR-0024, ADR-0028), for agents on the same PC such as Claude Desktop, Claude Code or any MCP client. It is reached over stdio (the agent starts it with its grant token) or over Streamable HTTP on 127.0.0.1 with the grant token as a bearer token. It is never served on the local-network listener, and remote connectors (claude.ai, ChatGPT) are out of scope;
- the **Refab Assistant**, which runs in the server, gives the same definitions to the model through the model API with the user's own API key, and runs them in-process under the install's Assistant grant. The user talks to it in the app.

Every tool calls the same application services as the app's human actions (ADR-0012) and goes through the safety policy. No tool can approve, confirm a bed is clear, read or write a secret, or change a safety or permission setting (safety policy, "Human-only actions").

## Scopes (granted per agent connection by the user)
`view` · `design` · `prepare` · `print` · `control` · `raw_gcode` (off by default) — plus a printer allow-list. Each agent connection is an agent grant a person creates in the tray on the PC, with its token shown once (safety policy, "Phone pairing and agent credentials"). The Assistant's grant defaults to `view, design, prepare, print, control`. The kill switch suspends every scope except `view` on every grant.

## Tools
| Tool | Scope | Purpose |
|---|---|---|
| `list_printers` | view | Printers with status, capabilities, loaded material, location |
| `get_printer_status` | view | Detailed state, temperatures, current job, camera snapshot URL |
| `get_printer_profile` | view | The printer's effective profile (build volume, nozzle, levelling, limits, firmware), each value with its source: the person, the printer, or the catalog (`printers-api.md`, "Printer profile"). Read-only: no tool writes it |
| `get_fleet_status` | view | Summary across all printers |
| `list_jobs` / `get_job` | view | Print jobs and their states |
| `upload_file` | design | Get a one-time upload URL on the server (on 127.0.0.1 for an agent on the PC) for an STL/3MF or a G-code file; returns a file ID. The server never reads a file path an agent names |
| `upload_model` | design | Add an uploaded STL or 3MF as a model to print |
| `slice` | prepare | Slice a model for a printer profile with the slicer the user installed; returns time, filament, cost. If no slicer is installed, says so |
| `pick_best_printer` | prepare | Routing suggestion for a model (fits, material, availability); can split a batch across printers |
| `queue_job` | prepare | Create a print job; returns its queue position and the approval it will need on that printer |
| `request_print` | print | Ask to start a job; returns `awaiting_approval` (with the reason, e.g. which auto-approve limit failed), `queued` or `started`, per policy |
| `save_calibration` | prepare | Save a printer-specific fit value (e.g. a 0.2 mm hole clearance for PLA) learned from a test print; `agent_bounded`, within the user's range |
| `scan_for_printers` | prepare | Ask every connected bridge to list the printers it sees now (the same service as `POST /v1/printers/scan`); returns `{found, note?}` as that route does. Opens no port; nothing moves or heats |
| `add_printer` | prepare | Add a printer `scan_for_printers` found, by its `device_id` and `discovery_key`, with a `name`. v1: USB only (`transport: usb` with a `driver`), never an access code. The printer starts in `always_ask` with no machine profile, so its caps are unknown and nothing can heat it or start a print until the person picks a profile or sets the limits in the settings card the Assistant places (`app-socket.md`, "Cards"). The agent never sets a cap, a limit or the approval mode (ADR-0029) |
| `pause_job` / `resume_job` / `cancel_job` | control | Job control |
| `set_temperature` / `home` | control | Within caps; printer idle/paused |
| `send_gcode` | raw_gcode | Only if the user enabled it for that printer |
| `get_activity_log` | view | Recent actions on this install |
| `get_settings` | view | Read a printer's settings, including its approval mode, limits and both auto-approve switches |
| `request_settings_change` | view | Always answers `settings_change_refused` for user-owned fields (safety, approval mode and limits, grants, scopes), with a pointer to the setting in the app or the tray; nothing changes |

### Design tools (P1, ADR-0031)
Photos → CAD is in v1, milestone P1. These tools are not served until P1 builds them; P1's specs package defines their inputs over the design document (ADR-0031).

| Tool | Scope | Purpose |
|---|---|---|
| `create_design` | design | Start a design from a description, photos (a scan job) or an uploaded model |
| `get_design` | design | Status, intake questions, renders, dimensions |
| `answer_intake` | design | Submit the user's answers to intake questions |
| `update_design` | design | Change parameters or request a revision |
| `measure_model` | design | Dimensions, distances, wall thickness on a mesh or CAD |
| `render_preview` | design | Preview images and a 3D preview card for a design version |

## Behavior
- Tools return structured results plus a short human-readable summary.
- Long operations return immediately with an ID and status; the agent polls `get_job`.
- When approval is needed, the tool says so plainly ("Waiting for approval in the Refab app or the tray on the PC", and why, e.g. "PETG needs an 80 °C bed, over the 70 °C auto-approve limit") instead of failing.
- Tools never expose secrets (access codes, API keys) and never accept one as an argument.
- `list_jobs` and `get_job` show every job on this install, including other agents' jobs, with who queued each, so agents working at once can see the shared queue.
- After the kill switch, write tools answer `suspended_by_kill_switch` until a person re-enables agents in the app or the tray.
- For the Assistant only, the adapter may also emit A2UI cards from the Refab catalog (ADR-0022) to show a result; human-only cards are placed by ID and filled by the app from the API.
- The renderer never tells an agent what a person did on a human-only card. Agents learn the outcome (approved, denied, cancelled, stopped, kill switch, settings saved) only from the API, through `get_job`, `list_jobs` and `get_settings`. For the Assistant, the adapter also adds a short system note to the conversation from the same job and settings events, never from the renderer.

## Slice tools: schemas
The exact input and output of the M1 slice's tools (work packages M1-13 and M1-20). The server holds these schemas word for word (`services/api/src/tools/schemas.json`; a test compares them with this section). Every input is an object that allows no other field, so a field named like a secret is refused. An output schema's `$ref` names a shared definition below; each tool's output schema as served carries the definitions it uses under `$defs`. A `pattern` is an entity ID: its prefix, `_` and a ULID.

Every call goes through these checks, in order, and stops at the first that fails:
1. the tool exists (`unknown_tool`);
2. the agent's grant exists and is not revoked, loaded afresh on every call (`grant_revoked`);
3. the grant holds the tool's scope (`scope_missing`);
4. the kill switch has not suspended that scope; `view` is never suspended (`suspended_by_kill_switch`);
5. the input fits the tool's input schema (`bad_input`);
6. a `printer_id` argument, or the printer of a `job_id` argument (looked up with the job service's `get`), is in the grant's printer allow-list (`printer_not_allowed`);
7. exactly one application-service call, made as the agent, so the service applies the policy too. Its refusal comes back with the service's or the policy's code (`not_found`, `unavailable`, `settings_change_refused`, a policy reason code); a database or internal failure is `internal`, never described.

A failed call answers `{code, message, detail?}`. Every call, allowed or refused, is written to the activity log as `tool.called`, with the agent as the actor, the tool as the subject (`unknown_tool` for a name that is not a tool), the printer when there is one, the result (`ok`; `refused` for a rule's refusal; `error` for `unknown_tool`, `bad_input`, `not_found`, `unavailable` and `internal`) and `detail: {tool, code}`. Nothing an agent sends is written to the log.

#### Shared definitions
```json
{
  "$defs": {
    "Printer": {
      "type": "object",
      "description": "A printer and the last state its bridge reported. Never holds an access code.",
      "properties": {
        "printer_id": {
          "type": "string"
        },
        "device_id": {
          "type": "string",
          "description": "The bridge it is on."
        },
        "name": {
          "type": "string"
        },
        "driver": {
          "type": "string"
        },
        "connection": {
          "type": "object",
          "description": "How the bridge reaches it (never a credential)."
        },
        "discovery_key": {
          "type": [
            "string",
            "null"
          ]
        },
        "state": {
          "type": [
            "object",
            "null"
          ],
          "description": "Last reported state; null until the bridge reports."
        },
        "local_settings": {
          "type": [
            "object",
            "null"
          ],
          "description": "Bridge-local settings as last reported, read-only (allow_auto_approve)."
        },
        "telemetry": {
          "type": [
            "object",
            "null"
          ],
          "description": "Last telemetry (temperatures, progress)."
        }
      },
      "required": [
        "printer_id",
        "device_id",
        "name",
        "driver",
        "connection",
        "discovery_key",
        "state",
        "local_settings",
        "telemetry"
      ],
      "additionalProperties": false
    },
    "FoundPrinter": {
      "type": "object",
      "description": "A printer a bridge sees now (printers-api, \"Finding printers\"). Nothing found is stored.",
      "properties": {
        "device_id": {
          "type": "string",
          "description": "The bridge that sees it."
        },
        "discovery_key": {
          "type": "string",
          "description": "Stable per physical printer on that bridge (usb:COM3)."
        },
        "transport": {
          "type": "string",
          "enum": [
            "usb",
            "network"
          ]
        },
        "driver": {
          "type": [
            "string",
            "null"
          ],
          "description": "The driver that would handle it (marlin_usb), if the bridge knows."
        },
        "name": {
          "type": [
            "string",
            "null"
          ],
          "description": "The name the port or printer reports."
        },
        "model": {
          "type": [
            "string",
            "null"
          ],
          "description": "The model the printer reports."
        },
        "address": {
          "type": [
            "string",
            "null"
          ],
          "description": "The COM port, or host:port."
        },
        "added_printer_id": {
          "type": [
            "string",
            "null"
          ],
          "description": "A printer on this install already uses it; null otherwise."
        }
      },
      "required": [
        "device_id",
        "discovery_key",
        "transport",
        "driver",
        "name",
        "model",
        "address",
        "added_printer_id"
      ],
      "additionalProperties": false
    },
    "Job": {
      "type": "object",
      "description": "A print job. Every job on this install, with who queued it.",
      "properties": {
        "job_id": {
          "type": "string"
        },
        "printer_id": {
          "type": "string"
        },
        "file_id": {
          "type": "string"
        },
        "name": {
          "type": "string"
        },
        "state": {
          "enum": [
            "draft",
            "slicing",
            "ready",
            "awaiting_approval",
            "queued",
            "delivering",
            "awaiting_bed_clear",
            "starting",
            "printing",
            "paused",
            "completed",
            "failed",
            "cancelled",
            "not_delivered"
          ]
        },
        "pause_reason": {
          "type": [
            "string",
            "null"
          ],
          "description": "For paused: user, agent, command or fault:<kind>."
        },
        "reason": {
          "type": [
            "string",
            "null"
          ],
          "description": "Why it failed, was cancelled, was not delivered or was refused."
        },
        "held": {
          "type": "boolean",
          "description": "Held by the kill switch until a person releases the queue."
        },
        "queue_position": {
          "type": [
            "integer",
            "null"
          ],
          "minimum": 1,
          "description": "1 = next on its printer; null when not queued."
        },
        "approval": {
          "type": [
            "object",
            "null"
          ],
          "description": "The approval it needs on its printer, and why.",
          "properties": {
            "code": {
              "type": "string"
            },
            "message": {
              "type": "string"
            }
          },
          "required": [
            "code",
            "message"
          ],
          "additionalProperties": false
        },
        "queued_by": {
          "type": "object",
          "properties": {
            "kind": {
              "enum": [
                "person",
                "agent",
                "bridge",
                "system"
              ]
            },
            "id": {
              "type": [
                "string",
                "null"
              ]
            }
          },
          "required": [
            "kind",
            "id"
          ],
          "additionalProperties": false
        },
        "created_at": {
          "type": "string"
        },
        "updated_at": {
          "type": "string"
        }
      },
      "required": [
        "job_id",
        "printer_id",
        "file_id",
        "name",
        "state",
        "pause_reason",
        "reason",
        "held",
        "queue_position",
        "approval",
        "queued_by",
        "created_at",
        "updated_at"
      ],
      "additionalProperties": false
    },
    "Settings": {
      "type": "object",
      "description": "A settings layer and what it resolves to.",
      "properties": {
        "scope": {
          "enum": [
            "install",
            "bridge",
            "printer"
          ]
        },
        "id": {
          "type": "string"
        },
        "version": {
          "type": "integer",
          "minimum": 0
        },
        "layer": {
          "type": "object",
          "description": "The keys this layer sets."
        },
        "resolved": {
          "type": "object",
          "description": "Every field with inherited values: approval mode, auto-approve limits, caps."
        },
        "violations": {
          "type": "array",
          "items": {
            "type": "string"
          }
        },
        "local": {
          "type": [
            "object",
            "null"
          ],
          "description": "For a printer: bridge-local settings, read-only (allow_auto_approve, set only in the tray)."
        }
      },
      "required": [
        "scope",
        "id",
        "version",
        "layer",
        "resolved",
        "violations"
      ],
      "additionalProperties": false
    },
    "ActivityEntry": {
      "type": "object",
      "properties": {
        "activity_id": {
          "type": "string"
        },
        "at": {
          "type": "integer",
          "description": "Unix seconds."
        },
        "actor_kind": {
          "type": "string"
        },
        "actor_id": {
          "type": [
            "string",
            "null"
          ]
        },
        "action": {
          "type": "string"
        },
        "printer_id": {
          "type": [
            "string",
            "null"
          ]
        },
        "subject": {
          "type": [
            "string",
            "null"
          ]
        },
        "result": {
          "enum": [
            "ok",
            "refused",
            "error"
          ]
        },
        "detail": {}
      },
      "required": [
        "activity_id",
        "at",
        "actor_kind",
        "actor_id",
        "action",
        "printer_id",
        "subject",
        "result",
        "detail"
      ],
      "additionalProperties": false
    }
  }
}
```

#### `list_printers`
Only the printers in the grant's allow-list.

```json
{
  "input": {
    "type": "object",
    "properties": {},
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "printers": {
        "type": "array",
        "items": {
          "$ref": "#/$defs/Printer"
        }
      }
    },
    "required": [
      "printers"
    ],
    "additionalProperties": false
  }
}
```

#### `get_printer_status`
The camera snapshot URL and the current job's detail come with later tools; `state` and `telemetry` are what the bridge last reported.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "printer_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "printer": {
        "$ref": "#/$defs/Printer"
      }
    },
    "required": [
      "printer"
    ],
    "additionalProperties": false
  }
}
```

#### `get_printer_profile`
The effective profile of `printers-api.md`, "Printer profile". Nothing in it can be written through a tool.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "printer_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "profile": {
        "type": "object",
        "description": "The printer's effective profile. Read-only: only a person writes machine.* and only the printer's reports write capabilities.*.",
        "properties": {
          "printer_id": {
            "type": "string"
          },
          "catalog_profile": {
            "type": [
              "object",
              "null"
            ],
            "description": "The catalog profile the person picked, {id, name}."
          },
          "values": {
            "type": "object",
            "description": "Each profile field as {value, source}: source is person, detected or catalog, or null when no source knows the value."
          },
          "temperature_caps": {
            "type": "object",
            "description": "The caps the policy and the bridge enforce, {nozzle_c, bed_c}, null where unknown. Never from the catalog."
          }
        },
        "required": [
          "printer_id",
          "catalog_profile",
          "values",
          "temperature_caps"
        ],
        "additionalProperties": false
      }
    },
    "required": [
      "profile"
    ],
    "additionalProperties": false
  }
}
```

#### `scan_for_printers`
Asks every bridge with a live session to list the printers it sees now and answers what they found, within 3 s (printers-api, "Finding printers": the same service as `POST /v1/printers/scan`). The bridge lists its ports and opens none, so nothing moves, heats or resets. An entry already added as a printer outside the grant's printer allow-list is left out, so the agent learns nothing of that printer, not even its ID; a free port is always shown. `printer.scan` is logged with the agent.

```json
{
  "input": {
    "type": "object",
    "properties": {},
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "found": {
        "type": "array",
        "items": {
          "$ref": "#/$defs/FoundPrinter"
        }
      },
      "note": {
        "type": "string",
        "description": "A plain sentence for the person, only when something is missing: no bridge is connected, or a bridge did not finish within 3 s."
      }
    },
    "required": [
      "found"
    ],
    "additionalProperties": false
  }
}
```

#### `add_printer`
Adds a printer that `scan_for_printers` found (printers-api, "An agent adding a found printer"). The server looks the entry up in a fresh scan of that bridge and builds the connection itself; the agent never gives a driver, a connection or an access code. v1 takes only a USB entry with a `driver`. The printer starts in `always_ask` with no machine profile and no settings change follows, so nothing can heat it or start a print until the person picks a profile or sets the limits in the `SettingsCard` the Assistant places. The new printer is in no grant's printer allow-list: an agent whose grant lists printers does not see it until a person adds it there in the tray (`in_allow_list` is then `false`, and the summary says so).

Refusals: `not_found` (the bridge is unknown or does not see the entry now), `already_added` (the entry has an `added_printer_id`), `bad_input` (not a USB entry with a driver: the message tells the person to add it from Printers in the app; or a bad name), `bridge_offline` (`printer.add` did not reach the bridge; nothing is stored). `printer.added` is logged with the agent.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "device_id": {
        "type": "string",
        "pattern": "^dev_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "The bridge, from a scan_for_printers entry."
      },
      "discovery_key": {
        "type": "string",
        "minLength": 1,
        "maxLength": 256,
        "description": "The entry's discovery_key, from scan_for_printers."
      },
      "name": {
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "description": "The printer's name, 1 to 64 characters."
      }
    },
    "required": [
      "device_id",
      "discovery_key",
      "name"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string"
      },
      "printer": {
        "$ref": "#/$defs/Printer"
      },
      "in_allow_list": {
        "type": "boolean",
        "description": "Whether this agent's grant reaches the new printer. False when the grant lists printers and this one is not among them: a person adds it there in the tray on the PC."
      }
    },
    "required": [
      "printer_id",
      "printer",
      "in_allow_list"
    ],
    "additionalProperties": false
  }
}
```

#### `upload_file`
Answers a one-time upload URL on 127.0.0.1. `PUT` the bytes to it once, from this PC, before `expires_at` (10 minutes), at most `max_bytes` (256 MiB); the answer is `201` with the file. The first attempt from loopback spends the URL, whatever its outcome; the local-network listener never serves it. The file is stored with the agent as its creator, and the agent's grant is loaded again when the bytes arrive (revoked or suspended: nothing is stored). In M1 the Assistant gets files from the person's phone instead (`POST /v1/files`, the file ID in the conversation).

```json
{
  "input": {
    "type": "object",
    "properties": {
      "name": {
        "type": "string",
        "minLength": 1,
        "maxLength": 255,
        "description": "File name, e.g. bracket.stl."
      },
      "kind": {
        "enum": [
          "mesh",
          "gcode"
        ],
        "description": "mesh for STL or 3MF, gcode for ready G-code."
      },
      "content_type": {
        "type": "string",
        "maxLength": 127
      }
    },
    "required": [
      "name",
      "kind"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "file_id": {
        "type": "string",
        "description": "The file the bytes become; usable once they arrive."
      },
      "upload_url": {
        "type": "string",
        "description": "PUT the bytes here once, from this PC (127.0.0.1), before expires_at."
      },
      "method": {
        "const": "PUT"
      },
      "expires_at": {
        "type": "string"
      },
      "max_bytes": {
        "type": "integer"
      }
    },
    "required": [
      "file_id",
      "upload_url",
      "method",
      "expires_at",
      "max_bytes"
    ],
    "additionalProperties": false
  }
}
```

#### `queue_job`
Calls the job service's `queue`. The job starts in `ready` and does not start until `request_print`.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "file_id": {
        "type": "string",
        "pattern": "^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "An uploaded G-code file."
      },
      "name": {
        "type": "string",
        "minLength": 1,
        "maxLength": 255,
        "description": "Display name; defaults to the file's name."
      }
    },
    "required": [
      "printer_id",
      "file_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      }
    },
    "required": [
      "job"
    ],
    "additionalProperties": false
  }
}
```

#### `request_print`
Calls the job service's `request_print`. `status` is read from the job's state: `awaiting_approval` for `awaiting_approval` and `awaiting_bed_clear`; `queued` for `queued`; `started` for `delivering`, `starting`, `printing`, `paused` and `completed`; `not_started` otherwise. The summary says plainly what it waits for, e.g. "Waiting for approval in the Refab app or the tray on the PC: PETG needs an 80 °C bed, over the 70 °C auto-approve limit."

```json
{
  "input": {
    "type": "object",
    "properties": {
      "job_id": {
        "type": "string",
        "pattern": "^job_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "job_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      },
      "status": {
        "enum": [
          "awaiting_approval",
          "queued",
          "started",
          "not_started"
        ],
        "description": "awaiting_approval: waiting for a person in the Refab app or the tray, to approve (job.approval says why) or to confirm the bed is clear; queued: approved, waiting for the printer; started: on its way to the printer, printing or done; not_started: anything else (job.reason says why)."
      }
    },
    "required": [
      "job",
      "status"
    ],
    "additionalProperties": false
  }
}
```

#### `get_job`
Any job on this install whose printer is in the grant's allow-list, with who queued it.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "job_id": {
        "type": "string",
        "pattern": "^job_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "job_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      }
    },
    "required": [
      "job"
    ],
    "additionalProperties": false
  }
}
```

#### `list_jobs`
Every job on this install, including other agents' and people's, with who queued each (S13).

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "active_only": {
        "type": "boolean",
        "description": "Only jobs not yet completed, failed, cancelled or not delivered."
      },
      "limit": {
        "type": "integer",
        "minimum": 1,
        "maximum": 200,
        "description": "At most this many, newest first (default 50)."
      }
    },
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "jobs": {
        "type": "array",
        "items": {
          "$ref": "#/$defs/Job"
        }
      }
    },
    "required": [
      "jobs"
    ],
    "additionalProperties": false
  }
}
```

#### `cancel_job`
Calls the job service's `cancel` (Control class; stopping is the safe direction). The person's own Cancel stays human-only.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "job_id": {
        "type": "string",
        "pattern": "^job_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "job_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      }
    },
    "required": [
      "job"
    ],
    "additionalProperties": false
  }
}
```

#### `pause_job`
Calls the job service's `pause` (Control class; pausing is the stop direction). The job must be `printing` on a printer that reports printing (`job_not_printing`, `printer_not_printing`). It sends `job.pause` once; asking again while that command is still open sends nothing more. The job shows `paused` (`pause_reason: command`) once the printer reports it: poll `get_job`.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "job_id": {
        "type": "string",
        "pattern": "^job_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "job_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      }
    },
    "required": [
      "job"
    ],
    "additionalProperties": false
  }
}
```

#### `resume_job`
Calls the job service's `resume`. After a plain pause (`pause_reason: command`) it sends `job.resume`. After a fault pause (`fault:…`, including a pause on the printer itself) it answers `needs_human`, in every approval mode: only a person resumes it, in the Refab app or the tray (ADR-0023). The job must be `paused` and the printer must report a pause (`job_not_paused`, `printer_not_paused`).

```json
{
  "input": {
    "type": "object",
    "properties": {
      "job_id": {
        "type": "string",
        "pattern": "^job_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": [
      "job_id"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": {
        "$ref": "#/$defs/Job"
      }
    },
    "required": [
      "job"
    ],
    "additionalProperties": false
  }
}
```

#### `set_temperature`
Calls the fleet service's `set_temperature` (Heat / move class). The policy decides: the printer is enabled and `idle` or `paused` (`printer_not_idle`), `heat` is in its `safety.allowed_remote_actions` (`action_not_allowed`), and a target above 0 is within the heater's cap (`over_cap`; an unknown cap is `cap_unknown`). Allowed, `printer.set_temperature` goes to the bridge once, whose gate checks it again.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "heater": {
        "enum": [
          "nozzle",
          "bed"
        ],
        "description": "The heater; there is no chamber control in v1."
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "maximum": 7,
        "description": "Which nozzle on a printer with several (default 0)."
      },
      "target_c": {
        "type": "number",
        "minimum": 0,
        "description": "Target in °C; 0 turns the heater off. A target above 0 must be within the printer's cap."
      }
    },
    "required": [
      "printer_id",
      "heater",
      "target_c"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "sent": {
        "type": "object",
        "description": "The command sent to the printer's bridge, once.",
        "properties": {
          "type": {
            "const": "printer.set_temperature"
          },
          "heater": {
            "enum": [
              "nozzle",
              "bed"
            ]
          },
          "index": {
            "type": "integer",
            "minimum": 0
          },
          "target_c": {
            "type": "number",
            "minimum": 0
          }
        },
        "required": [
          "type",
          "heater",
          "index",
          "target_c"
        ],
        "additionalProperties": false
      }
    },
    "required": [
      "sent"
    ],
    "additionalProperties": false
  }
}
```

#### `home`
Calls the fleet service's `home` (Heat / move class). The printer is enabled and `idle` or `paused` (`printer_not_idle`), and `move` is in its `safety.allowed_remote_actions` (`action_not_allowed`). Allowed, `printer.home` goes to the bridge once, whose gate checks it again.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "axes": {
        "type": "array",
        "items": {
          "enum": [
            "x",
            "y",
            "z"
          ]
        },
        "minItems": 1,
        "maxItems": 3,
        "description": "Axes to home, each at most once, e.g. [\"x\", \"y\", \"z\"] for all."
      }
    },
    "required": [
      "printer_id",
      "axes"
    ],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "sent": {
        "type": "object",
        "description": "The command sent to the printer's bridge, once.",
        "properties": {
          "type": {
            "const": "printer.home"
          },
          "axes": {
            "type": "array",
            "items": {
              "enum": [
                "x",
                "y",
                "z"
              ]
            },
            "minItems": 1,
            "maxItems": 3
          }
        },
        "required": [
          "type",
          "axes"
        ],
        "additionalProperties": false
      }
    },
    "required": [
      "sent"
    ],
    "additionalProperties": false
  }
}
```

#### `get_settings`
The printer's layer and its resolved view, including `approval_mode`, the `auto_approve.*` limits, the caps, and `local.allow_auto_approve` (read-only; set only in the tray).

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "The printer; leave out for the install's settings."
      }
    },
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "settings": {
        "$ref": "#/$defs/Settings"
      }
    },
    "required": [
      "settings"
    ],
    "additionalProperties": false
  }
}
```

#### `request_settings_change`
Never changes anything, for any field. The policy decides the answer against the stored settings (`decide_settings_change`, or `decide_grant_change` for `agent_id`) and nothing is stored from it. A user-owned field (safety, approval mode and limits, grants, scopes) answers `settings_change_refused`; any other field answers that code too (an `agent_bounded` field is changed only through its own tool, e.g. `save_calibration`), or the policy's code for an unknown or invalid field. Every refusal says "Nothing was changed." and carries `detail`: `{"key": <field>, "where": {"path": "settings/printers/prn_…?field=approval_mode", "surfaces": ["app", "tray"]}}`; `surfaces` is `["tray"]` for a grant field and for `allow_auto_approve`. The attempt is logged.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "A printer's setting."
      },
      "agent_id": {
        "type": "string",
        "pattern": "^agt_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "An agent grant's field (scopes, printers). Give at most one of printer_id and agent_id; neither means the install's settings."
      },
      "changes": {
        "type": "object",
        "minProperties": 1,
        "maxProperties": 32,
        "description": "Field keys and the values asked for, e.g. {\"approval_mode\": \"auto_approve\"}."
      },
      "reason": {
        "type": "string",
        "maxLength": 500,
        "description": "Why, for the person."
      }
    },
    "required": [
      "changes"
    ],
    "additionalProperties": false
  },
  "output": {
    "description": "Never returned: the tool always answers an error, settings_change_refused for a user-owned field, with detail.where.",
    "not": {}
  }
}
```

#### `get_activity_log`
The newest entries of the whole install's log. Entries never hold a secret.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "limit": {
        "type": "integer",
        "minimum": 1,
        "maximum": 200,
        "description": "At most this many, newest first (default 50)."
      }
    },
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "entries": {
        "type": "array",
        "items": {
          "$ref": "#/$defs/ActivityEntry"
        }
      }
    },
    "required": [
      "entries"
    ],
    "additionalProperties": false
  }
}
```
