// The quit question (desktop-app.md, "Window and tray"): Rust asks it when
// the person quits, or closes the window with `Keep running` off, while a
// printer is active. `Keep running` closes the question; `Quit anyway` is
// the person's own click and goes to Rust with its press.

import { useEffect, useState } from "react";
import { errorMessage, type QuitQuestion } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { Panel, Result } from "../ui";

export function QuitDialog() {
  const api = useApi();
  const [question, setQuestion] = useState<QuitQuestion | null>(null);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    let stop: (() => void) | null = null;
    let gone = false;
    api.onConfirmQuit((q) => {
      setResult(null);
      setQuestion(q);
    }).then(
      (unlisten) => {
        if (gone) unlisten();
        else stop = unlisten;
      },
      () => {},
    );
    return () => {
      gone = true;
      stop?.();
    };
  }, [api]);
  if (!question) return null;
  const quit = () => {
    api.quitApp().catch((e: unknown) => setResult({ ok: false, text: errorMessage(e) }));
  };
  return (
    <Panel title={question.title} onClose={() => setQuestion(null)}>
      <p>{question.body}</p>
      <Result result={result} />
      <div className="panel-actions">
        <button type="button" className="primary" onClick={() => setQuestion(null)}>
          Keep running
        </button>
        <button type="button" className="danger" onClick={onPress(quit)}>
          Quit anyway
        </button>
      </div>
    </Panel>
  );
}
