// The Assistant's settings in a card (ADR-0038; app-socket.md "Settings",
// "Check connection", "Cards"; M1-32): the `SettingsCard` section
// `assistant`, Settings → Assistant as a card. It takes no ID: there is one
// Assistant. Everything it shows is read from the API (`GET /v1/assistant`),
// and only the person's own tap saves (`saveSettings`) or checks
// (`checkAssistantConnection`); nothing goes to the agent. A key is never
// typed here: the card shows only whether each is set, and `Enter in
// Settings` opens Settings → Assistant.

import { useEffect, useState } from 'react';
import {
  ADDRESS_HINT,
  ADDRESS_LINE,
  changeFrom,
  checkRefusal,
  checkView,
  chooseProvider,
  formFrom,
  formProblem,
  keyState,
  keyStatusText,
  OPENAI_COMPATIBLE_LINE,
  PROVIDER_CHOICES,
  usageLine,
  ESTIMATED_LINE,
} from '@refab/client/assistant/settings';
import type { AssistantCheck, AssistantDocument, AssistantForm } from '@refab/client/assistant/settings';
import { userActivationFromPress } from '../core/human-only.ts';
import type { AssistantSaved, PressEventLike } from '../core/human-only.ts';
import { h, layoutProps, testIdOf, useKit } from './kit.ts';
import type { ViewComponent, ViewProps } from './kit.ts';
import { pressable, useTheme } from '../../theme/index.ts';
import { ActionButton, Unavailable, useCardStyles } from './refab-views.ts';

/** The error code a refused call carries (`version_conflict`, `check_running`, …). */
export function errorCodeOf(e: unknown): string | undefined {
  const code = e instanceof Error ? (e as { code?: unknown }).code : undefined;
  return typeof code === 'string' ? code : undefined;
}

/** The one line a check shows: its mark and the server's words, or why it did not run. */
export function CheckLine({ testID, check, refused }: { testID: string; check?: AssistantCheck | null; refused?: string }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  if (refused) return h(P.Text as never, { testID, style: styles.error, accessibilityLiveRegion: 'polite' }, checkRefusal(refused));
  if (!check) return null;
  const view = checkView(check);
  return h(
    P.View as never,
    { testID, style: { flexDirection: 'row', alignItems: 'center', gap: 8 }, accessibilityLiveRegion: 'polite' },
    h(P.View as never, { accessible: false, style: { width: 8, height: 8, borderRadius: 4, backgroundColor: view.tone === 'ok' ? color.ready : color.needsYou } }),
    h(P.Text as never, { style: { ...styles.text, flex: 1 } }, `${view.label}. ${view.message}`),
  );
}

type Run = { phase: 'idle' } | { phase: 'busy' } | { phase: 'saved' } | { phase: 'failed'; message: string };

/**
 * `SettingsCard` (`assistant`): the provider, the address (OpenAI-compatible),
 * the model, the monthly limit and this month's use, how long the chat is
 * kept, whether each key is set, the last check, `Check connection` (not
 * when Off), `Enter in Settings` and `Save` (only once something changed).
 */
export const AssistantSettingsView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const [doc, setDoc] = useState<AssistantDocument | undefined>(undefined);
  const [loadError, setLoadError] = useState<string | undefined>(undefined);
  const [form, setForm] = useState<AssistantForm | undefined>(undefined);
  const [run, setRun] = useState<Run>({ phase: 'idle' });
  const [check, setCheck] = useState<{ check?: AssistantCheck | null; refused?: string }>({});
  const [round, setRound] = useState(0);
  const api = humanOnly?.api.assistant;
  useEffect(() => {
    if (!api) return undefined;
    let live = true;
    api.getAssistant().then(
      d => {
        if (!live) return;
        setDoc(d);
        setForm(formFrom(d.settings));
        setCheck({ check: d.check });
      },
      () => live && setLoadError('Could not load this from Refab.'),
    );
    return () => {
      live = false;
    };
  }, [api, round]);
  if (!humanOnly || !api) return h(Unavailable as never, { node, props, what: "The Assistant's settings" });
  const gate = humanOnly;
  const base = testIdOf(node);
  const title = h(P.Text as never, { key: 'title', style: styles.title, role: 'header' }, 'Assistant');
  if (!doc || !form) {
    return h(P.View as never, layoutProps(node, props, styles.card), title, loadError ? h(P.Text as never, { style: styles.error }, loadError) : null);
  }
  const busy = run.phase === 'busy';
  const change = changeFrom(doc.settings, form);
  const problem = formProblem(form);
  const activate = (event: PressEventLike): ReturnType<typeof userActivationFromPress> | undefined => {
    if (busy) return undefined;
    try {
      return userActivationFromPress(event);
    } catch {
      setRun({ phase: 'failed', message: 'Tap the button to do this.' });
      return undefined;
    }
  };
  const save = (event: PressEventLike): void => {
    const activation = activate(event);
    if (!activation || !change) return;
    setRun({ phase: 'busy' });
    gate.run('saveSettings', { patch: { section: 'assistant', change } }, activation).then(
      result => {
        const saved = result as AssistantSaved;
        setDoc(saved.document);
        setForm(formFrom(saved.document.settings));
        setCheck(saved.check || saved.checkRefused ? { check: saved.check, refused: saved.checkRefused } : { check: saved.document.check });
        setRun({ phase: 'saved' });
      },
      (e: unknown) => {
        if (errorCodeOf(e) === 'version_conflict') {
          setRun({ phase: 'failed', message: 'The settings changed since. Check them and save again.' });
          setRound(r => r + 1);
          return;
        }
        setRun({ phase: 'failed', message: errorCodeOf(e) && e instanceof Error && e.message ? e.message : 'That did not go through. Try again.' });
      },
    );
  };
  const runCheck = (event: PressEventLike): void => {
    const activation = activate(event);
    if (!activation) return;
    setRun({ phase: 'busy' });
    gate.run('checkAssistantConnection', {}, activation).then(
      result => {
        setCheck({ check: result as AssistantCheck });
        setRun({ phase: 'idle' });
      },
      (e: unknown) => {
        setCheck({ refused: errorCodeOf(e) ?? 'unknown' });
        setRun({ phase: 'idle' });
      },
    );
  };
  const field = (key: string, label: string, value: string, onChange: (t: string) => void, extra: Record<string, unknown> = {}): unknown =>
    h(
      P.View as never,
      { key, style: { gap: 4 } },
      h(P.Text as never, { style: styles.label }, label),
      h(P.TextInput as never, { testID: `${base}:${key}`, accessibilityLabel: label, value, onChangeText: onChange, style: styles.input, autoCapitalize: 'none', autoCorrect: false, ...extra }),
    );
  const key = keyState(doc, form);
  const enterKey = api.openAssistantSettings ? (): void => api.openAssistantSettings?.() : undefined;
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    title,
    h(
      P.View as never,
      { key: 'provider', testID: `${base}:provider`, role: 'radiogroup', accessibilityLabel: 'Model provider', style: { gap: 6 } },
      PROVIDER_CHOICES.map(c =>
        h(
          P.Pressable as never,
          {
            key: c.provider,
            testID: `${base}:provider:${c.provider}`,
            role: 'radio',
            accessibilityLabel: c.label,
            accessibilityState: { checked: form.provider === c.provider },
            style: pressable(form.provider === c.provider ? styles.optionOn : styles.option),
            onPress: () => setForm(f => (f ? chooseProvider(f, c.provider) : f)),
          },
          h(P.Text as never, { style: styles.text }, c.label),
          h(P.Text as never, { style: styles.detail }, c.line),
        ),
      ),
    ),
    form.provider === 'openai_compatible' ? h(P.Text as never, { key: 'oc-line', style: styles.detail }, OPENAI_COMPATIBLE_LINE) : null,
    form.provider === 'openai_compatible'
      ? ([
          field('address', 'Address', form.baseUrl, t => setForm(f => (f ? { ...f, baseUrl: t } : f)), { placeholder: ADDRESS_HINT, keyboardType: 'url', maxLength: 2048 }),
          h(P.Text as never, { key: 'address-line', style: styles.detail }, ADDRESS_LINE),
        ] as never)
      : null,
    form.provider !== 'none' ? field('model', 'Model', form.model, t => setForm(f => (f ? { ...f, model: t } : f)), { maxLength: 128 }) : null,
    form.provider !== 'none'
      ? h(
          P.View as never,
          { key: 'key', testID: `${base}:key`, style: { ...styles.row, alignItems: 'center' } },
          h(P.Text as never, { style: { ...styles.text, flex: 1 } }, `Key: ${keyStatusText(key)}`),
          enterKey ? h(ActionButton as never, { testID: `${base}:enter-key`, label: 'Enter in Settings', tone: 'secondary', onPress: () => enterKey() }) : null,
        )
      : null,
    field('cap', 'Monthly limit (tokens)', form.cap, t => setForm(f => (f ? { ...f, cap: t } : f)), { keyboardType: 'numeric', maxLength: 13 }),
    h(P.Text as never, { key: 'usage', testID: `${base}:usage`, style: styles.detail }, usageLine(doc.usage)),
    doc.usage.estimated ? h(P.Text as never, { key: 'estimated', style: styles.detail }, ESTIMATED_LINE) : null,
    field('retention', 'Keep chat for (days)', form.retention, t => setForm(f => (f ? { ...f, retention: t } : f)), { keyboardType: 'numeric', maxLength: 4 }),
    h(CheckLine as never, { key: 'check', testID: `${base}:check`, check: check.check, refused: check.refused }),
    problem && form.provider !== doc.settings.provider ? h(P.Text as never, { key: 'problem', style: styles.detail }, problem) : null,
    h(
      P.View as never,
      { key: 'buttons', style: { ...styles.row, justifyContent: 'flex-end' } },
      doc.settings.provider !== 'none'
        ? h(ActionButton as never, { testID: `${base}:check-connection`, label: 'Check connection', tone: 'secondary', disabled: busy, onPress: runCheck })
        : null,
      change ? h(ActionButton as never, { testID: `${base}:save`, label: 'Save', tone: 'primary', disabled: busy, onPress: save }) : null,
    ),
    run.phase === 'saved' ? h(P.Text as never, { key: 'saved', testID: `${base}:saved`, style: styles.detail, accessibilityLiveRegion: 'polite' }, 'Saved.') : null,
    run.phase === 'failed' ? h(P.Text as never, { key: 'failed', style: styles.error, accessibilityLiveRegion: 'polite' }, run.message) : null,
  );
};
