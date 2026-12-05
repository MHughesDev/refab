// Connecting another app (desktop-app.md, "Connecting another app"; ADR-0038,
// ADR-0059; W-10): the one block to paste for an MCP client on this PC, shown
// once with its new token. Tray-only, like the whole page. `{exe}` and
// `{port}` come from the tray (`install_info`: the server's path and port),
// never from an agent. `Copy` goes through Rust (`copy_secret_text`): out of
// clipboard history and cloud clipboard, and cleared after 60 s. Nothing here
// writes a file or logs.

import { useState } from "react";
import { errorMessage } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

/** The stdio launcher's default address (mcp-tools.md, "Transports"). */
export const DEFAULT_PORT = 47100;

/** The words around the block. */
export const CONNECT_WORDS = {
  button: "Connect another app",
  name: "Another app",
  once: "Copy this now. It is shown once.",
  done: "Done",
  footer: "Only works on this PC. The app keeps this token in its own settings; revoke it here if you stop using the app.",
} as const;

export interface BlockValues {
  exe: string;
  port: number;
  token: string;
}

/** The block, exactly as desktop-app.md's template, filled in. */
export function connectBlock({ exe, port, token }: BlockValues): string {
  const listen = `127.0.0.1:${port}`;
  const otherPort = port !== DEFAULT_PORT;
  const command = `claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN=${token}${otherPort ? ` --env REFAB_LISTEN_ADDR=${listen}` : ""} refab -- "${exe}" mcp`;
  const env = otherPort
    ? `{"REFAB_AGENT_TOKEN": ${JSON.stringify(token)}, "REFAB_LISTEN_ADDR": ${JSON.stringify(listen)}}`
    : `{"REFAB_AGENT_TOKEN": ${JSON.stringify(token)}}`;
  return [
    "Claude Code: run this in a terminal.",
    command,
    "",
    'Any other MCP client: add this under "mcpServers" in its settings.',
    "{",
    '  "mcpServers": {',
    '    "refab": {',
    `      "command": ${JSON.stringify(exe)},`,
    '      "args": ["mcp"],',
    `      "env": ${env}`,
    "    }",
    "  }",
    "}",
  ].join("\n");
}

/** The block with its `Copy`, the once line, the footer and `Done`. */
export function ConnectBlock({ values, onDone }: { values: BlockValues; onDone: () => void }) {
  const tray = useApi();
  const [note, setNote] = useState<string | null>(null);
  const text = connectBlock(values);
  const copy = async () => {
    setNote(null);
    try {
      await tray.copySecretText(text);
      setNote("Copied. It is cleared from the clipboard in 60 s.");
    } catch (e) {
      setNote(errorMessage(e));
    }
  };
  return (
    <div className="stack token" role="alert" aria-label={CONNECT_WORDS.button}>
      <p>
        <strong>{CONNECT_WORDS.once}</strong>
      </p>
      <div className="row">
        <button type="button" className="outlined" onClick={onPress(() => void copy())}>
          Copy
        </button>
        {note && <span className="note">{note}</span>}
      </div>
      <pre className="log" aria-label="Paste this">
        {text}
      </pre>
      <p className="muted small">{CONNECT_WORDS.footer}</p>
      <button type="button" onClick={onDone}>
        {CONNECT_WORDS.done}
      </button>
    </div>
  );
}
