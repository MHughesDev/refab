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
| `get_fleet_status` | view | Summary across all printers |
| `list_jobs` / `get_job` | view | Print jobs and their states |
| `upload_file` | design | Get a one-time upload URL on the server (on 127.0.0.1 for an agent on the PC) for an STL/3MF or a G-code file; returns a file ID. The server never reads a file path an agent names |
| `upload_model` | design | Add an uploaded STL or 3MF as a model to print |
| `slice` | prepare | Create a print job from an approved design version or an uploaded model and slice it for a printer with the slicer the user installed (P1, "Design tools"). If no slicer is installed, says so |
| `get_slice` | view | A sliced job's time, filament and temperatures (P1, "Design tools") |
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
Photos → CAD is in v1, milestone P1 (`photos-to-cad.md`). The design tools work on designs and their versions (`job-lifecycle.md`, "Design states"); a version holds a design document (`design-document.md`), a JSON feature tree the CAD worker builds. **The model never writes code that runs**: no tool takes code, a script, a path or a command, and a design document outside its schema is refused (`design_invalid`). All of them are served from P1: P1-09 builds the design tools, P1-10 `slice` and `get_slice`. Their exact schemas are in "Design tools: schemas" below.

| Tool | Scope | Purpose |
|---|---|---|
| `create_design` | design | Start a design from a description, photos (the person takes them in the capture card the Assistant places) or an uploaded model |
| `list_designs` | view | The install's designs, newest first |
| `get_design` | view | A design: state, capture, progress, scan, intake questions and answers, and a version with its document, files, key dimensions and errors |
| `get_design_schema` | view | The design document's JSON Schema, a short design guide and the examples, for writing a document |
| `answer_intake` | design | Record the person's answers to the intake questions |
| `update_design` | design | A revision: a whole document, new parameter values or a JSON Patch, against the latest version; builds a new version |
| `measure_model` | design | Bounding box, volume, sections (holes, outlines) and thickness, on the scan, the uploaded model or a built version |
| `render_preview` | design | A version's (or the scan's) 3D preview, renders and key dimensions; the Assistant shows the 3D preview card |
| `abandon_design` | design | End a design; its worker runs are cancelled |
| `get_compute_status` | view | The PC's compute tier, the pin, the engine pack and the workers, with what the tier means for a scan; the Assistant shows the tier card |
| `slice` | prepare | A print job from an approved design version or an uploaded model, sliced for a printer |
| `get_slice` | view | A sliced job's summary |

- **No agent approves a design version.** Approval for printing is the person's (`safety-policy.md`, "Designs (P1)"): the human-only `ApproveDesignButton` the app pins to the 3D preview card (`app-socket.md`). `slice` refuses a version that is not approved (`design_not_approved`).
- **No agent takes photos or pins the tier.** Photos come only from the capture card, over the person's paired connection; the tier pin is a person's setting (`jobs-api.md`, "Designs"). Agents read both.
- **Designs belong to the install.** Every agent sees every design, like the shared job list, with who created it. The printer allow-list applies where a printer is named: `create_design`'s and `answer_intake`'s `printer_id`, and `slice`'s, as the check order's step 6 (the service checks the one inside `answers`).
- **Long work returns at once.** `create_design`, `update_design` and the worker runs behind them return with the state; the agent polls `get_design` (the app gets progress on its socket). `measure_model` waits for its run, at most 120 s (`timed_out`).
- **No images in results.** Results carry file IDs and numbers, never a photo or a render (`photos-to-cad.md`, "Privacy"). The app shows renders from the file IDs.
- **Refusals** add these codes to the check order's: `engine_missing`, `too_many_designs`, `too_many_versions`, `design_busy`, `design_final`, `intake_incomplete`, `version_conflict`, `design_invalid` (with `detail.errors` as in `design-document.md`, "Checking and refusal"), `not_ready`, `busy`, `timed_out`, `design_not_approved`, `slicer_missing`, `model_not_sliceable`.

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

## Design tools: schemas
The exact input and output of the design tools (P1-09) and of `slice` and `get_slice` (P1-10), in the same form and with the same check order as "Slice tools: schemas", and in the same subset of JSON Schema (the keywords and ID patterns the tool layer's validator checks). The server holds them word for word in `services/api/src/tools/schemas.json`. **Test to update:** `schemas_match_spec` (`services/api/src/tools/tests.rs`) reads only "Slice tools: schemas" today; the first package that registers a tool from this section (P1-09 or P1-10) extends it to read this section too, with these shared definitions merged into the same `$defs`, and keeps "no extra tools in the spec" across both sections.

Where an input cannot say in this subset that exactly one of some fields must be given (`update_design`, `slice`), the tool's service checks it and answers `bad_input`.

#### Shared definitions (design tools)
```json
{
  "$defs": {
    "Size": {
      "type": "object",
      "description": "Extents along X, Y and Z, in mm.",
      "properties": {
        "x": { "type": "number", "minimum": 0 },
        "y": { "type": "number", "minimum": 0 },
        "z": { "type": "number", "minimum": 0 }
      },
      "required": ["x", "y", "z"],
      "additionalProperties": false
    },
    "Render": {
      "type": "object",
      "description": "A PNG render, by file ID (GET /v1/files/{file_id}/content).",
      "properties": {
        "view": { "enum": ["iso", "front", "top", "right"] },
        "file_id": { "type": "string" }
      },
      "required": ["view", "file_id"],
      "additionalProperties": false
    },
    "KeyDimension": {
      "type": "object",
      "properties": {
        "name": { "type": "string" },
        "value": { "type": "number" },
        "unit": { "enum": ["mm", "deg", "count", "ratio"] }
      },
      "required": ["name", "value", "unit"],
      "additionalProperties": false
    },
    "Actor": {
      "type": "object",
      "properties": {
        "kind": { "enum": ["person", "agent", "system"] },
        "id": { "type": ["string", "null"] }
      },
      "required": ["kind", "id"],
      "additionalProperties": false
    },
    "Reason": {
      "type": "object",
      "properties": {
        "code": { "type": "string" },
        "message": { "type": "string" }
      },
      "required": ["code", "message"],
      "additionalProperties": false
    },
    "KeyDimensionAnswer": {
      "type": "object",
      "properties": {
        "name": { "type": "string", "minLength": 1, "maxLength": 64 },
        "value_mm": { "type": "number", "minimum": 0, "maximum": 1000 },
        "tolerance_mm": { "type": "number", "minimum": 0, "maximum": 10 },
        "source": { "enum": ["person", "measured"] }
      },
      "required": ["name", "value_mm", "source"],
      "additionalProperties": false
    },
    "Design": {
      "type": "object",
      "description": "A design (photos-to-cad.md). Every design on this install, with who created it. Holds file IDs, never a file's bytes.",
      "properties": {
        "design_id": { "type": "string" },
        "name": { "type": "string" },
        "source": { "enum": ["description", "photos", "model"] },
        "state": {
          "enum": ["created", "capturing", "reconstructing", "cleaning", "intake", "modeling", "review", "approved", "failed", "abandoned"]
        },
        "state_reason": {
          "type": ["object", "null"],
          "description": "Why it is in this state, when that needs saying: more_photos_needed, or why it failed.",
          "properties": {
            "code": { "type": "string" },
            "message": { "type": "string" }
          },
          "required": ["code", "message"],
          "additionalProperties": false
        },
        "description": { "type": ["string", "null"] },
        "model_file_id": { "type": ["string", "null"], "description": "The uploaded model it started from." },
        "capture": {
          "type": ["object", "null"],
          "description": "For a design from photos.",
          "properties": {
            "photos": { "type": "integer", "minimum": 0 },
            "min_photos": { "type": "integer" },
            "recommended_photos": { "type": "integer" },
            "max_photos": { "type": "integer" },
            "scale_bar_mm": { "type": ["number", "null"], "description": "The check bar as the person measured it, once capture finished." }
          },
          "required": ["photos", "min_photos", "recommended_photos", "max_photos", "scale_bar_mm"],
          "additionalProperties": false
        },
        "progress": {
          "type": ["object", "null"],
          "description": "The worker run in progress, if any.",
          "properties": {
            "task": { "type": "string" },
            "stage": { "type": "string" },
            "fraction": { "type": "number", "minimum": 0, "maximum": 1 },
            "message": { "type": ["string", "null"] },
            "queued": { "type": "boolean", "description": "Waiting for the PC's workers." }
          },
          "required": ["task", "stage", "fraction", "message", "queued"],
          "additionalProperties": false
        },
        "scan": {
          "type": ["object", "null"],
          "description": "The cleaned scan or uploaded model, once cleaning is done.",
          "properties": {
            "mesh_file_id": { "type": "string" },
            "preview_file_id": { "type": "string" },
            "renders": { "type": "array", "items": { "$ref": "#/$defs/Render" } },
            "bounding_box_mm": { "$ref": "#/$defs/Size" },
            "volume_mm3": { "type": ["number", "null"] },
            "quality": { "enum": ["full", "draft", "model"], "description": "full or draft for a scan (by pipeline), model for an uploaded model." },
            "tier": { "enum": ["cuda", "other_gpu", "cpu", null] },
            "fell_back": { "type": "boolean", "description": "A GPU run failed and the scan was made on the CPU." },
            "scale": {
              "type": ["object", "null"],
              "properties": {
                "mm_per_unit": { "type": "number" },
                "markers_used": { "type": "integer" },
                "pair_spread_pct": { "type": "number" },
                "plane_rms_mm": { "type": "number" },
                "confidence": { "enum": ["high", "medium", "low"] }
              },
              "required": ["mm_per_unit", "markers_used", "pair_spread_pct", "plane_rms_mm", "confidence"],
              "additionalProperties": false
            },
            "units_suspect": { "type": "boolean" }
          },
          "required": ["mesh_file_id", "preview_file_id", "renders", "bounding_box_mm", "volume_mm3", "quality", "tier", "fell_back", "scale", "units_suspect"],
          "additionalProperties": false
        },
        "intake": {
          "type": "object",
          "properties": {
            "questions": {
              "type": "array",
              "items": {
                "type": "object",
                "properties": {
                  "key": { "enum": ["purpose", "mode", "material", "key_dimensions", "printer_id", "notes"] },
                  "text": { "type": "string" },
                  "required": { "type": "boolean" },
                  "answered": { "type": "boolean" }
                },
                "required": ["key", "text", "required", "answered"],
                "additionalProperties": false
              }
            },
            "answers": { "type": "object", "description": "The answers so far, as answer_intake takes them." },
            "complete": { "type": "boolean", "description": "Every required question is answered." }
          },
          "required": ["questions", "answers", "complete"],
          "additionalProperties": false
        },
        "latest_version": { "type": ["integer", "null"], "minimum": 1 },
        "approved_versions": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
        "created_by": { "$ref": "#/$defs/Actor" },
        "created_at": { "type": "string" },
        "updated_at": { "type": "string" }
      },
      "required": [
        "design_id", "name", "source", "state", "state_reason", "description", "model_file_id", "capture", "progress",
        "scan", "intake", "latest_version", "approved_versions", "created_by", "created_at", "updated_at"
      ],
      "additionalProperties": false
    },
    "DesignVersion": {
      "type": "object",
      "description": "One immutable version of a design (job-lifecycle.md, Design states).",
      "properties": {
        "version_id": { "type": "string" },
        "design_id": { "type": "string" },
        "version": { "type": "integer", "minimum": 1 },
        "parent_version": { "type": ["integer", "null"] },
        "state": { "enum": ["building", "built", "build_failed", "approved"] },
        "change": {
          "type": "object",
          "properties": {
            "kind": { "enum": ["document", "parameters", "patch"] },
            "summary": { "type": "string" }
          },
          "required": ["kind", "summary"],
          "additionalProperties": false
        },
        "document": { "type": "object", "description": "The whole design document (design-document.md)." },
        "document_sha256": { "type": "string" },
        "files": {
          "type": "object",
          "description": "File IDs of the built version's exports: null until built, and step is null for a mesh-only document.",
          "properties": {
            "step": { "type": ["string", "null"] },
            "stl": { "type": ["string", "null"] },
            "threemf": { "type": ["string", "null"] },
            "glb": { "type": ["string", "null"] }
          },
          "required": ["step", "stl", "threemf", "glb"],
          "additionalProperties": false
        },
        "renders": { "type": "array", "items": { "$ref": "#/$defs/Render" } },
        "key_dimensions": { "type": "array", "items": { "$ref": "#/$defs/KeyDimension" } },
        "bounding_box_mm": {
          "type": ["object", "null"],
          "properties": {
            "x": { "type": "number", "minimum": 0 },
            "y": { "type": "number", "minimum": 0 },
            "z": { "type": "number", "minimum": 0 }
          },
          "required": ["x", "y", "z"],
          "additionalProperties": false
        },
        "volume_mm3": { "type": ["number", "null"] },
        "fits_printer": { "type": ["boolean", "null"], "description": "Fits the intake printer's build volume in some orientation; null with no printer or no known volume." },
        "warnings": { "type": "array", "items": { "$ref": "#/$defs/Reason" } },
        "errors": {
          "type": "array",
          "description": "For build_failed: the errors of design-document.md, Checking and refusal.",
          "items": {
            "type": "object",
            "properties": {
              "code": { "type": "string" },
              "path": { "type": "string" },
              "feature_id": { "type": ["string", "null"] },
              "message": { "type": "string" }
            },
            "required": ["code", "path", "feature_id", "message"],
            "additionalProperties": false
          }
        },
        "approved": {
          "type": ["object", "null"],
          "description": "Who approved it for printing, and when. Only ever a person.",
          "properties": {
            "by": { "type": "string", "description": "tray or phone:<id>." },
            "at": { "type": "string" }
          },
          "required": ["by", "at"],
          "additionalProperties": false
        },
        "created_by": { "$ref": "#/$defs/Actor" },
        "created_at": { "type": "string" }
      },
      "required": [
        "version_id", "design_id", "version", "parent_version", "state", "change", "document", "document_sha256", "files",
        "renders", "key_dimensions", "bounding_box_mm", "volume_mm3", "fits_printer", "warnings", "errors", "approved",
        "created_by", "created_at"
      ],
      "additionalProperties": false
    },
    "Gpu": {
      "type": "object",
      "properties": {
        "vendor": { "enum": ["nvidia", "amd", "intel", "other"] },
        "name": { "type": "string" },
        "vram_mb": { "type": ["integer", "null"] },
        "cuda_compute_capability": { "type": ["string", "null"] },
        "driver_cuda_version": { "type": ["string", "null"] }
      },
      "required": ["vendor", "name", "vram_mb", "cuda_compute_capability", "driver_cuda_version"],
      "additionalProperties": false
    },
    "ComputeStatus": {
      "type": "object",
      "description": "The PC's compute tier for scans (photos-to-cad.md, Compute tiers).",
      "properties": {
        "detecting": { "type": "boolean" },
        "detected_tier": { "enum": ["cuda", "other_gpu", "cpu"] },
        "pinned_tier": { "enum": ["other_gpu", "cpu", null], "description": "A person's ceiling; null for none." },
        "effective_tier": { "enum": ["cuda", "other_gpu", "cpu"] },
        "scan_quality": { "enum": ["full", "draft", "unavailable"] },
        "message": { "type": "string", "description": "What the tier means for a scan, for the person." },
        "gpu": {
          "type": ["object", "null"],
          "description": "The GPU scans use, if any.",
          "properties": {
            "vendor": { "enum": ["nvidia", "amd", "intel", "other"] },
            "name": { "type": "string" },
            "vram_mb": { "type": ["integer", "null"] },
            "cuda_compute_capability": { "type": ["string", "null"] },
            "driver_cuda_version": { "type": ["string", "null"] }
          },
          "required": ["vendor", "name", "vram_mb", "cuda_compute_capability", "driver_cuda_version"],
          "additionalProperties": false
        },
        "adapters": { "type": "array", "items": { "$ref": "#/$defs/Gpu" } },
        "engine_pack": {
          "type": "object",
          "properties": {
            "installed": { "type": "boolean" },
            "name": { "type": ["string", "null"] },
            "version": { "type": ["string", "null"] },
            "build": { "enum": ["official", "refab", null] }
          },
          "required": ["installed", "name", "version", "build"],
          "additionalProperties": false
        },
        "workers": {
          "type": "object",
          "properties": {
            "running": { "type": "integer", "minimum": 0 },
            "queued": { "type": "integer", "minimum": 0 }
          },
          "required": ["running", "queued"],
          "additionalProperties": false
        },
        "detected_at": { "type": ["string", "null"] },
        "detection_error": { "type": ["string", "null"] }
      },
      "required": [
        "detecting", "detected_tier", "pinned_tier", "effective_tier", "scan_quality", "message", "gpu", "adapters",
        "engine_pack", "workers", "detected_at", "detection_error"
      ],
      "additionalProperties": false
    },
    "Measurement": {
      "type": "object",
      "description": "bounding_box and volume need nothing else; section needs axis and offset; thickness needs point and direction.",
      "properties": {
        "kind": { "enum": ["bounding_box", "volume", "section", "thickness"] },
        "axis": { "enum": ["X", "Y", "Z"] },
        "offset": { "type": "number", "minimum": -1000, "maximum": 1000, "description": "mm along the axis." },
        "point": {
          "type": "array",
          "minItems": 3,
          "maxItems": 3,
          "items": { "type": "number", "minimum": -1000, "maximum": 1000 },
          "description": "A point outside the model, in mm."
        },
        "direction": { "enum": ["+X", "-X", "+Y", "-Y", "+Z", "-Z"] }
      },
      "required": ["kind"],
      "additionalProperties": false
    },
    "MeasureResult": {
      "type": "object",
      "description": "One result per measurement, in order (worker-protocol.md, mesh.measure). Lengths in mm.",
      "properties": {
        "kind": { "enum": ["bounding_box", "volume", "section", "thickness"] },
        "min": { "type": "array", "items": { "type": "number" } },
        "max": { "type": "array", "items": { "type": "number" } },
        "size": { "type": "array", "items": { "type": "number" } },
        "volume_mm3": { "type": "number" },
        "area_mm2": { "type": "number" },
        "axis": { "enum": ["X", "Y", "Z"] },
        "offset": { "type": "number" },
        "loops": {
          "type": "array",
          "maxItems": 50,
          "items": {
            "type": "object",
            "properties": {
              "shape": { "enum": ["circle", "outline"] },
              "center": { "type": "array", "items": { "type": "number" } },
              "diameter": { "type": ["number", "null"] },
              "size": { "type": "array", "items": { "type": "number" } },
              "perimeter_mm": { "type": "number" }
            },
            "required": ["shape", "center", "diameter", "size", "perimeter_mm"],
            "additionalProperties": false
          }
        },
        "point": { "type": "array", "items": { "type": "number" } },
        "direction": { "enum": ["+X", "-X", "+Y", "-Y", "+Z", "-Z"] },
        "thickness_mm": { "type": ["number", "null"] }
      },
      "required": ["kind"],
      "additionalProperties": false
    },
    "SliceResult": {
      "type": "object",
      "description": "What slicing a job made. Temperatures are the highest the G-code sets.",
      "properties": {
        "state": { "enum": ["slicing", "done", "failed"] },
        "source": {
          "type": "object",
          "properties": {
            "kind": { "enum": ["design_version", "file"] },
            "design_id": { "type": ["string", "null"] },
            "version": { "type": ["integer", "null"] },
            "file_id": { "type": "string", "description": "The model file that was sliced." }
          },
          "required": ["kind", "design_id", "version", "file_id"],
          "additionalProperties": false
        },
        "slicer": {
          "type": ["object", "null"],
          "properties": {
            "name": { "enum": ["orcaslicer", "prusaslicer"] },
            "version": { "type": "string" }
          },
          "required": ["name", "version"],
          "additionalProperties": false
        },
        "profile": { "type": ["string", "null"] },
        "material": { "type": ["string", "null"] },
        "quality": { "type": ["string", "null"] },
        "print_time_s": { "type": ["integer", "null"] },
        "filament_g": { "type": ["number", "null"] },
        "filament_mm": { "type": ["number", "null"] },
        "nozzle_c": { "type": ["number", "null"] },
        "bed_c": { "type": ["number", "null"] },
        "layer_height_mm": { "type": ["number", "null"] },
        "gcode_file_id": { "type": ["string", "null"] },
        "warnings": { "type": "array", "items": { "type": "string" } },
        "error": {
          "type": ["object", "null"],
          "properties": {
            "code": { "type": "string" },
            "message": { "type": "string" }
          },
          "required": ["code", "message"],
          "additionalProperties": false
        }
      },
      "required": [
        "state", "source", "slicer", "profile", "material", "quality", "print_time_s", "filament_g", "filament_mm",
        "nozzle_c", "bed_c", "layer_height_mm", "gcode_file_id", "warnings", "error"
      ],
      "additionalProperties": false
    }
  }
}
```

#### `create_design`
Starts a design. `photos`: the design moves to `capturing`, and the Assistant places the capture card; without an engine pack it is refused (`engine_missing`), with the message of `photos-to-cad.md`, "What the Assistant says". `model`: `file_id` is required and must be a `mesh` or `cad` file on this install (`not_found`; another kind is `bad_input`); cleaning starts. `description`: straight to intake. `file_id` with another source is `bad_input`. More than 20 designs not yet final is `too_many_designs`. `design.created` is logged with the agent.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "name": {
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "description": "What to call it, e.g. Shelf bracket."
      },
      "source": {
        "enum": ["description", "photos", "model"],
        "description": "description: from what the person says and measures; photos: a scan with the scale card; model: an uploaded STL, 3MF, OBJ, PLY or STEP."
      },
      "description": {
        "type": "string",
        "maxLength": 4000,
        "description": "What the person wants, in their words."
      },
      "file_id": {
        "type": "string",
        "pattern": "^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "The uploaded model, for source model only."
      },
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
        "description": "The printer it is for, if known (the intake's printer_id)."
      }
    },
    "required": ["name", "source"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design": { "$ref": "#/$defs/Design" }
    },
    "required": ["design"],
    "additionalProperties": false
  }
}
```

#### `list_designs`
Every design on this install, newest first, with who created it.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "active_only": {
        "type": "boolean",
        "description": "Only designs not failed or abandoned."
      },
      "limit": {
        "type": "integer",
        "minimum": 1,
        "maximum": 200,
        "description": "At most this many (default 50)."
      }
    },
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "designs": {
        "type": "array",
        "items": { "$ref": "#/$defs/Design" }
      }
    },
    "required": ["designs"],
    "additionalProperties": false
  }
}
```

#### `get_design`
A design and one of its versions: `version` if given (`not_found` if it does not exist), else the latest; `null` before the first.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "version": {
        "type": "integer",
        "minimum": 1
      }
    },
    "required": ["design_id"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design": { "$ref": "#/$defs/Design" },
      "version": {
        "type": ["object", "null"],
        "description": "A DesignVersion (shared definitions), or null before the first version."
      }
    },
    "required": ["design", "version"],
    "additionalProperties": false
  }
}
```

#### `get_design_schema`
What an agent needs to write a design document: the JSON Schema of `design-document.md` word for word, a short guide (coordinates, modes, selectors, revisions, and the FDM guidance of `photos-to-cad.md`, "Modeling"), and the spec's two examples.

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
      "schema_version": { "const": 1 },
      "schema": {
        "type": "object",
        "description": "The design document's JSON Schema."
      },
      "guide": { "type": "string" },
      "examples": {
        "type": "array",
        "items": { "type": "object" }
      }
    },
    "required": ["schema_version", "schema", "guide", "examples"],
    "additionalProperties": false
  }
}
```

#### `answer_intake`
Records what the person said, merged into the design's answers (a key given again replaces the earlier answer). Refused once the design is final (`design_final`). It changes no state; once every required question is answered, `intake.complete` is true.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "answers": {
        "type": "object",
        "minProperties": 1,
        "properties": {
          "purpose": { "type": "string", "minLength": 1, "maxLength": 500 },
          "mode": { "enum": ["replicate", "remodel", "modify"] },
          "material": {
            "type": "string",
            "minLength": 1,
            "maxLength": 32,
            "description": "PLA, PETG, ABS, ASA, TPU, another name, or unknown."
          },
          "key_dimensions": {
            "type": "array",
            "maxItems": 32,
            "items": { "$ref": "#/$defs/KeyDimensionAnswer" }
          },
          "printer_id": {
            "type": "string",
            "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
          },
          "notes": { "type": "string", "maxLength": 2000 }
        },
        "additionalProperties": false
      }
    },
    "required": ["design_id", "answers"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design": { "$ref": "#/$defs/Design" }
    },
    "required": ["design"],
    "additionalProperties": false
  }
}
```

#### `update_design`
A revision (`design-document.md`, "Revisions"): exactly one of `document`, `parameters` and `patch` (`bad_input` otherwise), against `base_version`, the design's latest version (`0` before the first; another is `version_conflict`). The server applies it and checks the whole resulting document; one that fails is `design_invalid` with `detail.errors`, and nothing is stored. Accepted, it is stored as the next version (`building`), the design moves to `modeling` and the build starts; poll `get_design`. Refused while the design is busy or final, or before intake is complete (`job-lifecycle.md`, "Design states"). `design.version_created` is logged with the agent; the document is stored with the version, never in the activity log.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "base_version": {
        "type": "integer",
        "minimum": 0,
        "description": "The design's latest version; 0 before the first."
      },
      "change_summary": {
        "type": "string",
        "minLength": 1,
        "maxLength": 500,
        "description": "What changed, for the person, e.g. Deeper grip grooves."
      },
      "document": {
        "type": "object",
        "description": "A whole design document, schema version 1 (design-document.md; get_design_schema)."
      },
      "parameters": {
        "type": "object",
        "minProperties": 1,
        "maxProperties": 64,
        "description": "New values for existing parameters, {name: number}."
      },
      "patch": {
        "type": "array",
        "minItems": 1,
        "maxItems": 100,
        "description": "A JSON Patch (RFC 6902) on the base version's document.",
        "items": {
          "type": "object",
          "properties": {
            "op": { "enum": ["add", "remove", "replace", "move", "copy", "test"] },
            "path": { "type": "string", "maxLength": 512 },
            "from": { "type": "string", "maxLength": 512 },
            "value": { "description": "For add, replace and test." }
          },
          "required": ["op", "path"],
          "additionalProperties": false
        }
      }
    },
    "required": ["design_id", "base_version", "change_summary"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design": { "$ref": "#/$defs/Design" },
      "version": { "$ref": "#/$defs/DesignVersion" }
    },
    "required": ["design", "version"],
    "additionalProperties": false
  }
}
```

#### `measure_model`
Measures the design's scan or uploaded model (`target: scan`), or a built version's part (`target: version`: the latest built one unless `version` is given), with a `mesh.measure` run (`worker-protocol.md`). It waits for the run, at most 120 s (`timed_out`). `not_ready` if there is no scan or built version yet; `busy` if the PC's workers are full.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "target": { "enum": ["scan", "version"] },
      "version": { "type": "integer", "minimum": 1 },
      "measurements": {
        "type": "array",
        "minItems": 1,
        "maxItems": 20,
        "items": { "$ref": "#/$defs/Measurement" }
      }
    },
    "required": ["design_id", "target", "measurements"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "target": { "enum": ["scan", "version"] },
      "version": { "type": ["integer", "null"] },
      "results": {
        "type": "array",
        "items": { "$ref": "#/$defs/MeasureResult" }
      }
    },
    "required": ["target", "version", "results"],
    "additionalProperties": false
  }
}
```

#### `render_preview`
What the 3D preview card shows: a built version (`version`, else the latest built one), or the scan or uploaded model when there is no built version yet (`version`, `version_id` and `version_state` are then `null`). It starts no worker run: the files come from the build or the cleanup. `not_ready` if there is neither. For the Assistant, the card builder places the `DesignPreview` card from this result (`app-socket.md`, "Cards").

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "version": { "type": "integer", "minimum": 1 }
    },
    "required": ["design_id"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design_id": { "type": "string" },
      "version": { "type": ["integer", "null"] },
      "version_id": { "type": ["string", "null"] },
      "version_state": { "enum": ["built", "approved", null] },
      "glb_file_id": { "type": "string" },
      "renders": {
        "type": "array",
        "items": { "$ref": "#/$defs/Render" }
      },
      "key_dimensions": {
        "type": "array",
        "items": { "$ref": "#/$defs/KeyDimension" }
      },
      "bounding_box_mm": { "$ref": "#/$defs/Size" },
      "fits_printer": { "type": ["boolean", "null"] }
    },
    "required": [
      "design_id", "version", "version_id", "version_state", "glb_file_id", "renders", "key_dimensions",
      "bounding_box_mm", "fits_printer"
    ],
    "additionalProperties": false
  }
}
```

#### `abandon_design`
Ends a design that is not final (`design_final` otherwise): it moves to `abandoned`, and its queued and running worker runs are cancelled. Its approved versions can still be sliced. `design.abandoned` is logged with the agent.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      }
    },
    "required": ["design_id"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "design": { "$ref": "#/$defs/Design" }
    },
    "required": ["design"],
    "additionalProperties": false
  }
}
```

#### `get_compute_status`
The same view as `GET /v1/compute` (`jobs-api.md`, "Designs"). Read-only: the pin is a person's setting. For the Assistant, the card builder places the human-only `ComputeTierCard` from this result, where the person sees the tier and can pin a lower one.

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
      "compute": { "$ref": "#/$defs/ComputeStatus" }
    },
    "required": ["compute"],
    "additionalProperties": false
  }
}
```

#### `slice`
Creates a print job for `printer_id` from exactly one source (`bad_input` otherwise): an approved design version (`design_id` and `version`; `design_not_approved` if that version is not approved), or an uploaded model file (`file_id`, a `mesh` or `cad` file; another kind is `model_not_sliceable`; a design version's output is refused with `design_not_approved` unless that version is approved). The job starts in `draft`, moves to `slicing` at once, and the tool returns; poll `get_job`, then `get_slice`. `material` and `quality` default to the printer's loaded material and default quality (`configuration.md`, "Slicing presets" and "Job"). With no slicer installed it answers `slicer_missing` and makes no job. Slicing makes the job `ready` (or `failed` with the reason); it never starts a print: `request_print` does, under the approval policy.

```json
{
  "input": {
    "type": "object",
    "properties": {
      "printer_id": {
        "type": "string",
        "pattern": "^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "design_id": {
        "type": "string",
        "pattern": "^dsn_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "version": { "type": "integer", "minimum": 1 },
      "file_id": {
        "type": "string",
        "pattern": "^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$"
      },
      "name": {
        "type": "string",
        "minLength": 1,
        "maxLength": 255,
        "description": "The job's display name; defaults to the design's or the file's name."
      },
      "material": { "type": "string", "minLength": 1, "maxLength": 32 },
      "quality": { "type": "string", "minLength": 1, "maxLength": 32 }
    },
    "required": ["printer_id"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": { "$ref": "#/$defs/Job" }
    },
    "required": ["job"],
    "additionalProperties": false
  }
}
```

#### `get_slice`
A job and what slicing made for it; `slice` is `null` for a job made from ready G-code. Any job whose printer is in the grant's allow-list. For the Assistant, a `done` result places the `SliceSummary` card.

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
    "required": ["job_id"],
    "additionalProperties": false
  },
  "output": {
    "type": "object",
    "properties": {
      "job": { "$ref": "#/$defs/Job" },
      "slice": {
        "type": ["object", "null"],
        "description": "A SliceResult (shared definitions), or null."
      }
    },
    "required": ["job", "slice"],
    "additionalProperties": false
  }
}
```
