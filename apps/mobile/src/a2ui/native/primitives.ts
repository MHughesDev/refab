// The React Native host components the renderer draws with. They are
// injected rather than imported so the renderer runs under Node in tests
// (with plain string host types) and on device with React Native's own
// (native/react-native.ts).

/** Anything React can render as an element type. */
export type HostComponent = unknown;

export interface NativePrimitives {
  View: HostComponent;
  Text: HostComponent;
  Pressable: HostComponent;
  TextInput: HostComponent;
  Image: HostComponent;
  ScrollView: HostComponent;
  Modal: HostComponent;
  /**
   * A slider (`minimumValue`, `maximumValue`, `step`, `value`,
   * `onValueChange`), such as @react-native-community/slider. React Native
   * has none built in; without one, Slider falls back to a number field.
   */
  Slider?: HostComponent;
}
