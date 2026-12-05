// `Add to Claude Desktop` (desktop-app.md, "Add to Claude Desktop"; ADR-0038;
// W-07): one press makes a Claude Desktop extension (`.mcpb`) and its grant.
// Rust opens the save dialog, writes a file that holds no token (Claude
// Desktop asks for it in its own secure field) and then makes the grant.
// The token comes back once, for the same token box as `Create`. Nothing
// here sends a token anywhere: the command takes none.

import { useState, type FormEvent } from "react";
import { errorMessage, type AddedToClaudeDesktop } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { SCOPES } from "./Grants";

export function AddToClaudeDesktop({ onAdded }: { onAdded: (added: AddedToClaudeDesktop) => void }) {
  const api = useApi();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("Claude Desktop");
  const [scopes, setScopes] = useState<string[]>(["view"]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const toggle = (scope: string, on: boolean) =>
    setScopes((s) => (on ? [...s.filter((x) => x !== scope), scope] : s.filter((x) => x !== scope)));

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setBusy(true);
    api
      .addToClaudeDesktop(name.trim(), scopes, null)
      .then((added) => {
        if (!added) return; // The person cancelled the save dialog: nothing was made.
        setOpen(false);
        setName("Claude Desktop");
        setScopes(["view"]);
        onAdded(added);
      })
      .catch((err: unknown) => setError(errorMessage(err)))
      .finally(() => setBusy(false));
  };

  if (!open) {
    return (
      <button type="button" className="outlined" onClick={() => setOpen(true)}>
        Add to Claude Desktop
      </button>
    );
  }
  return (
    <form className="stack" aria-label="Add to Claude Desktop" onSubmit={onPress(submit)}>
      <p className="note">
        Refab saves a Claude Desktop extension and makes an agent token for it. Claude Desktop asks for the token when you add the
        extension.
      </p>
      <div className="row">
        <label htmlFor="desktop-grant-name">Name</label>
        <input id="desktop-grant-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={80} />
      </div>
      <fieldset className="row">
        <legend>Scopes</legend>
        {SCOPES.map((s) => (
          <label key={s}>
            <input type="checkbox" checked={scopes.includes(s)} onChange={(e) => toggle(s, e.target.checked)} /> {s}
          </label>
        ))}
      </fieldset>
      <div className="row">
        <button type="submit" className="primary" disabled={busy || !name.trim() || scopes.length === 0}>
          Create and save extension…
        </button>
        <button type="button" onClick={() => setOpen(false)}>
          Not now
        </button>
      </div>
      {error && <p className="error">{error}</p>}
    </form>
  );
}
