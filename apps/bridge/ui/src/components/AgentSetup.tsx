// Set-up for agents on the PC (desktop-app.md; ADR-0038; W-04): for a
// grant, ready-made text for Claude Code, Claude Desktop and any other MCP
// client. Tray-only, like the whole page. The values come from the tray
// (`install_info`: the server's path and port), never from an agent; the
// token is in the text only when it was just made (`Create`, `New token`),
// and `<your token>` takes its place afterwards. `Copy` goes through Rust
// (`copy_secret_text`): out of clipboard history and cloud clipboard, and
// cleared after 60 s. Nothing here writes a file or logs.

import { useState } from "react";
import { errorMessage, type InstallInfo } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

/** The token's place once it was shown. */
export const TOKEN_PLACEHOLDER = "<your token>";
/** The stdio launcher's default address (mcp-tools.md, "Transports"). */
export const DEFAULT_PORT = 47100;

export interface SetupValues {
  exe: string;
  port: number;
  /** The grant's token, or `null` once it was shown. */
  token: string | null;
}

export interface SetupTexts {
  claudeCode: string;
  claudeCodeHttp: string;
  claudeDesktop: string;
  otherStdio: string;
  otherHttp: string;
}

/** Each tab's text, exactly as desktop-app.md's templates, filled in. */
export function setupTexts({ exe, port, token }: SetupValues): SetupTexts {
  const t = token ?? TOKEN_PLACEHOLDER;
  const url = `http://127.0.0.1:${port}/v1/mcp`;
  const otherPort = port !== DEFAULT_PORT;
  const listen = `127.0.0.1:${port}`;
  const claudeCode = `claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN=${t}${otherPort ? ` --env REFAB_LISTEN_ADDR=${listen}` : ""} refab -- "${exe}" mcp`;
  const claudeCodeHttp = `claude mcp add --scope user --transport http refab ${url} --header "Authorization: Bearer ${t}"`;
  const env = otherPort
    ? `{"REFAB_AGENT_TOKEN": ${JSON.stringify(t)}, "REFAB_LISTEN_ADDR": ${JSON.stringify(listen)}}`
    : `{"REFAB_AGENT_TOKEN": ${JSON.stringify(t)}}`;
  const claudeDesktop = [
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
  const otherStdio = [
    `Command: ${exe}`,
    "Arguments: mcp",
    `Environment: REFAB_AGENT_TOKEN=${t}${otherPort ? `\nEnvironment: REFAB_LISTEN_ADDR=${listen}` : ""}`,
  ].join("\n");
  const otherHttp = [`URL: ${url}`, `Header: Authorization: Bearer ${t}`].join("\n");
  return { claudeCode, claudeCodeHttp, claudeDesktop, otherStdio, otherHttp };
}

const TABS = [
  { id: "code", label: "Claude Code" },
  { id: "desktop", label: "Claude Desktop" },
  { id: "other", label: "Other MCP client" },
] as const;

function Block({ label, text }: { label: string; text: string }) {
  const tray = useApi();
  const [note, setNote] = useState<string | null>(null);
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
    <div className="stack">
      <div className="row">
        <strong>{label}</strong>
        <button type="button" className="outlined" onClick={onPress(() => void copy())}>
          Copy
        </button>
        {note && <span className="note">{note}</span>}
      </div>
      <pre className="log" aria-label={label}>
        {text}
      </pre>
    </div>
  );
}

/** One grant's set-up tabs. `onNewToken` is the grant's own `New token`. */
export function AgentSetup({ info, token, onNewToken }: { info: InstallInfo; token: string | null; onNewToken: () => void }) {
  const [tab, setTab] = useState<(typeof TABS)[number]["id"]>("code");
  const texts = setupTexts({ exe: info.exe, port: info.port, token });
  return (
    <div className="stack" aria-label="Set up an agent">
      <div className="segmented" role="tablist">
        {TABS.map((t) => (
          <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} className={tab === t.id ? "on" : undefined} onClick={() => setTab(t.id)}>
            {t.label}
          </button>
        ))}
      </div>
      {token === null && (
        <p className="note">
          The token was shown once. Make a new token to fill it in.{" "}
          <button type="button" className="link" onClick={onPress(onNewToken)}>
            New token
          </button>
        </p>
      )}
      {tab === "code" && (
        <>
          <p className="muted">Run this in a terminal.</p>
          <Block label="Command (stdio)" text={texts.claudeCode} />
          <Block label="Or over HTTP" text={texts.claudeCodeHttp} />
        </>
      )}
      {tab === "desktop" && (
        <>
          <p className="muted">Add this to %APPDATA%\Claude\claude_desktop_config.json under "mcpServers", then restart Claude Desktop.</p>
          <Block label="claude_desktop_config.json" text={texts.claudeDesktop} />
        </>
      )}
      {tab === "other" && (
        <>
          <Block label="Command (stdio)" text={texts.otherStdio} />
          <Block label="HTTP (Streamable HTTP)" text={texts.otherHttp} />
          <p className="muted">Only works on this PC.</p>
        </>
      )}
      <p className="muted small">
        The client keeps this token in its own settings. Anyone who can read them can use this grant. Revoke it here if you stop using the client.
      </p>
    </div>
  );
}
