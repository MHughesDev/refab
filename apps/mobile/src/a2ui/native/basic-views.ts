// React Native views for the 18 components of the A2UI v1.0 basic catalog.
//
// Input views (TextField, CheckBox, ChoicePicker, Slider, DateTimeInput)
// write through their WritableBinding, so the data model and every view
// bound to it update. The accessible element of an input view is its
// control (test ID "<node>:control"); other views are accessible on their
// root element.

import { createContext, useCallback, useContext, useState } from 'react';
import { sanitizeMediaUrl } from '@a2ui/web_core';
import { invokeNodeAction } from '../core/actions.ts';
import {
  asNode,
  asNodes,
  asNumber,
  asString,
  controlProps,
  h,
  hostProps,
  layoutProps,
  testIdOf,
  unwrap,
  useKit,
  validationOf,
  writable,
} from './kit.ts';
import type { ViewComponent, ViewProps } from './kit.ts';
import { renderChild } from './node-view.ts';
import { RADIUS, useTheme } from '../../theme/index.ts';

/** Set by a Modal around its trigger: opens the modal. */
export const ModalTriggerContext = createContext<(() => void) | null>(null);

const JUSTIFY: Record<string, string> = {
  start: 'flex-start',
  center: 'center',
  end: 'flex-end',
  spaceBetween: 'space-between',
  spaceAround: 'space-around',
  spaceEvenly: 'space-evenly',
  stretch: 'flex-start',
};
const ALIGN: Record<string, string> = { start: 'flex-start', center: 'center', end: 'flex-end', stretch: 'stretch' };

/**
 * The basic views' shapes, from the app's one theme (app-ui.md, "Design"):
 * no colour is written here. Outside the app the theme is the light one.
 */
function useBasicStyles() {
  const { styles: s, color } = useTheme();
  return {
    card: s.card,
    label: { ...s.label, marginBottom: 4 },
    caption: s.meta,
    body: s.body,
    error: s.error,
    hint: s.meta,
    input: s.input,
    // A basic Button's label is a child view in the body colour, so the
    // primary one is outlined in the accent rather than filled.
    button: {
      default: s.outlined,
      primary: { ...s.outlined, borderWidth: 2, borderColor: color.accent },
      borderless: { ...s.outlined, borderWidth: 0, backgroundColor: 'transparent' },
    } as Record<string, Record<string, unknown>>,
    row: { ...s.inline, minHeight: 44 },
    modal: { margin: 24, padding: 16, borderRadius: RADIUS.tile, backgroundColor: color.surface },
    tab: { minHeight: 44, justifyContent: 'center', paddingHorizontal: 12 },
    tabActive: { minHeight: 44, justifyContent: 'center', paddingHorizontal: 12, borderBottomWidth: 2, borderColor: color.accent },
    divider: color.hairline,
  };
}

const IMAGE_SIZE: Record<string, Record<string, unknown>> = {
  icon: { width: 24, height: 24 },
  avatar: { width: 40, height: 40, borderRadius: 20 },
  smallFeature: { width: 96, height: 96 },
  mediumFeature: { width: '100%', height: 160 },
  largeFeature: { width: '100%', height: 240 },
  header: { width: '100%', height: 200 },
};
const RESIZE_MODE: Record<string, string> = {
  contain: 'contain',
  cover: 'cover',
  fill: 'stretch',
  none: 'center',
  scaleDown: 'contain',
};

/** Glyphs for common basic-catalog icon names; other names show as text. */
const ICON_GLYPHS: Record<string, string> = {
  check: '✓',
  close: '✕',
  add: '+',
  remove: '−',
  star: '★',
  starOff: '☆',
  error: '⚠',
  warning: '⚠',
  info: 'ℹ',
  help: '?',
  search: '⌕',
  settings: '⚙',
  home: '⌂',
  arrowBack: '←',
  arrowForward: '→',
  favorite: '♥',
  play: '▶',
  pause: '⏸',
  calendarToday: '📅',
  print: '⎙',
};

function noop(): void {}

function Messages({ errors, hints }: { errors: string[]; hints: string[] }): unknown {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  return [
    ...errors.map((m, i) => h(P.Text as never, { key: `e${i}`, style: styles.error, accessibilityLiveRegion: 'polite' }, m)),
    ...hints.map((m, i) => h(P.Text as never, { key: `h${i}`, style: styles.hint }, m)),
  ];
}

function Label({ text }: { text: string | undefined }): unknown {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  return text ? h(P.Text as never, { style: styles.label }, text) : null;
}

const TextView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const variant = asString(props.variant) === 'caption' ? styles.caption : styles.body;
  return h(P.Text as never, hostProps(node, props, { style: variant }), asString(props.text) ?? '');
};

const ImageView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const url = sanitizeMediaUrl(unwrap(props.url));
  const description = asString(props.description);
  const variant = asString(props.variant) ?? 'mediumFeature';
  const fit = asString(props.fit) ?? 'fill';
  return h(P.Image as never, {
    ...hostProps(node, props, {
      role: description ? 'img' : undefined,
      label: description,
      accessible: description !== undefined,
      style: IMAGE_SIZE[variant] ?? IMAGE_SIZE.mediumFeature,
    }),
    source: url ? { uri: url } : undefined,
    resizeMode: RESIZE_MODE[fit] ?? 'stretch',
  });
};

const IconView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const name = asString(props.name) ?? '';
  return h(P.Text as never, hostProps(node, props, { role: 'img', label: name, accessible: true }), ICON_GLYPHS[name] ?? name);
};

function mediaView(kind: string): ViewComponent {
  return ({ node, props }: ViewProps) => {
    const { primitives: P, openUrl } = useKit();
    const styles = useBasicStyles();
    const url = sanitizeMediaUrl(unwrap(props.url));
    const description = asString(props.description) ?? kind;
    const playable = !!url && /^https?:/i.test(url) && !!openUrl;
    // React Native has no media player built in: the card opens the media in
    // the system's handler on a tap.
    return h(
      P.Pressable as never,
      {
        ...hostProps(node, props, { role: 'link', label: description, accessible: true, style: styles.card }),
        disabled: !playable,
        onPress: playable ? () => openUrl?.(url) : noop,
      },
      h(P.Text as never, null, `▶ ${description}`),
    );
  };
}

function containerView(direction: 'row' | 'column'): ViewComponent {
  return ({ node, props }: ViewProps) => {
    const { primitives: P } = useKit();
      const style = {
      flexDirection: direction,
      justifyContent: JUSTIFY[asString(props.justify) ?? 'start'] ?? 'flex-start',
      alignItems: ALIGN[asString(props.align) ?? 'stretch'] ?? 'stretch',
      gap: 8,
    };
    return h(P.View as never, hostProps(node, props, { style }), asNodes(props.children).map(renderChild));
  };
}

const ListView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const horizontal = asString(props.direction) === 'horizontal';
  const align = ALIGN[asString(props.align) ?? 'stretch'] ?? 'stretch';
  const children = asNodes(props.children).map(renderChild);
  if (horizontal) {
    return h(
      P.ScrollView as never,
      { ...hostProps(node, props), horizontal: true, contentContainerStyle: { alignItems: align, gap: 8 } },
      children,
    );
  }
  return h(P.View as never, hostProps(node, props, { style: { alignItems: align, gap: 8 } }), children);
};

const CardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  return h(P.View as never, hostProps(node, props, { style: styles.card }), renderChild(asNode(props.child)));
};

interface TabItem {
  title?: unknown;
  child?: unknown;
}

const TabsView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const tabs = Array.isArray(props.tabs) ? (props.tabs as TabItem[]) : [];
  const [active, setActive] = useState(0);
  const index = Math.max(0, Math.min(active, tabs.length - 1));
  const bar = h(
    P.View as never,
    { role: 'tablist', style: styles.row },
    tabs.map((tab, i) =>
      h(
        P.Pressable as never,
        {
          key: i,
          testID: `${testIdOf(node)}:tab:${i}`,
          role: 'tab',
          accessibilityState: { selected: i === index },
          style: i === index ? styles.tabActive : styles.tab,
          onPress: () => setActive(i),
        },
        h(P.Text as never, null, asString(tab.title) ?? ''),
      ),
    ),
  );
  return h(P.View as never, hostProps(node, props), bar, renderChild(asNode(tabs[index]?.child)));
};

const ModalView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const [open, setOpen] = useState(false);
  const show = useCallback(() => setOpen(true), []);
  const hide = useCallback(() => setOpen(false), []);
  const trigger = asNode(props.trigger);
  const content = asNode(props.content);
  // A Button trigger opens the modal from its own press handler; any other
  // trigger is wrapped in a pressable.
  const triggerElement =
    trigger?.type === 'Button'
      ? renderChild(trigger)
      : h(P.Pressable as never, { testID: `${testIdOf(node)}:trigger`, onPress: show }, renderChild(trigger));
  return h(
    P.View as never,
    hostProps(node, props),
    h(ModalTriggerContext.Provider, { value: show }, triggerElement),
    open
      ? h(
          P.Modal as never,
          { visible: true, transparent: true, animationType: 'fade', onRequestClose: hide },
          h(
            ModalTriggerContext.Provider,
            { value: null },
            h(
              P.View as never,
              { style: styles.modal, accessibilityViewIsModal: true },
              renderChild(content),
              h(
                P.Pressable as never,
                { testID: `${testIdOf(node)}:close`, role: 'button', accessibilityLabel: 'Close', onPress: hide },
                h(P.Text as never, null, 'Close'),
              ),
            ),
          ),
        )
      : null,
  );
};

const DividerView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const vertical = asString(props.axis) === 'vertical';
  const style = vertical
    ? { width: 1, alignSelf: 'stretch', backgroundColor: styles.divider }
    : { height: 1, alignSelf: 'stretch', backgroundColor: styles.divider };
  return h(P.View as never, { ...hostProps(node, props, { style }), accessible: false });
};

const ButtonView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const openModal = useContext(ModalTriggerContext);
  const { isValid } = validationOf(props);
  const variant = asString(props.variant) ?? 'default';
  const onPress = (): void => {
    void invokeNodeAction(node, 'action', { userActivation: true }).catch(noop);
    openModal?.();
  };
  return h(
    P.Pressable as never,
    {
      ...hostProps(node, props, {
        role: 'button',
        accessible: true,
        state: { disabled: !isValid },
        style: styles.button[variant] ?? styles.button.default,
      }),
      disabled: !isValid,
      onPress,
    },
    renderChild(asNode(props.child)),
  );
};

function toNumberOrText(text: string): number | string {
  const trimmed = text.trim();
  if (trimmed === '') return text;
  const n = Number(trimmed);
  return Number.isFinite(n) ? n : text;
}

const TextFieldView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const binding = writable<unknown>(props.value);
  const value = unwrap(props.value);
  const variant = asString(props.variant) ?? 'shortText';
  const label = asString(props.label);
  const { errors, hints } = validationOf(props);
  return h(
    P.View as never,
    layoutProps(node, props),
    h(Label, { text: label }),
    h(P.TextInput as never, {
      ...controlProps(node, props, { label, state: { disabled: !binding }, style: styles.input }),
      value: value === undefined || value === null ? '' : String(value),
      placeholder: asString(props.placeholder),
      editable: !!binding,
      secureTextEntry: variant === 'obscured',
      multiline: variant === 'longText',
      keyboardType: variant === 'number' ? 'numeric' : 'default',
      autoCapitalize: variant === 'obscured' ? 'none' : undefined,
      onChangeText: (text: string) => binding?.set(variant === 'number' ? toNumberOrText(text) : text),
    }),
    h(Messages, { errors, hints }),
  );
};

const CheckBoxView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const binding = writable<boolean>(props.value);
  const checked = unwrap(props.value) === true;
  const label = asString(props.label);
  const { errors, hints } = validationOf(props);
  return h(
    P.View as never,
    layoutProps(node, props),
    h(
      P.Pressable as never,
      {
        ...controlProps(node, props, { role: 'checkbox', label, accessible: true, state: { checked, disabled: !binding }, style: styles.row }),
        disabled: !binding,
        onPress: () => binding?.set(!checked),
      },
      h(P.Text as never, { accessible: false, style: styles.body }, checked ? '☑' : '☐'),
      h(P.Text as never, { accessible: false, style: styles.body }, label ?? ''),
    ),
    h(Messages, { errors, hints }),
  );
};

interface ChoiceOption {
  label?: unknown;
  value?: unknown;
}

const ChoicePickerView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const binding = writable<string[]>(props.value);
  const raw = unwrap(props.value);
  const selected = Array.isArray(raw) ? raw.map(String) : typeof raw === 'string' ? [raw] : [];
  const multiple = asString(props.variant) === 'multipleSelection';
  const chips = asString(props.displayStyle) === 'chips';
  const filterable = unwrap(props.filterable) === true;
  const label = asString(props.label);
  const [filter, setFilter] = useState('');
  const options = (Array.isArray(props.options) ? (props.options as ChoiceOption[]) : [])
    .map(o => ({ label: asString(o.label) ?? String(o.value ?? ''), value: String(o.value ?? '') }))
    .filter(o => !filter || o.label.toLowerCase().includes(filter.toLowerCase()));
  const choose = (value: string): void => {
    if (!binding) return;
    if (multiple) {
      binding.set(selected.includes(value) ? selected.filter(v => v !== value) : [...selected, value]);
    } else {
      binding.set([value]);
    }
  };
  const { errors, hints } = validationOf(props);
  return h(
    P.View as never,
    layoutProps(node, props),
    h(Label, { text: label }),
    filterable
      ? h(P.TextInput as never, {
          testID: `${testIdOf(node)}:filter`,
          value: filter,
          onChangeText: setFilter,
          placeholder: 'Filter',
          accessibilityLabel: label ? `Filter ${label}` : 'Filter',
          style: styles.input,
        })
      : null,
    h(
      P.View as never,
      {
        ...controlProps(node, props, { role: multiple ? 'group' : 'radiogroup', label }),
        style: chips ? { ...styles.row, flexWrap: 'wrap' } : { gap: 4 },
      },
      options.map(o => {
        const isOn = selected.includes(o.value);
        return h(
          P.Pressable as never,
          {
            key: o.value,
            testID: `${testIdOf(node)}:option:${o.value}`,
            role: multiple ? 'checkbox' : 'radio',
            accessibilityLabel: o.label,
            accessibilityState: { checked: isOn, disabled: !binding },
            disabled: !binding,
            style: styles.row,
            onPress: () => choose(o.value),
          },
          h(P.Text as never, { accessible: false, style: styles.body }, multiple ? (isOn ? '☑' : '☐') : isOn ? '◉' : '○'),
          h(P.Text as never, { accessible: false, style: styles.body }, o.label),
        );
      }),
    ),
    h(Messages, { errors, hints }),
  );
};

const SliderView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const binding = writable<number>(props.value);
  const value = asNumber(props.value) ?? 0;
  const min = asNumber(props.min) ?? 0;
  const max = asNumber(props.max) ?? 100;
  const steps = asNumber(props.steps);
  const label = asString(props.label);
  const { errors, hints } = validationOf(props);
  const control = P.Slider
    ? h(P.Slider as never, {
        ...controlProps(node, props, { role: 'adjustable', label, accessible: true }),
        minimumValue: min,
        maximumValue: max,
        step: steps && steps > 0 ? (max - min) / steps : 0,
        value,
        disabled: !binding,
        onValueChange: (v: number) => binding?.set(v),
      })
    : h(P.TextInput as never, {
        ...controlProps(node, props, { role: 'adjustable', label, style: styles.input }),
        value: String(value),
        keyboardType: 'numeric',
        editable: !!binding,
        onChangeText: (text: string) => {
          const n = Number(text);
          if (text.trim() !== '' && Number.isFinite(n)) binding?.set(Math.min(max, Math.max(min, n)));
        },
      });
  return h(P.View as never, layoutProps(node, props), h(Label, { text: label }), control, h(Messages, { errors, hints }));
};

const DateTimeInputView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useBasicStyles();
  const binding = writable<string>(props.value);
  const value = asString(props.value) ?? '';
  const enableDate = unwrap(props.enableDate) === true;
  const enableTime = unwrap(props.enableTime) === true;
  const label = asString(props.label);
  const placeholder = enableDate && enableTime ? 'YYYY-MM-DDThh:mm' : enableTime ? 'hh:mm' : 'YYYY-MM-DD';
  const { errors, hints } = validationOf(props);
  // React Native has no date picker built in; this is an ISO 8601 text field.
  // The app can register a native picker view for DateTimeInput instead.
  return h(
    P.View as never,
    layoutProps(node, props),
    h(Label, { text: label }),
    h(P.TextInput as never, {
      ...controlProps(node, props, { label, style: styles.input }),
      value,
      placeholder,
      editable: !!binding,
      autoCapitalize: 'none',
      onChangeText: (text: string) => binding?.set(text),
    }),
    h(Messages, { errors, hints }),
  );
};

/** Basic catalog views by component type. */
export const basicViews: Readonly<Record<string, ViewComponent>> = {
  Text: TextView,
  Image: ImageView,
  Icon: IconView,
  Video: mediaView('Video'),
  AudioPlayer: mediaView('Audio'),
  Row: containerView('row'),
  Column: containerView('column'),
  List: ListView,
  Card: CardView,
  Tabs: TabsView,
  Modal: ModalView,
  Divider: DividerView,
  Button: ButtonView,
  TextField: TextFieldView,
  CheckBox: CheckBoxView,
  ChoicePicker: ChoicePickerView,
  Slider: SliderView,
  DateTimeInput: DateTimeInputView,
};

