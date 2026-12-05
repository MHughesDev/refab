// Settings → Assistant (ADR-0038; app-ui.md "Settings → Assistant"): which
// model the Assistant uses, its key, its limits. A person's screen from top
// to bottom: the provider choice, the address and the model, the key in a
// secure field, Check connection, the monthly limit with this month's use,
// how long the chat is kept, and Save.
//
// Nothing here goes to the Assistant or the app socket. Choosing a provider
// or typing sends nothing: `Save` sends one change by the person, only from
// its own press (rule 6). A typed key lives only in its secure field until
// `Save key` sends it, once, to the PC's secret store; the field then
// empties, and the screen only ever learns whether a key is set (rule 5).
// The rules and words are @refab/client's, shared with the Windows app.
//
// W-11 (ADR-0060 item 8): the key comes first, alone, with the last check
// beside it; `Save key` sends the key and then runs Check connection at
// once, in the same tap. Everything else is under `Advanced`, closed by
// default (open when the provider is not Anthropic). Without a key the top
// says, calmly and not as an error, `Use Claude on this PC, or add a key`.

import { useCallback, useEffect, useRef, useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import {
  ADDRESS_CHANGED,
  ADDRESS_HINT,
  ADDRESS_LINE,
  addressRefusal,
  changeFrom,
  changesTarget,
  checkRefusal,
  checkView,
  chooseProvider,
  ESTIMATED_LINE,
  formFrom,
  formProblem,
  KEY_OPTIONAL_LINE,
  keyNameFor,
  keyOrigin,
  keyState,
  keyStatusText,
  OPENAI_COMPATIBLE_LINE,
  PROVIDER_CHOICES,
  SAVE_ADDRESS_FIRST,
  usageLine,
} from '@refab/client/assistant/settings';
import type { AssistantCheck, AssistantDocument, AssistantForm, CheckView } from '@refab/client/assistant/settings';
import { RefabApiError } from '../api/client.ts';
import type { RefabClient } from '../api/client.ts';
import { pressable, SPACE, useTheme } from '../theme/index.ts';
import { Button, GroupLabel, h, Mark, Screen, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

type Phase = 'idle' | 'busy' | 'done' | 'failed';

/** True only for a real press (rule 6): a call without the press's event does nothing. */
function pressed(event: PressEvent | undefined): boolean {
  try {
    userActivationFromPress(event as never);
    return true;
  } catch {
    return false;
  }
}

const TEXT_FIELD = { autoCorrect: false, autoCapitalize: 'none', autoComplete: 'off', importantForAutofill: 'no', spellCheck: false } as const;

/** Why a save was refused, in plain words. */
function saveRefusal(e: unknown): { address?: string; text: string } {
  if (e instanceof RefabApiError && e.code === 'invalid_value') {
    const detail = e.details.detail as { reason?: string } | undefined;
    switch (e.details.key) {
      case 'assistant.base_url':
        return { address: addressRefusal(detail?.reason), text: 'The address was not saved.' };
      case 'assistant.model':
        return { text: "That model name can't be used with this provider." };
      case 'assistant.monthly_cap_tokens':
        return { text: 'The monthly limit is 1 to 1 000 000 000 000 tokens.' };
      case 'assistant.retention_days':
        return { text: 'Keep chat for 1 to 3650 days.' };
      default:
        return { text: 'That change was refused. Nothing changed.' };
    }
  }
  if (e instanceof RefabApiError) return { text: 'That did not go through. Nothing changed.' };
  return { text: e instanceof Error ? e.message : 'That did not go through.' };
}

function CheckResult({ view }: { view: CheckView }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    { testID: 'assistant:check:result', style: { gap: 2 }, accessibilityLiveRegion: 'polite' },
    h(
      P.View as never,
      { style: s.inline },
      h(Mark, { mark: view.tone === 'ok' ? 'ready' : 'needs_you' }),
      h(P.Text as never, { testID: 'assistant:check:label', style: s.strong }, view.label),
    ),
    h(P.Text as never, { testID: 'assistant:check:message', style: s.secondary }, view.message),
  );
}

/** The calm no-key state's words (W-11; app-ui.md, "Settings → Assistant"). */
export const NO_KEY_WORDS = {
  title: 'Use Claude on this PC, or add a key',
  line: 'Claude Code and Claude Desktop on your PC already use Refab. Or add an Anthropic API key here to chat in Refab.',
} as const;

export function AssistantSettingsScreen({ client, onBack }: { client: RefabClient; onBack: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const [doc, setDoc] = useState<AssistantDocument | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [form, setForm] = useState<AssistantForm | null>(null);
  const [save, setSave] = useState<{ phase: Phase; text?: string }>({ phase: 'idle' });
  const [addressError, setAddressError] = useState<string | undefined>();
  const [check, setCheck] = useState<{ phase: Phase; view?: CheckView; text?: string }>({ phase: 'idle' });
  const [models, setModels] = useState<{ phase: Phase; list: string[]; text?: string }>({ phase: 'idle', list: [] });
  const [key, setKey] = useState<{ editing: boolean; phase: Phase; text?: string }>({ editing: false, phase: 'idle' });
  // `Advanced` (W-11): closed by default, open when the provider is not Anthropic.
  const [advanced, setAdvanced] = useState<boolean | null>(null);
  // The typed key: only in this state and the secure field, until Save key.
  const [typedKey, setTypedKey] = useState('');
  const live = useRef(true);
  useEffect(
    () => () => {
      live.current = false;
    },
    [],
  );

  const showCheck = (c: AssistantCheck | null): void => setCheck(c ? { phase: 'done', view: checkView(c) } : { phase: 'idle' });

  const load = useCallback(
    (keepForm: boolean): Promise<AssistantDocument | undefined> =>
      client.getAssistant().then(
        d => {
          if (!live.current) return undefined;
          setDoc(d);
          setLoadFailed(false);
          if (!keepForm) setForm(formFrom(d.settings));
          return d;
        },
        () => {
          if (live.current) setLoadFailed(true);
          return undefined;
        },
      ),
    [client],
  );

  useEffect(() => {
    void load(false).then(d => {
      if (d) showCheck(d.check);
    });
  }, [load]);

  const runCheck = (): void => {
    setCheck({ phase: 'busy', text: 'Checking…' });
    client.checkAssistantConnection().then(
      c => live.current && setCheck({ phase: 'done', view: checkView(c) }),
      (e: unknown) => live.current && setCheck({ phase: 'failed', text: e instanceof RefabApiError ? checkRefusal(e.code) : e instanceof Error ? e.message : checkRefusal('') }),
    );
  };

  if (!doc || !form) {
    return h(
      Screen,
      { testID: 'assistant-settings', title: 'Assistant', onBack },
      h(P.Text as never, { testID: 'assistant:loading', style: s.muted }, loadFailed ? "Couldn't read the Assistant's settings from your PC." : 'Reading the settings…'),
      loadFailed ? h(Button, { testID: 'assistant:reload', label: 'Try again', tone: 'secondary', onPress: () => void load(false) }) : null,
    );
  }

  const saved = doc.settings;
  const advancedOpen = advanced ?? saved.provider !== 'anthropic';
  const noKey = saved.provider === 'anthropic' && doc.keys.model_api_key?.set !== true;
  const change = changeFrom(saved, form);
  const problem = formProblem(form);
  const openai = form.provider === 'openai_compatible';
  const off = form.provider === 'none';
  const keyName = keyNameFor(form.provider);
  const state = keyState(doc, form);
  const origin = openai ? keyOrigin(saved, form) : null;
  const keyWaits = openai && origin === null;
  const keyIsStored = state.kind === 'set' || state.kind === 'enter_again';
  // The list of models is the saved address's (`GET /v1/assistant/models`).
  const modelsWait = !(saved.provider === 'openai_compatible' && saved.base_url !== null && form.baseUrl.trim() === saved.base_url);
  const edit = (patch: Partial<AssistantForm>): void => {
    setForm({ ...form, ...patch });
    setSave({ phase: 'idle' });
  };

  const onSave = (event: PressEvent): void => {
    if (!pressed(event) || !change) return;
    setSave({ phase: 'busy', text: 'Saving…' });
    setAddressError(undefined);
    client.changeAssistantSettings(change).then(
      d => {
        if (!live.current) return;
        setDoc(d);
        setForm(formFrom(d.settings));
        setModels({ phase: 'idle', list: [] });
        setSave({ phase: 'done', text: 'Saved.' });
        if (changesTarget(change) && d.settings.provider !== 'none') runCheck();
        else showCheck(d.check);
      },
      (e: unknown) => {
        if (!live.current) return;
        if (e instanceof RefabApiError && e.code === 'version_conflict') {
          void load(false).then(d => d && showCheck(d.check));
          setSave({ phase: 'failed', text: 'The settings changed somewhere else. These are the values now.' });
          return;
        }
        const why = saveRefusal(e);
        setAddressError(why.address);
        setSave({ phase: 'failed', text: why.text });
      },
    );
  };

  const onChooseModel = (): void => {
    setModels({ phase: 'busy', list: [], text: 'Asking the address…' });
    client.listAssistantModels().then(
      list =>
        live.current &&
        setModels(list.length > 0 ? { phase: 'done', list } : { phase: 'done', list: [], text: "This address lists no models. Type the model's name." }),
      (e: unknown) =>
        live.current &&
        setModels({ phase: 'failed', list: [], text: e instanceof RefabApiError && e.code === 'model_unreachable' ? `Can't reach the address. ${e.message}` : "Couldn't list the models. Type the model's name." }),
    );
  };

  const onSaveKey = (event: PressEvent): void => {
    if (!pressed(event) || !keyName) return;
    const value = typedKey.trim();
    // The field empties at once: the key is never shown again.
    setTypedKey('');
    if (value === '') return;
    if (keyName === 'openai-compatible-api-key' && origin === null) {
      setKey({ editing: false, phase: 'failed', text: SAVE_ADDRESS_FIRST });
      return;
    }
    setKey({ editing: false, phase: 'busy', text: 'Saving the key…' });
    client.putModelKey(keyName, value, origin ?? undefined).then(
      () => {
        if (!live.current) return;
        setKey({ editing: false, phase: 'done', text: 'Saved on your PC.' });
        void load(true);
        // W-11: the same tap checks the connection at once, on the saved settings.
        if (saved.provider !== 'none' && saved.provider === form.provider) runCheck();
      },
      (e: unknown) => {
        if (!live.current) return;
        if (e instanceof RefabApiError && (e.code === 'origin_changed' || e.code === 'no_base_url')) {
          setKey({ editing: false, phase: 'failed', text: ADDRESS_CHANGED });
          void load(false);
          return;
        }
        setKey({ editing: false, phase: 'failed', text: 'That did not go through. Try again.' });
      },
    );
  };

  const onRemoveKey = (event: PressEvent): void => {
    if (!pressed(event) || !keyName) return;
    setTypedKey('');
    setKey({ editing: false, phase: 'busy', text: 'Removing the key…' });
    client.removeModelKey(keyName).then(
      () => {
        if (!live.current) return;
        setKey({ editing: false, phase: 'done', text: 'Removed.' });
        void load(true);
      },
      () => live.current && setKey({ editing: false, phase: 'failed', text: 'That did not go through. Try again.' }),
    );
  };

  const field = (testID: string, label: string, value: string, onChangeText: (v: string) => void, extra: Record<string, unknown> = {}): ReturnType<typeof h> =>
    h(P.TextInput as never, {
      testID,
      accessibilityLabel: label,
      value,
      onChangeText,
      placeholderTextColor: color.muted,
      ...TEXT_FIELD,
      ...extra,
      style: s.input,
    });


  // 4. The key, first (W-11); opens for typing when none is set.
  const keySection =
    off || !keyName
      ? null
      : h(
          P.View as never,
          { testID: 'assistant:key', style: { gap: SPACE.s } },
          h(
            P.View as never,
            { style: s.inline },
            h(GroupLabel, { text: 'API key' }),
            openai ? h(P.Text as never, { testID: 'assistant:key:optional', style: { ...s.meta, marginTop: SPACE.s } }, 'Optional') : null,
          ),
          openai ? h(P.Text as never, { style: s.secondary }, KEY_OPTIONAL_LINE) : null,
          h(P.Text as never, { testID: 'assistant:key:status', style: s.strong }, keyStatusText(state)),
          key.editing || (noKey && key.phase !== 'busy')
            ? h(
                P.View as never,
                { style: { gap: SPACE.s } },
                h(P.TextInput as never, {
                  testID: 'assistant:key:control',
                  accessibilityLabel: openai ? 'API key for this address' : 'Anthropic API key',
                  value: typedKey,
                  onChangeText: setTypedKey,
                  secureTextEntry: true,
                  ...TEXT_FIELD,
                  textContentType: 'password',
                  style: s.input,
                }),
                h(Button, {
                  testID: 'assistant:key:save',
                  label: 'Save key',
                  tone: 'primary',
                  compact: true,
                  disabled: typedKey.trim().length === 0,
                  onPress: onSaveKey,
                }),
              )
            : h(
                P.View as never,
                { style: { ...s.inline, flexWrap: 'wrap' } },
                h(Button, {
                  testID: 'assistant:key:enter',
                  label: state.kind === 'set' ? 'Replace' : 'Enter key',
                  tone: 'secondary',
                  compact: true,
                  disabled: keyWaits || key.phase === 'busy',
                  onPress: () => {
                    setTypedKey('');
                    setKey({ editing: true, phase: 'idle' });
                  },
                }),
                keyIsStored ? h(Button, { testID: 'assistant:key:remove', label: 'Remove', tone: 'secondary', compact: true, disabled: key.phase === 'busy', onPress: onRemoveKey }) : null,
              ),
          keyWaits ? h(P.Text as never, { testID: 'assistant:key:wait', style: s.secondary }, SAVE_ADDRESS_FIRST) : null,
          key.text ? h(P.Text as never, { testID: 'assistant:key:result', style: key.phase === 'failed' ? s.error : s.secondary, accessibilityLiveRegion: 'polite' }, key.text) : null,
        );

  // `Advanced` (W-11): 1–3 and 5–7.
  const advancedBody = h(
    P.View as never,
    { testID: 'assistant:advanced:body', style: { gap: SPACE.m } },
    // 1. The provider.

    h(GroupLabel, { text: 'Model provider' }),
    h(
      P.View as never,
      { role: 'radiogroup', accessibilityLabel: 'Model provider', style: { gap: SPACE.s } },
      PROVIDER_CHOICES.map(choice =>
        h(
          P.Pressable as never,
          {
            key: choice.provider,
            testID: `assistant:provider:${choice.provider}`,
            role: 'radio',
            accessibilityLabel: `${choice.label}. ${choice.line}`,
            accessibilityState: { checked: form.provider === choice.provider },
            style: pressable({ ...(form.provider === choice.provider ? s.optionOn : s.option), paddingVertical: SPACE.s }),
            onPress: () => {
              setForm(chooseProvider(form, choice.provider));
              setSave({ phase: 'idle' });
              setModels({ phase: 'idle', list: [] });
            },
          },
          h(P.Text as never, { style: s.strong }, choice.label),
          h(P.Text as never, { style: s.secondary }, choice.line),
        ),
      ),
    ),
    openai ? h(P.Text as never, { testID: 'assistant:provider:note', style: s.secondary }, OPENAI_COMPATIBLE_LINE) : null,

    // 2. The address.
    openai
      ? h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(GroupLabel, { text: 'Address' }),
          field('assistant:address', 'Address', form.baseUrl, v => {
            edit({ baseUrl: v });
            setAddressError(undefined);
          }, { placeholder: ADDRESS_HINT, keyboardType: 'url' }),
          h(P.Text as never, { style: s.secondary }, ADDRESS_LINE),
          addressError ? h(P.Text as never, { testID: 'assistant:address:error', style: s.error, accessibilityLiveRegion: 'polite' }, addressError) : null,
        )
      : null,

    // 3. The model.
    off
      ? null
      : h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(GroupLabel, { text: 'Model' }),
          field('assistant:model', 'Model', form.model, v => edit({ model: v })),
          openai
            ? h(Button, {
                testID: 'assistant:model:choose',
                label: 'Choose…',
                tone: 'secondary',
                compact: true,
                disabled: modelsWait || models.phase === 'busy',
                onPress: onChooseModel,
              })
            : null,
          models.text ? h(P.Text as never, { testID: 'assistant:model:note', style: models.phase === 'failed' ? s.error : s.secondary }, models.text) : null,
          models.list.length > 0
            ? h(
                P.View as never,
                { testID: 'assistant:model:list', role: 'radiogroup', accessibilityLabel: 'Models this address offers', style: { gap: SPACE.s } },
                models.list.map((id, i) =>
                  h(
                    P.Pressable as never,
                    {
                      key: id,
                      testID: `assistant:model:pick:${i}`,
                      role: 'radio',
                      accessibilityLabel: id,
                      accessibilityState: { checked: form.model === id },
                      style: pressable(form.model === id ? s.optionOn : s.option),
                      onPress: () => edit({ model: id }),
                    },
                    h(P.Text as never, { style: s.body }, id),
                  ),
                ),
              )
            : null,
        ),

    // 5. Check connection, on the saved settings.
    off
      ? null
      : h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(Button, {
            testID: 'assistant:check',
            label: 'Check connection',
            tone: 'secondary',
            disabled: saved.provider === 'none' || check.phase === 'busy',
            onPress: event => {
              if (pressed(event)) runCheck();
            },
          }),
        ),

    // 6. The monthly limit and this month's use.
    h(GroupLabel, { text: 'Monthly limit' }),
    field('assistant:cap', 'Monthly limit in tokens', form.cap, v => edit({ cap: v }), { keyboardType: 'number-pad' }),
    h(P.Text as never, { testID: 'assistant:usage', style: s.secondary }, usageLine(doc.usage)),
    doc.usage.estimated ? h(P.Text as never, { testID: 'assistant:usage:estimated', style: s.secondary }, ESTIMATED_LINE) : null,

    // 7. How long the chat is kept.
    h(GroupLabel, { text: 'Keep chat for' }),
    h(
      P.View as never,
      { style: s.inline },
      h(P.View as never, { style: { flex: 1 } }, field('assistant:retention', 'Keep chat for, in days', form.retention, v => edit({ retention: v }), { keyboardType: 'number-pad' })),
      h(P.Text as never, { style: s.body }, 'days'),
    ),
  );

  return h(
    Screen,
    {
      testID: 'assistant-settings',
      title: 'Assistant',
      onBack,
      footer: h(
        P.View as never,
        { style: { gap: SPACE.s } },
        save.text
          ? h(P.Text as never, { testID: 'assistant:save:status', style: save.phase === 'failed' ? s.error : s.secondary, accessibilityLiveRegion: 'polite' }, save.text)
          : null,
        problem ? h(P.Text as never, { testID: 'assistant:problem', style: s.secondary }, problem) : null,
        advancedOpen ? h(Button, { testID: 'assistant:save', label: 'Save', tone: 'primary', disabled: change === null || save.phase === 'busy', onPress: onSave }) : null,
      ),
    },
    noKey
      ? h(
          P.View as never,
          { testID: 'assistant:no-key', style: { gap: SPACE.xs } },
          h(P.Text as never, { testID: 'assistant:no-key:title', style: s.strong }, NO_KEY_WORDS.title),
          h(P.Text as never, { style: s.secondary }, NO_KEY_WORDS.line),
        )
      : null,
    keySection,
    check.view && check.phase === 'done' ? h(CheckResult, { view: check.view }) : null,
    check.text && check.phase !== 'done'
      ? h(P.Text as never, { testID: 'assistant:check:message', style: check.phase === 'failed' ? s.error : s.secondary, accessibilityLiveRegion: 'polite' }, check.text)
      : null,
    h(
      P.Pressable as never,
      {
        testID: 'assistant:advanced',
        role: 'button',
        accessibilityLabel: 'Advanced',
        accessibilityState: { expanded: advancedOpen },
        style: pressable({ minHeight: 44, justifyContent: 'center', paddingVertical: SPACE.s }),
        onPress: () => setAdvanced(!advancedOpen),
      },
      h(P.Text as never, { style: s.strong }, advancedOpen ? 'Advanced ▾' : 'Advanced ▸'),
    ),
    advancedOpen ? advancedBody : null,
  );
}
